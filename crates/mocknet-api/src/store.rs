//! The SQLite database. It is read once at startup and written on each change;
//! nothing else is served from it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use mocknet_core::FaultPolicy;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqliteRow};
use sqlx::{ConnectOptions, Connection, Row};

use crate::model::DeviceRecord;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("cannot update the database to this version of MockNet: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("database: device {id} has an unreadable {column}: {message}")]
    Column {
        id: i64,
        column: &'static str,
        message: String,
    },
    #[error("database: fault policy {name:?} is unreadable: {source}")]
    Policy {
        name: String,
        source: serde_json::Error,
    },
    #[error("database: cannot write {0}")]
    Encode(#[from] serde_json::Error),
}

/// Everything in the database.
#[derive(Debug, Default)]
pub struct Contents {
    pub profiles: Vec<StoredProfile>,
    /// Built-in profiles that the user deleted.
    pub deleted_profiles: BTreeSet<String>,
    /// Whether `base` is right. Older databases do not have it.
    pub bases_known: bool,
    pub devices: Vec<DeviceRecord>,
    pub next_device_id: u32,
    pub policies: Policies,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredProfile {
    pub name: String,
    pub yaml: String,
    /// The version of the built-in profile that `yaml` started from. `None` if
    /// this is not a built-in profile.
    pub base: Option<String>,
}

impl StoredProfile {
    /// A built-in profile without changes.
    pub fn built_in(name: String, yaml: String) -> Self {
        let base = Some(yaml.clone());
        Self { name, yaml, base }
    }
}

/// Fault policies by name.
pub type Policies = BTreeMap<String, FaultPolicy>;

#[derive(Debug)]
pub struct Store(SqliteConnection);

impl Store {
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        Self::connect(options).await
    }

    #[cfg(test)]
    pub async fn in_memory() -> Result<Self, StoreError> {
        Self::connect(SqliteConnectOptions::new().in_memory(true)).await
    }

    /// Makes this look like a database from before `base` was stored.
    #[cfg(test)]
    pub async fn forget_bases(&mut self) {
        for statement in [
            "UPDATE profiles SET base = NULL",
            "UPDATE fleet SET bases_known = 0",
        ] {
            sqlx::query(statement).execute(&mut self.0).await.unwrap();
        }
    }

    async fn connect(options: SqliteConnectOptions) -> Result<Self, StoreError> {
        let mut connection = options.foreign_keys(true).connect().await?;
        sqlx::migrate!().run(&mut connection).await?;
        Ok(Self(connection))
    }

    /// Reads everything, or `None` if the database was never filled.
    pub async fn load(&mut self) -> Result<Option<Contents>, StoreError> {
        let fleet: Option<(i64, bool)> =
            sqlx::query_as("SELECT next_device_id, bases_known FROM fleet")
                .fetch_optional(&mut self.0)
                .await?;
        let Some((next, bases_known)) = fleet else {
            return Ok(None);
        };
        let profiles: Vec<(String, String, Option<String>)> =
            sqlx::query_as("SELECT name, yaml, base FROM profiles ORDER BY name")
                .fetch_all(&mut self.0)
                .await?;
        let profile = |(name, yaml, base)| StoredProfile { name, yaml, base };
        let deleted: Vec<String> = sqlx::query_scalar("SELECT name FROM deleted_profiles")
            .fetch_all(&mut self.0)
            .await?;
        let rows = sqlx::query("SELECT * FROM devices ORDER BY id")
            .fetch_all(&mut self.0)
            .await?;
        let policies: Vec<(String, String)> =
            sqlx::query_as("SELECT name, policy FROM fault_policies")
                .fetch_all(&mut self.0)
                .await?;
        let policy = |(name, json): (String, String)| match serde_json::from_str(&json) {
            Ok(policy) => Ok((name, policy)),
            Err(source) => Err(StoreError::Policy { name, source }),
        };
        Ok(Some(Contents {
            policies: policies.into_iter().map(policy).collect::<Result<_, _>>()?,
            profiles: profiles.into_iter().map(profile).collect(),
            deleted_profiles: deleted.into_iter().collect(),
            bases_known,
            devices: rows.iter().map(device).collect::<Result<_, _>>()?,
            next_device_id: u32::try_from(next).unwrap_or(u32::MAX),
        }))
    }

    /// Fills the database for the first time. Whatever an earlier, failed
    /// attempt left behind is removed.
    pub async fn fill(&mut self, contents: &Contents) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        for statement in ["DELETE FROM devices", "DELETE FROM profiles"] {
            sqlx::query(statement).execute(&mut *transaction).await?;
        }
        for profile in &contents.profiles {
            put_profile(&mut transaction, profile).await?;
        }
        for device in &contents.devices {
            put_device(&mut transaction, device).await?;
        }
        put_policies(&mut transaction, &contents.policies).await?;
        put_next_id(&mut transaction, contents.next_device_id).await?;
        Ok(transaction.commit().await?)
    }

    pub async fn put_profile(&mut self, profile: &StoredProfile) -> Result<(), StoreError> {
        put_profile(&mut self.0, profile).await
    }

    /// Stores the outcome of bringing the built-in profiles up to date.
    pub async fn update_built_in(
        &mut self,
        profiles: &[StoredProfile],
        deleted: &BTreeSet<String>,
    ) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        for profile in profiles {
            put_profile(&mut transaction, profile).await?;
        }
        for name in deleted {
            put_deleted_profile(&mut transaction, name).await?;
        }
        sqlx::query("UPDATE fleet SET bases_known = 1")
            .execute(&mut *transaction)
            .await?;
        Ok(transaction.commit().await?)
    }

    /// Also remembers built-in profiles as deleted.
    pub async fn delete_profile(&mut self, name: &str, built_in: bool) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        sqlx::query("DELETE FROM profiles WHERE name = ?")
            .bind(name)
            .execute(&mut *transaction)
            .await?;
        if built_in {
            put_deleted_profile(&mut transaction, name).await?;
        }
        Ok(transaction.commit().await?)
    }

    pub async fn add_devices(
        &mut self,
        devices: &[DeviceRecord],
        next_device_id: u32,
    ) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        for device in devices {
            put_device(&mut transaction, device).await?;
        }
        put_next_id(&mut transaction, next_device_id).await?;
        Ok(transaction.commit().await?)
    }

    pub async fn put_devices(&mut self, devices: &[DeviceRecord]) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        for device in devices {
            put_device(&mut transaction, device).await?;
        }
        Ok(transaction.commit().await?)
    }

    /// Replaces all fault policies.
    pub async fn put_policies(&mut self, policies: &Policies) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        put_policies(&mut transaction, policies).await?;
        Ok(transaction.commit().await?)
    }

    /// Also stores the fault policies, which may have named these devices.
    pub async fn delete_devices(
        &mut self,
        ids: &[u32],
        policies: &Policies,
    ) -> Result<(), StoreError> {
        let mut transaction = self.0.begin().await?;
        for id in ids {
            sqlx::query("DELETE FROM devices WHERE id = ?")
                .bind(id)
                .execute(&mut *transaction)
                .await?;
        }
        put_policies(&mut transaction, policies).await?;
        Ok(transaction.commit().await?)
    }
}

async fn put_policies(
    connection: &mut SqliteConnection,
    policies: &Policies,
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM fault_policies")
        .execute(&mut *connection)
        .await?;
    for (name, policy) in policies {
        sqlx::query("INSERT INTO fault_policies (name, policy) VALUES (?, ?)")
            .bind(name)
            .bind(json(policy)?)
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

async fn put_profile(
    connection: &mut SqliteConnection,
    profile: &StoredProfile,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO profiles (name, yaml, base) VALUES (?, ?, ?)
         ON CONFLICT (name) DO UPDATE SET yaml = excluded.yaml, base = excluded.base",
    )
    .bind(&profile.name)
    .bind(&profile.yaml)
    .bind(&profile.base)
    .execute(connection)
    .await?;
    Ok(())
}

async fn put_deleted_profile(
    connection: &mut SqliteConnection,
    name: &str,
) -> Result<(), StoreError> {
    sqlx::query("INSERT INTO deleted_profiles (name) VALUES (?) ON CONFLICT DO NOTHING")
        .bind(name)
        .execute(connection)
        .await?;
    Ok(())
}

async fn put_device(
    connection: &mut SqliteConnection,
    device: &DeviceRecord,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO devices
             (id, hostname, port, address, profile, enabled, credentials, tags, variables, commands)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
             hostname = excluded.hostname, port = excluded.port, address = excluded.address,
             profile = excluded.profile, enabled = excluded.enabled, credentials = excluded.credentials,
             tags = excluded.tags, variables = excluded.variables, commands = excluded.commands",
    )
    .bind(device.id)
    .bind(&device.hostname)
    .bind(device.port)
    .bind(device.address.map(|address| address.to_string()))
    .bind(&device.profile)
    .bind(device.enabled)
    .bind(json(&device.credentials)?)
    .bind(json(&device.tags)?)
    .bind(json(&device.variables)?)
    .bind(json(&device.commands)?)
    .execute(connection)
    .await?;
    Ok(())
}

async fn put_next_id(connection: &mut SqliteConnection, next: u32) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO fleet (only_row, next_device_id, bases_known) VALUES (1, ?, 1)
         ON CONFLICT (only_row) DO UPDATE SET next_device_id = excluded.next_device_id",
    )
    .bind(next)
    .execute(connection)
    .await?;
    Ok(())
}

fn json(value: &impl Serialize) -> Result<String, StoreError> {
    Ok(serde_json::to_string(value)?)
}

fn device(row: &SqliteRow) -> Result<DeviceRecord, StoreError> {
    fn parse<T: DeserializeOwned>(
        row: &SqliteRow,
        id: i64,
        column: &'static str,
    ) -> Result<T, StoreError> {
        serde_json::from_str(row.try_get(column)?).map_err(|e| StoreError::Column {
            id,
            column,
            message: e.to_string(),
        })
    }
    let id = row.try_get("id")?;
    let address: Option<String> = row.try_get("address")?;
    let address = address.map(|text| {
        text.parse().map_err(|_| StoreError::Column {
            id,
            column: "address",
            message: text,
        })
    });
    Ok(DeviceRecord {
        id: row.try_get("id")?,
        hostname: row.try_get("hostname")?,
        port: row.try_get("port")?,
        address: address.transpose()?,
        profile: row.try_get("profile")?,
        enabled: row.try_get("enabled")?,
        credentials: parse(row, id, "credentials")?,
        tags: parse(row, id, "tags")?,
        variables: parse(row, id, "variables")?,
        commands: parse(row, id, "commands")?,
    })
}
