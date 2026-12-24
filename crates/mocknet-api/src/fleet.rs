//! All profiles and devices: held in memory for serving, written to the
//! database on every change.
//!
//! An edit is prepared completely before anything changes: it is checked, its
//! ports are opened and it is stored. What follows cannot fail, so clients and
//! the database never see half of an edit.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use mocknet_core::{
    Credentials, Device, DeviceError, DeviceSpec, Profile, ProfileError, ProfileSource,
    check_fleet, compile_all,
};
use mocknet_ssh::{Endpoint, Server, ServerError};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::bulk::{self, BulkError};
use crate::file_limit::{FileLimit, TooManyDevices};
use crate::model::{BulkDevices, DeviceRecord, DeviceUpdate, NewDevice};
use crate::store::{Contents, Store, StoreError};

/// Where ports are looked for when a request names none.
const DEFAULT_FIRST_PORT: u16 = 20000;

#[derive(Debug, thiserror::Error)]
pub enum FleetError {
    #[error("there is no {0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    Bulk(#[from] BulkError),
    #[error(transparent)]
    Listen(#[from] ServerError),
    #[error(transparent)]
    TooManyDevices(#[from] TooManyDevices),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("internal error: {0}")]
    Internal(#[from] tokio::task::JoinError),
}

#[derive(Debug, Clone)]
pub struct ProfileEntry {
    pub source: Arc<ProfileSource>,
    /// As the user wrote it, comments included.
    pub yaml: Arc<str>,
    pub compiled: Arc<Profile>,
}

#[derive(Debug)]
pub struct DeviceEntry {
    pub record: DeviceRecord,
    endpoint: Arc<Endpoint>,
}

impl DeviceEntry {
    pub fn device(&self) -> Arc<Device> {
        self.endpoint.device()
    }
}

#[derive(Debug, Default)]
struct State {
    profiles: BTreeMap<String, ProfileEntry>,
    devices: BTreeMap<u32, Arc<DeviceEntry>>,
    /// Device IDs by port and by hostname. Disabled devices keep theirs.
    ports: HashMap<u16, u32>,
    hostnames: HashMap<String, u32>,
}

impl State {
    fn insert(&mut self, entry: DeviceEntry) {
        let id = entry.record.id;
        self.remove(id);
        self.ports.insert(entry.record.port, id);
        self.hostnames.insert(entry.record.hostname.clone(), id);
        self.devices.insert(id, Arc::new(entry));
    }

    fn remove(&mut self, id: u32) -> Option<Arc<DeviceEntry>> {
        let entry = self.devices.remove(&id)?;
        self.ports.remove(&entry.record.port);
        self.hostnames.remove(&entry.record.hostname);
        Some(entry)
    }

    fn device(&self, id: u32) -> Result<Arc<DeviceEntry>, FleetError> {
        let entry = self.devices.get(&id).cloned();
        entry.ok_or_else(|| FleetError::NotFound(format!("device with ID {id}")))
    }

    /// The first of `count` consecutive free ports.
    fn free_ports(&self, count: u32, taken: &HashSet<u16>) -> Option<u16> {
        let mut first = None;
        let mut length = 0;
        for port in DEFAULT_FIRST_PORT..=u16::MAX {
            if self.ports.contains_key(&port) || taken.contains(&port) {
                (first, length) = (None, 0);
                continue;
            }
            first = first.or(Some(port));
            length += 1;
            if length >= count {
                return first;
            }
        }
        None
    }

    /// Chooses the IDs and ports that a request leaves open. Also returns the
    /// next ID to use after these.
    fn plan(
        &self,
        devices: Vec<NewDevice>,
        bulk: Vec<BulkDevices>,
        mut next_id: u32,
    ) -> Result<(Vec<DeviceRecord>, u32), FleetError> {
        let no_port = || FleetError::Conflict("there are not enough free ports".into());
        let no_id = || FleetError::Conflict("there are no device IDs left".into());
        let mut taken: HashSet<u16> = devices.iter().filter_map(|d| d.port).collect();
        let mut records = Vec::new();
        for device in devices {
            let id = device.id.unwrap_or(next_id);
            next_id = next_id.max(id.checked_add(1).ok_or_else(no_id)?);
            let port = match device.port {
                Some(port) => port,
                None => self.free_ports(1, &taken).ok_or_else(no_port)?,
            };
            taken.insert(port);
            records.push(DeviceRecord::new(device, id, port));
        }
        for bulk in bulk {
            let first_id = bulk.first_id.unwrap_or(next_id);
            let first_port = match bulk.first_port {
                Some(port) => port,
                None => self.free_ports(bulk.count, &taken).ok_or_else(no_port)?,
            };
            for device in bulk::expand(bulk, first_id, first_port)? {
                let id = device.id.unwrap_or(next_id);
                next_id = next_id.max(id.checked_add(1).ok_or_else(no_id)?);
                let port = device.port.unwrap_or(first_port);
                taken.insert(port);
                records.push(DeviceRecord::new(device, id, port));
            }
        }
        self.check_new(&records)?;
        Ok((records, next_id))
    }

    fn check_new(&self, records: &[DeviceRecord]) -> Result<(), FleetError> {
        let conflict = |what: String| Err(FleetError::Conflict(what));
        let (mut ids, mut ports, mut hostnames) = (HashSet::new(), HashSet::new(), HashSet::new());
        for record in records {
            record.check().map_err(FleetError::Invalid)?;
            if self.devices.contains_key(&record.id) || !ids.insert(record.id) {
                return conflict(format!("device ID {} is already used", record.id));
            }
            if !ports.insert(record.port) {
                return conflict(format!("two devices share port {}", record.port));
            }
            if !hostnames.insert(record.hostname.as_str()) {
                return conflict(format!("two devices share hostname {:?}", record.hostname));
            }
            self.check_unique(record)?;
        }
        Ok(())
    }

    /// Checks a device against all others.
    fn check_unique(&self, record: &DeviceRecord) -> Result<(), FleetError> {
        let other = |id: Option<&u32>| {
            let id = id.filter(|id| **id != record.id)?;
            Some(&self.devices.get(id)?.record.hostname)
        };
        if let Some(other) = other(self.ports.get(&record.port)) {
            let port = record.port;
            let message = format!("port {port} already belongs to device {other:?}");
            return Err(FleetError::Conflict(message));
        }
        if let Some(other) = other(self.hostnames.get(&record.hostname)) {
            let message = format!("there already is a device named {other:?}");
            return Err(FleetError::Conflict(message));
        }
        Ok(())
    }

    /// The profile of each record, after checking that generated values stay
    /// unique across the whole fleet.
    fn profiles_for(
        &self,
        records: &[DeviceRecord],
    ) -> Result<HashMap<String, Arc<Profile>>, FleetError> {
        let mut needed = HashMap::new();
        for record in records {
            if !needed.contains_key(&record.profile) {
                let profile = self.profiles.get(&record.profile).ok_or_else(|| {
                    FleetError::Invalid(format!(
                        "device {:?} uses profile {:?}, which does not exist",
                        record.hostname, record.profile
                    ))
                })?;
                needed.insert(record.profile.clone(), Arc::clone(&profile.compiled));
            }
        }
        let mut used = self.profiles_in_use();
        used.extend(needed.keys().map(String::as_str));
        let used = used.into_iter().filter_map(|name| self.profiles.get(name));
        check_fleet(used.map(|entry| entry.compiled.as_ref()))?;
        Ok(needed)
    }

    fn profiles_in_use(&self) -> BTreeSet<&str> {
        let names = self.devices.values();
        names.map(|entry| entry.record.profile.as_str()).collect()
    }
}

/// What only one edit at a time may touch.
struct Writer {
    store: Store,
    next_device_id: u32,
}

pub struct Fleet {
    seed: u64,
    server: Server,
    file_limit: FileLimit,
    state: RwLock<State>,
    writer: Mutex<Writer>,
}

type Built = Vec<(DeviceRecord, Arc<Device>)>;

impl Fleet {
    /// The first contents of a new database.
    pub fn plan(
        profiles: Vec<(ProfileSource, String)>,
        devices: Vec<NewDevice>,
        bulk: Vec<BulkDevices>,
    ) -> Result<Contents, FleetError> {
        let (devices, next_device_id) = State::default().plan(devices, bulk, 1)?;
        let named = |(source, yaml): (ProfileSource, String)| (source.name().to_owned(), yaml);
        Ok(Contents {
            profiles: profiles.into_iter().map(named).collect(),
            devices,
            next_device_id,
        })
    }

    /// Checks and serves what the database contains, or `new` contents, which
    /// are then stored.
    pub async fn start(
        seed: u64,
        server: Server,
        file_limit: FileLimit,
        mut store: Store,
        contents: Contents,
        new: bool,
    ) -> Result<Arc<Self>, FleetError> {
        let mut state = State::default();
        let mut sources = Vec::new();
        for (_, yaml) in &contents.profiles {
            sources.push((ProfileSource::from_yaml(yaml)?, yaml.as_str().into()));
        }
        state.profiles = compile(sources)?;
        state.check_new(&contents.devices)?;
        let profiles = state.profiles_for(&contents.devices)?;
        let devices = contents.devices.clone();
        let built = blocking(move || build(seed, devices, &profiles)).await?;

        let enabled = built.iter().filter(|(record, _)| record.enabled).count();
        file_limit.check(enabled)?;
        file_limit.warn_if_tight(enabled);
        let listeners = bind(&server, built.iter().map(|(record, _)| record)).await?;
        if new {
            store.fill(&contents).await?;
        }
        let fleet = Self {
            seed,
            server,
            file_limit,
            state: RwLock::new(state),
            writer: Mutex::new(Writer {
                store,
                next_device_id: contents.next_device_id,
            }),
        };
        fleet.add(built, listeners);
        Ok(Arc::new(fleet))
    }

    pub fn profiles(&self) -> Vec<ProfileEntry> {
        self.read().profiles.values().cloned().collect()
    }

    pub fn profile(&self, name: &str) -> Result<ProfileEntry, FleetError> {
        let profile = self.read().profiles.get(name).cloned();
        profile.ok_or_else(|| no_profile(name))
    }

    /// How many devices use each profile directly.
    pub fn device_counts(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for entry in self.read().devices.values() {
            match counts.get_mut(&entry.record.profile) {
                Some(count) => *count += 1,
                None => drop(counts.insert(entry.record.profile.clone(), 1)),
            }
        }
        counts
    }

    /// Every device, by ID.
    pub fn devices(&self) -> Vec<Arc<DeviceEntry>> {
        self.read().devices.values().cloned().collect()
    }

    pub fn device(&self, id: u32) -> Result<Arc<DeviceEntry>, FleetError> {
        self.read().device(id)
    }

    /// Creates all of the devices or none.
    pub async fn create(
        self: &Arc<Self>,
        devices: Vec<NewDevice>,
        bulk: Vec<BulkDevices>,
    ) -> Result<Vec<DeviceRecord>, FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            let (records, next_id, profiles, enabled) = {
                let state = fleet.read();
                let (records, next_id) = state.plan(devices, bulk, writer.next_device_id)?;
                let profiles = state.profiles_for(&records)?;
                let existing = state.devices.values().map(|entry| &entry.record);
                let all = existing.chain(&records);
                let enabled = all.filter(|record| record.enabled).count();
                (records, next_id, profiles, enabled)
            };
            fleet.file_limit.check(enabled)?;
            let (seed, copy) = (fleet.seed, records.clone());
            let built = blocking(move || build(seed, copy, &profiles)).await?;
            let listeners = bind(&fleet.server, &records).await?;
            writer.store.add_devices(&records, next_id).await?;
            writer.next_device_id = next_id;
            fleet.add(built, listeners);
            Ok(records)
        })
        .await
    }

    pub async fn update(
        self: &Arc<Self>,
        id: u32,
        change: impl Fn(&DeviceRecord) -> DeviceUpdate + Send + 'static,
    ) -> Result<Arc<DeviceEntry>, FleetError> {
        self.update_all(vec![id], change).await?;
        self.device(id)
    }

    /// Changes all of the devices or none. When there is more than one, the
    /// change must not touch hostnames or ports: they are only compared with
    /// those of the fleet as it was.
    pub async fn update_all(
        self: &Arc<Self>,
        ids: Vec<u32>,
        change: impl Fn(&DeviceRecord) -> DeviceUpdate + Send + 'static,
    ) -> Result<usize, FleetError> {
        let ids: BTreeSet<u32> = ids.into_iter().collect();
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            let (old, records, profiles, enabled) = {
                let state = fleet.read();
                let mut old = Vec::with_capacity(ids.len());
                let mut records = Vec::with_capacity(ids.len());
                for id in ids {
                    let entry = state.device(id)?;
                    let record = entry.record.updated(change(&entry.record));
                    record.check().map_err(FleetError::Invalid)?;
                    state.check_unique(&record)?;
                    old.push(entry);
                    records.push(record);
                }
                let profiles = state.profiles_for(&records)?;
                let all = state.devices.values();
                let enabled = all.filter(|entry| entry.record.enabled).count();
                (old, records, profiles, enabled)
            };
            let (seed, copy) = (fleet.seed, records.clone());
            let built = blocking(move || build(seed, copy, &profiles)).await?;

            let open = |record: &DeviceRecord| record.enabled.then_some(record.port);
            let (mut opened, mut to_bind) = (0, Vec::new());
            for (old, new) in old.iter().zip(&records) {
                if open(new).is_some() && open(new) != open(&old.record) {
                    opened += usize::from(!old.record.enabled);
                    to_bind.push(new);
                }
            }
            if opened > 0 {
                fleet.file_limit.check(enabled + opened)?;
            }
            let listeners = bind(&fleet.server, to_bind).await?;
            let mut listeners: HashMap<u16, TcpListener> = listeners.into_iter().collect();
            writer.store.put_devices(&records).await?;

            for (old, (record, device)) in old.iter().zip(built) {
                let (was, now) = (open(&old.record), open(&record));
                let endpoint = if was.is_some() && now.is_none() {
                    old.endpoint.close();
                    Arc::new(Endpoint::new(device))
                } else {
                    old.endpoint.update(device);
                    Arc::clone(&old.endpoint)
                };
                let kept = Arc::clone(&endpoint);
                fleet.write().insert(DeviceEntry { record, endpoint });
                if let Some(port) = was.filter(|_| was != now) {
                    fleet.server.stop(port).await;
                }
                if let Some(port) = now
                    && let Some(listener) = listeners.remove(&port)
                {
                    fleet.server.serve(port, listener, kept);
                }
            }
            Ok(records.len())
        })
        .await
    }

    /// Deletes devices and drops their sessions.
    pub async fn delete(self: &Arc<Self>, ids: Vec<u32>) -> Result<(), FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            for id in &ids {
                fleet.device(*id)?;
            }
            writer.store.delete_devices(&ids).await?;
            for id in ids {
                let entry = fleet.write().remove(id);
                if let Some(entry) = entry {
                    fleet.server.stop(entry.record.port).await;
                    entry.endpoint.close();
                }
            }
            Ok(())
        })
        .await
    }

    /// Creates a profile, or replaces it if `replace` is set. Devices that use
    /// it, directly or through a child profile, change with their next command.
    pub async fn put_profile(
        self: &Arc<Self>,
        source: ProfileSource,
        yaml: String,
        replace: bool,
    ) -> Result<ProfileEntry, FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            let name = source.name().to_owned();
            let (sources, mut records) = {
                let state = fleet.read();
                match (state.profiles.contains_key(&name), replace) {
                    (true, false) => {
                        let message = format!("there already is a profile named {name:?}");
                        return Err(FleetError::Conflict(message));
                    }
                    (false, true) => return Err(no_profile(&name)),
                    _ => {}
                }
                let others = state.profiles.values();
                let others = others.filter(|entry| entry.source.name() != name);
                let mut sources: Vec<(ProfileSource, Arc<str>)> = others
                    .map(|entry| (entry.source.as_ref().clone(), Arc::clone(&entry.yaml)))
                    .collect();
                sources.push((source, yaml.as_str().into()));
                let devices = state.devices.values();
                let records: Vec<_> = devices.map(|entry| entry.record.clone()).collect();
                (sources, records)
            };
            let (seed, edited) = (fleet.seed, name.clone());
            let (changed, built) = blocking(move || {
                let mut state = State {
                    profiles: compile(sources)?,
                    ..State::default()
                };
                let profiles = state.profiles_for(&records)?;
                let affected = family(&edited, &state.profiles);
                state.profiles.retain(|name, _| affected.contains(name));
                records.retain(|record| affected.contains(&record.profile));
                Ok((state.profiles, build(seed, records, &profiles)?))
            })
            .await?;
            writer.store.put_profile(&name, &yaml).await?;

            let mut state = fleet.write();
            state.profiles.extend(changed);
            for (record, device) in built {
                if let Some(entry) = state.devices.get(&record.id) {
                    entry.endpoint.update(device);
                }
            }
            let entry = state.profiles.get(&name).cloned();
            entry.ok_or_else(|| no_profile(&name))
        })
        .await
    }

    /// Compiles a profile as if it had been saved, and builds one device of it.
    /// Nothing is changed or stored.
    pub async fn try_profile(
        self: &Arc<Self>,
        source: ProfileSource,
        sample: Option<u32>,
    ) -> Result<Arc<Device>, FleetError> {
        let name = source.name().to_owned();
        let parent = source.extends().map(str::to_owned);
        let (mut sources, record) = {
            let state = self.read();
            let others = state.profiles.values();
            let others = others.filter(|entry| entry.source.name() != name);
            let sources: Vec<_> = others.map(|entry| entry.source.as_ref().clone()).collect();
            let record = sample.map(|id| state.device(id)).transpose()?;
            (sources, record.map(|entry| entry.record.clone()))
        };
        sources.push(source);
        let related = record.as_ref().is_some_and(|record| {
            record.profile == name || Some(&record.profile) == parent.as_ref()
        });
        let seed = self.seed;
        blocking(move || {
            let compiled = compile_all(sources)?;
            let profile = compiled.get(&name).ok_or_else(|| no_profile(&name))?;
            let mut spec = record
                .as_ref()
                .map_or_else(sample_device, DeviceRecord::spec);
            // The profile is on trial, not what the device adds to it.
            spec.commands.clear();
            if !related {
                spec.variables.clear();
            }
            Ok(Arc::new(Device::new(seed, spec, Arc::clone(profile))?))
        })
        .await
    }

    pub async fn delete_profile(self: &Arc<Self>, name: String) -> Result<(), FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            fleet.profile(&name)?;
            {
                let state = fleet.read();
                let devices = state.devices.values();
                let users = devices.filter(|entry| entry.record.profile == name).count();
                if users > 0 {
                    let message = format!("profile {name:?} is used by {users} devices");
                    return Err(FleetError::Conflict(message));
                }
                let mut profiles = state.profiles.values();
                if let Some(child) = profiles.find(|p| p.source.extends() == Some(&name)) {
                    let child = child.source.name();
                    let message = format!("profile {child:?} extends {name:?}");
                    return Err(FleetError::Conflict(message));
                }
            }
            writer.store.delete_profile(&name).await?;
            fleet.write().profiles.remove(&name);
            Ok(())
        })
        .await
    }

    /// Adds devices that passed every check.
    fn add(&self, built: Built, listeners: Vec<(u16, TcpListener)>) {
        let mut listeners: HashMap<u16, TcpListener> = listeners.into_iter().collect();
        let mut state = self.write();
        for (record, device) in built {
            let endpoint = Arc::new(Endpoint::new(device));
            if let Some(listener) = listeners.remove(&record.port) {
                let endpoint = Arc::clone(&endpoint);
                self.server.serve(record.port, listener, endpoint);
            }
            state.insert(DeviceEntry { record, endpoint });
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs an edit to the end. The API drops the future of a request whose client
/// hangs up, which must not stop an edit halfway.
async fn finish<T: Send + 'static>(
    edit: impl Future<Output = Result<T, FleetError>> + Send + 'static,
) -> Result<T, FleetError> {
    tokio::spawn(edit).await?
}

/// Runs work that would hold up other sessions elsewhere.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, FleetError> + Send + 'static,
) -> Result<T, FleetError> {
    tokio::task::spawn_blocking(work).await?
}

/// Stands in for a device when a profile has none yet.
fn sample_device() -> DeviceSpec {
    DeviceSpec {
        id: 1,
        hostname: "sample-00001".into(),
        credentials: Credentials::AcceptAny,
        variables: BTreeMap::new(),
        commands: Vec::new(),
    }
}

fn no_profile(name: &str) -> FleetError {
    FleetError::NotFound(format!("profile named {name:?}"))
}

fn compile(
    sources: Vec<(ProfileSource, Arc<str>)>,
) -> Result<BTreeMap<String, ProfileEntry>, FleetError> {
    let compiled = compile_all(sources.iter().map(|(source, _)| source.clone()))?;
    let entry = |(source, yaml): (ProfileSource, Arc<str>)| {
        let name = source.name().to_owned();
        let compiled = Arc::clone(compiled.get(&name)?);
        let source = Arc::new(source);
        Some((
            name,
            ProfileEntry {
                source,
                yaml,
                compiled,
            },
        ))
    };
    Ok(sources.into_iter().filter_map(entry).collect())
}

/// A profile and every profile that extends it, directly or not.
fn family(name: &str, profiles: &BTreeMap<String, ProfileEntry>) -> HashSet<String> {
    let parent = |name: &str| profiles.get(name)?.source.extends();
    let belongs = |member: &&String| {
        std::iter::successors(Some(member.as_str()), |name| parent(name)).any(|n| n == name)
    };
    profiles.keys().filter(belongs).cloned().collect()
}

/// Compiles devices, which finds mistakes in their variables and commands.
fn build(
    seed: u64,
    records: Vec<DeviceRecord>,
    profiles: &HashMap<String, Arc<Profile>>,
) -> Result<Built, FleetError> {
    let device = |record: DeviceRecord| {
        let profile = profiles.get(&record.profile);
        let profile = profile.ok_or_else(|| no_profile(&record.profile))?;
        let device = Device::new(seed, record.spec(), Arc::clone(profile))?;
        Ok((record, Arc::new(device)))
    };
    records.into_iter().map(device).collect()
}

/// Opens the ports of the enabled devices.
async fn bind(
    server: &Server,
    records: impl IntoIterator<Item = &DeviceRecord>,
) -> Result<Vec<(u16, TcpListener)>, FleetError> {
    let mut listeners = Vec::new();
    for record in records.into_iter().filter(|record| record.enabled) {
        listeners.push((record.port, server.bind(record.port).await?));
    }
    Ok(listeners)
}
