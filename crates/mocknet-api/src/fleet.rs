//! All profiles and devices: held in memory for serving, written to the
//! database on every change.
//!
//! An edit is prepared completely before anything changes: it is checked, its
//! ports are opened and it is stored. What follows cannot fail, so clients and
//! the database never see half of an edit.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use mocknet_core::{
    Credentials, Device, DeviceError, DeviceSpec, EffectiveFaults, FaultPolicy, Faults, Profile,
    ProfileError, ProfileSource, check_fleet, compile_all, effective_faults,
};
use mocknet_ssh::{Binding, Endpoint, Server, ServerError};
use tokio::sync::Mutex;
use tracing::warn;

use crate::addressing::{Addressing, Network};
use crate::built_in::{self, BuiltInProfile, Shipped};
use crate::bulk::{self, BulkError};
use crate::file_limit::{FileLimit, TooManyDevices};
use crate::model::{BulkDevices, DeviceRecord, DeviceUpdate, NewDevice};
use crate::store::{Contents, Policies, Store, StoreError, StoredProfile};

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
    /// The version of the built-in profile that this started from. `None` if it
    /// is the user's own.
    pub base: Option<Arc<str>>,
    pub compiled: Arc<Profile>,
}

/// A profile that is not compiled yet.
struct Draft {
    source: ProfileSource,
    yaml: Arc<str>,
    base: Option<Arc<str>>,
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

    /// Whether clients of this device may meet injected faults.
    pub fn has_faults(&self) -> bool {
        self.endpoint.faults().is_active()
    }
}

#[derive(Debug, Default)]
struct State {
    profiles: BTreeMap<String, ProfileEntry>,
    devices: BTreeMap<u32, Arc<DeviceEntry>>,
    policies: Policies,
    /// Device IDs by what must be unique. Disabled devices keep theirs.
    ports: HashMap<u16, u32>,
    addresses: HashMap<Ipv4Addr, u32>,
    hostnames: HashMap<String, u32>,
}

impl State {
    fn insert(&mut self, entry: Arc<DeviceEntry>) {
        let id = entry.record.id;
        self.remove(id);
        self.ports.insert(entry.record.port, id);
        if let Some(address) = entry.record.address {
            self.addresses.insert(address, id);
        }
        self.hostnames.insert(entry.record.hostname.clone(), id);
        self.devices.insert(id, entry);
    }

    fn remove(&mut self, id: u32) -> Option<Arc<DeviceEntry>> {
        let entry = self.devices.remove(&id)?;
        self.ports.remove(&entry.record.port);
        if let Some(address) = entry.record.address {
            self.addresses.remove(&address);
        }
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
            let address = device.address;
            records.push(DeviceRecord::new(device, id, port, address));
        }
        for bulk in bulk {
            let first_id = bulk.first_id.unwrap_or(next_id);
            let first_port = match bulk.first_port {
                Some(port) => port,
                None => self.free_ports(bulk.count, &taken).ok_or_else(no_port)?,
            };
            let first_address = bulk.first_address;
            for device in bulk::expand(bulk, first_id, first_port, first_address)? {
                let id = device.id.unwrap_or(next_id);
                next_id = next_id.max(id.checked_add(1).ok_or_else(no_id)?);
                let port = device.port.unwrap_or(first_port);
                taken.insert(port);
                let address = device.address;
                records.push(DeviceRecord::new(device, id, port, address));
            }
        }
        Ok((records, next_id))
    }

    /// Gives an address of the network to every device that has none.
    fn assign_addresses(
        &self,
        network: Network,
        records: &mut [DeviceRecord],
    ) -> Result<(), FleetError> {
        let mut taken: HashSet<Ipv4Addr> = records.iter().filter_map(|r| r.address).collect();
        taken.extend(self.addresses.keys());
        let mut free = network.hosts().filter(|address| !taken.contains(address));
        for record in records {
            match record.address {
                Some(address) => check_address(Some(network), address)?,
                None => {
                    let full = || FleetError::Conflict(format!("{network} has no free addresses"));
                    record.address = Some(free.next().ok_or_else(full)?);
                }
            }
        }
        Ok(())
    }

    fn check_new(&self, records: &[DeviceRecord]) -> Result<(), FleetError> {
        let conflict = |what: String| Err(FleetError::Conflict(what));
        let (mut ids, mut ports, mut hostnames) = (HashSet::new(), HashSet::new(), HashSet::new());
        let mut addresses = HashSet::new();
        for record in records {
            record.check().map_err(FleetError::Invalid)?;
            if self.devices.contains_key(&record.id) || !ids.insert(record.id) {
                return conflict(format!("device ID {} is already used", record.id));
            }
            if !ports.insert(record.port) {
                return conflict(format!("two devices share port {}", record.port));
            }
            if let Some(address) = record.address
                && !addresses.insert(address)
            {
                return conflict(format!("two devices share address {address}"));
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
        if let Some(address) = record.address
            && let Some(other) = other(self.addresses.get(&address))
        {
            let message = format!("address {address} already belongs to device {other:?}");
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

fn check_address(network: Option<Network>, address: Ipv4Addr) -> Result<(), FleetError> {
    match network.filter(|network| !network.has_host(address)) {
        Some(network) => Err(FleetError::Invalid(format!(
            "address {address} is not a device address in {network}"
        ))),
        None => Ok(()),
    }
}

/// Combines the policies that reach a device.
fn faults_of(policies: &Policies, record: &DeviceRecord) -> EffectiveFaults {
    effective_faults(policies.values(), record.id, &record.tags)
}

/// What does not change while MockNet runs.
pub struct Setup {
    pub seed: u64,
    pub addressing: Addressing,
    /// The built-in profiles of this release.
    pub built_in: Shipped,
    pub server: Server,
    pub file_limit: FileLimit,
}

/// What only one edit at a time may touch.
struct Writer {
    store: Store,
    next_device_id: u32,
}

pub struct Fleet {
    setup: Setup,
    state: RwLock<State>,
    writer: Mutex<Writer>,
}

/// Opened addresses that nothing is served on yet.
type Bindings = HashMap<SocketAddr, Binding>;

/// A device whose address, faults or both change.
struct Move {
    old: Arc<DeviceEntry>,
    faults: Faults,
    was: Option<SocketAddr>,
    now: Option<SocketAddr>,
}

type Built = Vec<(DeviceRecord, Arc<Device>)>;

/// Where a device is reachable. Nothing listens for one that is disabled or
/// refuses every connection.
fn open_at(addressing: &Addressing, record: &DeviceRecord, faults: &Faults) -> Option<SocketAddr> {
    let open = record.enabled && !faults.refuses_all();
    open.then(|| addressing.local(record))
}

impl Fleet {
    /// The first contents of a new database.
    pub fn plan(
        profiles: Vec<(ProfileSource, String)>,
        devices: Vec<NewDevice>,
        bulk: Vec<BulkDevices>,
        policies: Vec<FaultPolicy>,
    ) -> Result<Contents, FleetError> {
        let (devices, next_device_id) = State::default().plan(devices, bulk, 1)?;
        let mut by_name = Policies::new();
        for policy in policies {
            let name = policy.name.clone();
            if by_name.insert(name.clone(), policy).is_some() {
                let message = format!("there are two fault policies named {name:?}");
                return Err(FleetError::Conflict(message));
            }
        }
        let named = |(source, yaml): (ProfileSource, String)| {
            StoredProfile::built_in(source.name().to_owned(), yaml)
        };
        Ok(Contents {
            profiles: profiles.into_iter().map(named).collect(),
            deleted_profiles: BTreeSet::new(),
            bases_known: true,
            devices,
            next_device_id,
            policies: by_name,
        })
    }

    /// Checks and serves what the database contains, or `new` contents, which
    /// are then stored.
    pub async fn start(
        setup: Setup,
        mut store: Store,
        mut contents: Contents,
        new: bool,
    ) -> Result<Arc<Self>, FleetError> {
        let mut state = State::default();
        let mut updated = Vec::new();
        let bases_known = contents.bases_known;
        if !new {
            let (seed, shipped) = (setup.seed, setup.built_in.clone());
            (contents, updated) = blocking(move || {
                if !bases_known {
                    built_in::find_bases(&mut contents);
                }
                let devices = contents.devices.clone();
                let updated = built_in::update(&mut contents, &shipped, |profiles| {
                    try_profiles(seed, profiles, &devices)
                });
                Ok((contents, updated))
            })
            .await?;
        }
        state.profiles = compile(read_profiles(&contents.profiles)?)?;
        let mut moved = Vec::new();
        if let Some(network) = setup.addressing.network() {
            let ids = move_into(network, &mut contents.devices);
            state.assign_addresses(network, &mut contents.devices)?;
            moved.extend(contents.devices.iter().filter(|r| ids.contains(&r.id)));
        }
        state.check_new(&contents.devices)?;
        let ids: HashSet<u32> = contents.devices.iter().map(|record| record.id).collect();
        check_policies(&contents.policies, |id| ids.contains(&id))?;
        state.policies = contents.policies.clone();
        let profiles = state.profiles_for(&contents.devices)?;
        let (seed, devices) = (setup.seed, contents.devices.clone());
        let built = blocking(move || build(seed, devices, &profiles)).await?;

        let enabled = built.iter().filter(|(record, _)| record.enabled).count();
        match setup.addressing {
            Addressing::Port { .. } => {
                setup.file_limit.check(enabled)?;
                setup.file_limit.warn_if_tight(enabled);
            }
            Addressing::Ip { .. } => setup.file_limit.warn_if_tight_for_sessions(enabled),
        }
        let open = built.iter().filter_map(|(record, _)| {
            let faults = faults_of(&state.policies, record).faults;
            open_at(&setup.addressing, record, &faults)
        });
        let open: Vec<SocketAddr> = open.collect();
        let bindings = bind(&setup.server, open).await?;
        if new {
            store.fill(&contents).await?;
        } else {
            if !moved.is_empty() {
                let moved: Vec<DeviceRecord> = moved.into_iter().cloned().collect();
                store.put_devices(&moved).await?;
            }
            if !bases_known {
                updated.clone_from(&contents.profiles);
            }
            if !updated.is_empty() {
                let deleted = &contents.deleted_profiles;
                store.update_built_in(&updated, deleted).await?;
            }
        }
        let fleet = Self {
            setup,
            state: RwLock::new(state),
            writer: Mutex::new(Writer {
                store,
                next_device_id: contents.next_device_id,
            }),
        };
        fleet.add(built, bindings);
        fleet.setup.server.start();
        Ok(Arc::new(fleet))
    }

    pub fn addressing(&self) -> &Addressing {
        &self.setup.addressing
    }

    /// Every device takes a file for its listener in port mode only.
    fn check_file_limit(&self, enabled: usize) -> Result<(), TooManyDevices> {
        match self.setup.addressing {
            Addressing::Port { .. } => self.setup.file_limit.check(enabled),
            Addressing::Ip { .. } => Ok(()),
        }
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
            let (records, next_id, profiles, enabled, open) = {
                let state = fleet.read();
                let (mut records, next_id) = state.plan(devices, bulk, writer.next_device_id)?;
                if let Some(network) = fleet.addressing().network() {
                    state.assign_addresses(network, &mut records)?;
                }
                state.check_new(&records)?;
                let profiles = state.profiles_for(&records)?;
                let existing = state.devices.values().map(|entry| &entry.record);
                let all = existing.chain(&records);
                let enabled = all.filter(|record| record.enabled).count();
                let open = records.iter().filter_map(|record| {
                    let faults = faults_of(&state.policies, record).faults;
                    open_at(fleet.addressing(), record, &faults)
                });
                let open: Vec<SocketAddr> = open.collect();
                (records, next_id, profiles, enabled, open)
            };
            fleet.check_file_limit(enabled)?;
            let (seed, copy) = (fleet.setup.seed, records.clone());
            let built = blocking(move || build(seed, copy, &profiles)).await?;
            let bindings = bind(&fleet.setup.server, open).await?;
            writer.store.add_devices(&records, next_id).await?;
            writer.next_device_id = next_id;
            fleet.add(built, bindings);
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
    /// change must not touch hostnames, ports or addresses: they are only compared with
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
            let network = fleet.addressing().network();
            let (moves, records, profiles, enabled) = {
                let state = fleet.read();
                let mut moves = Vec::with_capacity(ids.len());
                let mut records = Vec::with_capacity(ids.len());
                for id in ids {
                    let old = state.device(id)?;
                    let record = old.record.updated(change(&old.record));
                    record.check().map_err(FleetError::Invalid)?;
                    if let Some(address) = record.address {
                        check_address(network, address)?;
                    }
                    state.check_unique(&record)?;
                    let faults = faults_of(&state.policies, &record).faults;
                    moves.push(Move {
                        was: open_at(fleet.addressing(), &old.record, &old.endpoint.faults()),
                        now: open_at(fleet.addressing(), &record, &faults),
                        old,
                        faults,
                    });
                    records.push(record);
                }
                let profiles = state.profiles_for(&records)?;
                let all = state.devices.values();
                let enabled = all.filter(|entry| entry.record.enabled).count();
                (moves, records, profiles, enabled)
            };
            let (seed, copy) = (fleet.setup.seed, records.clone());
            let built = blocking(move || build(seed, copy, &profiles)).await?;

            let pairs = moves.iter().zip(&records);
            let added = pairs.filter(|(m, new)| new.enabled && !m.old.record.enabled);
            let added = added.count();
            if added > 0 {
                fleet.check_file_limit(enabled + added)?;
            }
            let mut bindings = fleet.bind_new(&moves).await?;
            writer.store.put_devices(&records).await?;

            for (mut step, (record, device)) in moves.into_iter().zip(built) {
                let endpoint = &step.old.endpoint;
                let endpoint = if step.old.record.enabled && !record.enabled {
                    endpoint.close();
                    Arc::new(Endpoint::new(device, step.faults))
                } else {
                    endpoint.update(device);
                    Arc::clone(endpoint)
                };
                let entry = Arc::new(DeviceEntry { record, endpoint });
                fleet.write().insert(Arc::clone(&entry));
                step.old = entry;
                fleet.apply(step, &mut bindings).await;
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
            let mut policies = fleet.read().policies.clone();
            for policy in policies.values_mut() {
                for id in &ids {
                    policy.devices.remove(id);
                }
            }
            writer.store.delete_devices(&ids, &policies).await?;
            fleet.write().policies = policies;
            for id in ids {
                let entry = fleet.write().remove(id);
                if let Some(entry) = entry {
                    let address = fleet.addressing().local(&entry.record);
                    fleet.setup.server.stop(address).await;
                    entry.endpoint.close();
                }
            }
            Ok(())
        })
        .await
    }

    pub fn policies(&self) -> Policies {
        self.read().policies.clone()
    }

    /// What applies to a device, and which policy each setting comes from.
    pub fn faults(&self, record: &DeviceRecord) -> EffectiveFaults {
        faults_of(&self.read().policies, record)
    }

    /// Changes the fault policies: completely, or not at all. Open sessions
    /// notice with their next command.
    pub async fn change_policies<T: Send + 'static>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Policies) -> Result<T, FleetError> + Send + 'static,
    ) -> Result<T, FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            let mut policies = fleet.policies();
            let result = change(&mut policies)?;
            let moves: Vec<Move> = {
                let state = fleet.read();
                check_policies(&policies, |id| state.devices.contains_key(&id))?;
                let step = |old: &Arc<DeviceEntry>| {
                    let faults = faults_of(&policies, &old.record).faults;
                    Move {
                        was: open_at(fleet.addressing(), &old.record, &old.endpoint.faults()),
                        now: open_at(fleet.addressing(), &old.record, &faults),
                        old: Arc::clone(old),
                        faults,
                    }
                };
                state.devices.values().map(step).collect()
            };
            let mut bindings = fleet.bind_new(&moves).await?;
            writer.store.put_policies(&policies).await?;
            fleet.write().policies = policies;
            for step in moves {
                fleet.apply(step, &mut bindings).await;
            }
            Ok(result)
        })
        .await
    }

    /// Makes random faults repeat as if MockNet had just started.
    pub fn restart_faults(&self) {
        for entry in self.read().devices.values() {
            entry.endpoint.restart_faults();
        }
    }

    /// Opens the addresses that devices move to.
    async fn bind_new(&self, moves: &[Move]) -> Result<Bindings, FleetError> {
        let new = moves.iter().filter(|step| step.now != step.was);
        let new: Vec<SocketAddr> = new.filter_map(|step| step.now).collect();
        bind(&self.setup.server, new).await
    }

    /// Lets a device use its new faults and address.
    async fn apply(&self, step: Move, bindings: &mut Bindings) {
        let endpoint = &step.old.endpoint;
        endpoint.set_faults(step.faults);
        if let Some(address) = step.was.filter(|_| step.was != step.now) {
            self.setup.server.stop(address).await;
        }
        if let Some(address) = step.now
            && let Some(binding) = bindings.remove(&address)
        {
            self.setup.server.serve(binding, Arc::clone(endpoint));
        }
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
            let name = source.name();
            let stored = fleet.read().profiles.get(name).cloned();
            let base = match (stored, replace) {
                (Some(_), false) => {
                    let message = format!("there already is a profile named {name:?}");
                    return Err(FleetError::Conflict(message));
                }
                (None, true) => return Err(no_profile(name)),
                (stored, _) => stored.and_then(|entry| entry.base),
            };
            let yaml = yaml.into();
            fleet.save(&mut writer, Draft { source, yaml, base }).await
        })
        .await
    }

    /// How the profiles compare with the built-in ones of this release.
    pub fn built_in_profiles(&self) -> Vec<BuiltInProfile> {
        let state = self.read();
        let shipped = self.setup.built_in.iter();
        let profiles = shipped.map(|(name, yaml)| {
            let stored = state.profiles.get(name);
            let stored = stored.map(|entry| (entry.yaml.as_ref(), entry.base.as_deref()));
            built_in::describe(name, yaml, stored)
        });
        profiles.collect()
    }

    /// Replaces a profile with the built-in one of this release, or brings that
    /// back if it was deleted.
    pub async fn restore_profile(
        self: &Arc<Self>,
        name: String,
    ) -> Result<ProfileEntry, FleetError> {
        let fleet = Arc::clone(self);
        finish(async move {
            let mut writer = fleet.writer.lock().await;
            let yaml = fleet.setup.built_in.get(&name);
            let yaml = yaml
                .ok_or_else(|| FleetError::NotFound(format!("built-in profile named {name:?}")))?;
            let source = ProfileSource::from_yaml(yaml)?;
            let yaml: Arc<str> = yaml.as_str().into();
            let base = Some(Arc::clone(&yaml));
            fleet.save(&mut writer, Draft { source, yaml, base }).await
        })
        .await
    }

    /// Checks, stores and applies a profile.
    async fn save(&self, writer: &mut Writer, draft: Draft) -> Result<ProfileEntry, FleetError> {
        let name = draft.source.name().to_owned();
        let stored = StoredProfile {
            name: name.clone(),
            yaml: draft.yaml.to_string(),
            base: draft.base.as_deref().map(str::to_owned),
        };
        let (sources, mut records) = {
            let state = self.read();
            let others = state.profiles.values();
            let others = others.filter(|entry| entry.source.name() != name);
            let mut sources: Vec<Draft> = others
                .map(|entry| Draft {
                    source: entry.source.as_ref().clone(),
                    yaml: Arc::clone(&entry.yaml),
                    base: entry.base.clone(),
                })
                .collect();
            sources.push(draft);
            let devices = state.devices.values();
            let records: Vec<_> = devices.map(|entry| entry.record.clone()).collect();
            (sources, records)
        };
        let (seed, edited) = (self.setup.seed, name.clone());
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
        writer.store.put_profile(&stored).await?;

        let mut state = self.write();
        state.profiles.extend(changed);
        for (record, device) in built {
            if let Some(entry) = state.devices.get(&record.id) {
                entry.endpoint.update(device);
            }
        }
        let entry = state.profiles.get(&name).cloned();
        entry.ok_or_else(|| no_profile(&name))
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
        let seed = self.setup.seed;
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
            let is_built_in =
                fleet.profile(&name)?.base.is_some() || fleet.setup.built_in.contains_key(&name);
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
            writer.store.delete_profile(&name, is_built_in).await?;
            fleet.write().profiles.remove(&name);
            Ok(())
        })
        .await
    }

    /// Adds devices that passed every check.
    fn add(&self, built: Built, mut bindings: Bindings) {
        let mut state = self.write();
        for (record, device) in built {
            let faults = faults_of(&state.policies, &record).faults;
            let endpoint = Arc::new(Endpoint::new(device, faults));
            if let Some(binding) = bindings.remove(&self.addressing().local(&record)) {
                self.setup.server.serve(binding, Arc::clone(&endpoint));
            }
            state.insert(Arc::new(DeviceEntry { record, endpoint }));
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

fn read_profiles(stored: &[StoredProfile]) -> Result<Vec<Draft>, FleetError> {
    let draft = |profile: &StoredProfile| {
        Ok(Draft {
            source: ProfileSource::from_yaml(&profile.yaml)?,
            yaml: profile.yaml.as_str().into(),
            base: profile.base.as_deref().map(Into::into),
        })
    };
    stored.iter().map(draft).collect()
}

fn compile(drafts: Vec<Draft>) -> Result<BTreeMap<String, ProfileEntry>, FleetError> {
    let compiled = compile_all(drafts.iter().map(|draft| draft.source.clone()))?;
    let entry = |draft: Draft| {
        let name = draft.source.name().to_owned();
        let compiled = Arc::clone(compiled.get(&name)?);
        let entry = ProfileEntry {
            source: Arc::new(draft.source),
            yaml: draft.yaml,
            base: draft.base,
            compiled,
        };
        Some((name, entry))
    };
    Ok(drafts.into_iter().filter_map(entry).collect())
}

/// Checks that profiles compile and suit the devices.
fn try_profiles(
    seed: u64,
    profiles: &[StoredProfile],
    devices: &[DeviceRecord],
) -> Result<(), FleetError> {
    let state = State {
        profiles: compile(read_profiles(profiles)?)?,
        ..State::default()
    };
    // Not in use by any device yet, so `profiles_for` looks at these alone.
    let used = state.profiles_for(devices)?;
    build(seed, devices.to_vec(), &used)?;
    Ok(())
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

/// Opens addresses.
async fn bind(
    server: &Server,
    addresses: impl IntoIterator<Item = SocketAddr>,
) -> Result<Bindings, FleetError> {
    let mut bindings = Bindings::new();
    for address in addresses {
        bindings.insert(address, server.bind(address).await?);
    }
    Ok(bindings)
}

/// Takes away addresses outside the network, which the configuration file can
/// change. Returns the IDs of the devices that need an address.
fn move_into(network: Network, records: &mut [DeviceRecord]) -> HashSet<u32> {
    let mut outside = 0;
    let mut ids = HashSet::new();
    for record in records {
        if record.address.is_some_and(|a| !network.has_host(a)) {
            record.address = None;
            outside += 1;
        }
        if record.address.is_none() {
            ids.insert(record.id);
        }
    }
    if outside > 0 {
        warn!("{outside} devices had addresses outside {network} and get new ones");
    }
    ids
}

fn check_policies(policies: &Policies, exists: impl Fn(u32) -> bool) -> Result<(), FleetError> {
    for policy in policies.values() {
        policy.check().map_err(FleetError::Invalid)?;
        if let Some(id) = policy.devices.iter().find(|id| !exists(**id)) {
            let name = &policy.name;
            let message =
                format!("fault policy {name:?} names device ID {id}, which does not exist");
            return Err(FleetError::Invalid(message));
        }
    }
    Ok(())
}
