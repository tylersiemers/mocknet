//! What clients do: counters, response times, and which commands they send.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mocknet_core::normalize;
use mocknet_ssh::{Command, Fault, FaultKind, Login, Observer};
use serde::Serialize;
use utoipa::ToSchema;

/// Upper limits in seconds of the response time buckets. Slower commands go
/// into one more bucket.
pub const BUCKETS: [f64; 15] = [
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
];

/// Commands to keep per table. A client can make up any number of them.
const MAX_COMMANDS: usize = 1000;
const MAX_COMMAND_LENGTH: usize = 200;
const MAX_USERNAME_LENGTH: usize = 64;
/// Session events to keep until the next live update.
const MAX_SESSION_EVENTS: usize = 50;
/// What to remember of each device.
const MAX_DEVICE_ACTIVITY: usize = 20;
/// Devices are spread over this many locks, so that sessions rarely wait.
const SHARDS: usize = 64;

#[derive(Debug)]
pub struct Activity {
    connections_open: AtomicI64,
    sessions_active: AtomicI64,
    connections: AtomicU64,
    logins: AtomicU64,
    login_failures: AtomicU64,
    commands: AtomicU64,
    unmatched: AtomicU64,
    response_times: [AtomicU64; BUCKETS.len() + 1],
    response_microseconds: AtomicU64,
    faults: Mutex<FaultCounts>,
    top: Mutex<CommandTable>,
    missing: Mutex<CommandTable>,
    sessions: Mutex<SessionEvents>,
    devices: [Mutex<HashMap<u32, VecDeque<DeviceActivity>>>; SHARDS],
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            connections_open: AtomicI64::default(),
            sessions_active: AtomicI64::default(),
            connections: AtomicU64::default(),
            logins: AtomicU64::default(),
            login_failures: AtomicU64::default(),
            commands: AtomicU64::default(),
            unmatched: AtomicU64::default(),
            response_times: Default::default(),
            response_microseconds: AtomicU64::default(),
            faults: Mutex::default(),
            top: Mutex::default(),
            missing: Mutex::default(),
            sessions: Mutex::default(),
            // Arrays this long have no default of their own.
            devices: std::array::from_fn(|_| Mutex::default()),
        }
    }
}

/// Counters since the server started, and gauges, at one moment.
#[derive(Debug, Clone, Default)]
pub struct Totals {
    pub connections_open: i64,
    pub sessions_active: i64,
    pub connections: u64,
    pub logins: u64,
    pub login_failures: u64,
    pub commands: u64,
    pub unmatched: u64,
    pub response_times: [u64; BUCKETS.len() + 1],
    pub response_seconds: f64,
}

/// Faults that were injected since the server started. Delays and slow output
/// are not counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct FaultCounts {
    /// Without those on closed ports, which MockNet never sees.
    pub connections_refused: u64,
    pub connections_hung: u64,
    /// Connections whose logins were rejected although they were right.
    pub logins_rejected: u64,
    pub sessions_dropped: u64,
    /// Connections closed because the device already had too many.
    pub over_session_limit: u64,
}

/// How often clients of one profile sent a command.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CommandCount {
    /// As typed, except for repeated spaces.
    pub command: String,
    pub profile: String,
    pub count: u64,
    /// Unix time in milliseconds.
    pub last_seen_ms: u64,
    pub last_device_id: u32,
    pub last_hostname: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionEventKind {
    LoggedIn,
    LoginFailed,
    LoggedOut,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SessionEvent {
    /// Unix time in milliseconds.
    pub time_ms: u64,
    pub kind: SessionEventKind,
    pub device_id: u32,
    pub hostname: String,
    pub username: String,
    /// Address and port of the client.
    pub client: String,
}

/// The latest session events since the previous update.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct SessionEvents {
    /// Oldest first.
    #[schema(value_type = Vec<SessionEvent>)]
    pub events: VecDeque<SessionEvent>,
    /// Earlier events that were left out because there were too many.
    pub omitted: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceActivityKind {
    LoggedIn,
    LoginFailed,
    LoggedOut,
    Command,
    /// A command that got the unknown-command error.
    UnmatchedCommand,
    /// Something that MockNet did wrong on purpose.
    Fault,
}

/// Something a client did on one device.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DeviceActivity {
    /// Unix time in milliseconds.
    pub time_ms: u64,
    pub kind: DeviceActivityKind,
    /// The command, the username and address of the client, or the fault.
    pub text: String,
}

impl Activity {
    pub fn totals(&self) -> Totals {
        Totals {
            connections_open: self.connections_open.load(Relaxed),
            sessions_active: self.sessions_active.load(Relaxed),
            connections: self.connections.load(Relaxed),
            logins: self.logins.load(Relaxed),
            login_failures: self.login_failures.load(Relaxed),
            commands: self.commands.load(Relaxed),
            unmatched: self.unmatched.load(Relaxed),
            response_times: std::array::from_fn(|i| self.response_times[i].load(Relaxed)),
            response_seconds: Duration::from_micros(self.response_microseconds.load(Relaxed))
                .as_secs_f64(),
        }
    }

    pub fn fault_counts(&self) -> FaultCounts {
        *lock(&self.faults)
    }

    /// The most-used commands, most frequent first.
    pub fn top_commands(&self, limit: usize) -> Vec<CommandCount> {
        lock(&self.top).list(limit)
    }

    /// Commands that got the unknown-command error, most frequent first.
    pub fn unmatched_commands(&self, limit: usize) -> Vec<CommandCount> {
        lock(&self.missing).list(limit)
    }

    pub fn clear_unmatched_commands(&self) {
        *lock(&self.missing) = CommandTable::default();
    }

    /// Forgets one unmatched command of one profile.
    pub fn forget_unmatched_command(&self, profile: &str, command: &str) {
        lock(&self.missing).remove(profile, command);
    }

    /// What clients last did on a device, newest first.
    pub fn device_activity(&self, id: u32) -> Vec<DeviceActivity> {
        let devices = lock(self.shard(id));
        let activity = devices.get(&id).into_iter().flatten();
        activity.rev().cloned().collect()
    }

    /// How many devices have activity to remember.
    pub fn devices_seen(&self) -> usize {
        self.devices.iter().map(|shard| lock(shard).len()).sum()
    }

    /// Frees the memory of deleted devices.
    pub fn forget_devices_except(&self, ids: &HashSet<u32>) {
        for shard in &self.devices {
            lock(shard).retain(|id, _| ids.contains(id));
        }
    }

    fn shard(&self, id: u32) -> &Mutex<HashMap<u32, VecDeque<DeviceActivity>>> {
        &self.devices[id as usize % SHARDS]
    }

    fn device_event(&self, id: u32, kind: DeviceActivityKind, text: String) {
        let time_ms = now_ms();
        let mut devices = lock(self.shard(id));
        let activity = devices.entry(id).or_default();
        if activity.len() == MAX_DEVICE_ACTIVITY {
            activity.pop_front();
        }
        activity.push_back(DeviceActivity {
            time_ms,
            kind,
            text,
        });
    }

    /// Removes and returns what happened since the last call.
    pub fn take_session_events(&self) -> SessionEvents {
        std::mem::take(&mut *lock(&self.sessions))
    }

    fn session_event(&self, kind: SessionEventKind, login: &Login<'_>) {
        let printable = login.username.chars().filter(|c| !c.is_control());
        let event = SessionEvent {
            time_ms: now_ms(),
            kind,
            device_id: login.device.id(),
            hostname: login.device.hostname().to_owned(),
            username: printable.take(MAX_USERNAME_LENGTH).collect(),
            client: login.client.to_string(),
        };
        let device_kind = match kind {
            SessionEventKind::LoggedIn => DeviceActivityKind::LoggedIn,
            SessionEventKind::LoginFailed => DeviceActivityKind::LoginFailed,
            SessionEventKind::LoggedOut => DeviceActivityKind::LoggedOut,
        };
        let text = format!("{} from {}", event.username, event.client);
        self.device_event(event.device_id, device_kind, text);
        let mut sessions = lock(&self.sessions);
        if sessions.events.len() == MAX_SESSION_EVENTS {
            sessions.events.pop_front();
            sessions.omitted += 1;
        }
        sessions.events.push_back(event);
    }
}

impl Observer for Activity {
    fn connected(&self) {
        self.connections.fetch_add(1, Relaxed);
        self.connections_open.fetch_add(1, Relaxed);
    }

    fn disconnected(&self) {
        self.connections_open.fetch_sub(1, Relaxed);
    }

    fn logged_in(&self, login: &Login<'_>) {
        self.logins.fetch_add(1, Relaxed);
        self.sessions_active.fetch_add(1, Relaxed);
        self.session_event(SessionEventKind::LoggedIn, login);
    }

    fn login_failed(&self, login: &Login<'_>) {
        self.login_failures.fetch_add(1, Relaxed);
        self.session_event(SessionEventKind::LoginFailed, login);
    }

    fn logged_out(&self, login: &Login<'_>) {
        self.sessions_active.fetch_sub(1, Relaxed);
        self.session_event(SessionEventKind::LoggedOut, login);
    }

    fn command(&self, command: &Command<'_>) {
        self.commands.fetch_add(1, Relaxed);
        let seconds = command.elapsed.as_secs_f64();
        let bucket = BUCKETS.partition_point(|limit| *limit < seconds);
        self.response_times[bucket].fetch_add(1, Relaxed);
        let microseconds = u64::try_from(command.elapsed.as_micros()).unwrap_or(u64::MAX);
        self.response_microseconds.fetch_add(microseconds, Relaxed);

        let mut text = normalize(command.line);
        if let Some((end, _)) = text.char_indices().nth(MAX_COMMAND_LENGTH) {
            text.truncate(end);
        }
        lock(&self.top).add(&text, command);
        if command.unmatched {
            self.unmatched.fetch_add(1, Relaxed);
            lock(&self.missing).add(&text, command);
        }
        let kind = if command.unmatched {
            DeviceActivityKind::UnmatchedCommand
        } else {
            DeviceActivityKind::Command
        };
        self.device_event(command.device.id(), kind, text);
    }

    fn fault(&self, fault: &Fault<'_>) {
        let text = {
            let mut counts = lock(&self.faults);
            let (count, text) = match fault.kind {
                FaultKind::ConnectionRefused => {
                    (&mut counts.connections_refused, "Refused a connection")
                }
                FaultKind::ConnectionHung => {
                    (&mut counts.connections_hung, "Left a connection hanging")
                }
                FaultKind::LoginRejected => (&mut counts.logins_rejected, "Rejected a good login"),
                FaultKind::SessionDropped => (&mut counts.sessions_dropped, "Dropped a session"),
                FaultKind::SessionLimit => (
                    &mut counts.over_session_limit,
                    "Closed a connection over the session limit",
                ),
            };
            *count += 1;
            text
        };
        let text = format!("{text} from {}", fault.client);
        self.device_event(fault.device.id(), DeviceActivityKind::Fault, text);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX))
}

/// Counts by profile, then by command.
#[derive(Debug, Default)]
struct CommandTable {
    counts: HashMap<String, HashMap<String, Seen>>,
    size: usize,
}

#[derive(Debug)]
struct Seen {
    count: u64,
    last_seen_ms: u64,
    last_device_id: u32,
    last_hostname: String,
}

impl CommandTable {
    fn add(&mut self, text: &str, command: &Command<'_>) {
        let device = command.device;
        let profile = device.profile().name();
        let known = self.counts.get_mut(profile).and_then(|c| c.get_mut(text));
        if let Some(seen) = known {
            seen.count += 1;
            seen.last_seen_ms = now_ms();
            if seen.last_device_id != device.id() {
                seen.last_device_id = device.id();
                device.hostname().clone_into(&mut seen.last_hostname);
            }
            return;
        }
        let seen = Seen {
            count: 1,
            last_seen_ms: now_ms(),
            last_device_id: device.id(),
            last_hostname: device.hostname().to_owned(),
        };
        let commands = self.counts.entry(profile.to_owned()).or_default();
        commands.insert(text.to_owned(), seen);
        self.size += 1;
        // Making room for many at once keeps the cost of each command low.
        if self.size > 2 * MAX_COMMANDS {
            self.shrink();
        }
    }

    fn remove(&mut self, profile: &str, command: &str) {
        let commands = self.counts.get_mut(profile);
        if commands.and_then(|c| c.remove(command)).is_some() {
            self.size -= 1;
        }
    }

    /// Forgets the rarest commands; among equals, the ones not seen for longest.
    fn shrink(&mut self) {
        let mut rows: Vec<_> = std::mem::take(&mut self.counts)
            .into_iter()
            .flat_map(|(profile, commands)| {
                let row = move |(command, seen)| (profile.clone(), command, seen);
                commands.into_iter().map(row)
            })
            .collect();
        rows.sort_by_key(|(_, _, seen): &(String, String, Seen)| {
            std::cmp::Reverse((seen.count, seen.last_seen_ms))
        });
        rows.truncate(MAX_COMMANDS);
        self.size = rows.len();
        for (profile, command, seen) in rows {
            self.counts
                .entry(profile)
                .or_default()
                .insert(command, seen);
        }
    }

    fn list(&self, limit: usize) -> Vec<CommandCount> {
        let mut rows: Vec<_> = self
            .counts
            .iter()
            .flat_map(|(profile, commands)| commands.iter().map(move |(c, s)| (profile, c, s)))
            .collect();
        rows.sort_by_key(|(profile, command, seen)| {
            (std::cmp::Reverse(seen.count), *profile, *command)
        });
        rows.truncate(limit.min(MAX_COMMANDS));
        rows.into_iter()
            .map(|(profile, command, seen)| CommandCount {
                command: command.clone(),
                profile: profile.clone(),
                count: seen.count,
                last_seen_ms: seen.last_seen_ms,
                last_device_id: seen.last_device_id,
                last_hostname: seen.last_hostname.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use mocknet_core::{Credentials, Device, DeviceSpec, Origin, Profile};

    use super::*;

    fn device() -> Device {
        let profile = Profile::from_yaml(
            "{ name: p, vendor: V, os: O, initial_mode: m, modes: { m: { prompt: '>' } }, unknown_command: what }",
        );
        let spec = DeviceSpec {
            id: 1,
            hostname: "one".into(),
            credentials: Credentials::AcceptAny,
            variables: BTreeMap::new(),
            commands: Vec::new(),
        };
        Device::new(1, spec, Arc::new(profile.unwrap())).unwrap()
    }

    fn send(activity: &Activity, device: &Device, line: &str, milliseconds: u64) {
        activity.command(&Command {
            device,
            line,
            origin: &Origin::Unknown,
            unmatched: true,
            elapsed: Duration::from_millis(milliseconds),
        });
    }

    #[test]
    fn commands_are_counted_and_timed() {
        let (activity, device) = (Activity::default(), device());
        send(&activity, &device, "show  me ", 1);
        send(&activity, &device, "show me", 60_000);
        send(&activity, &device, "other", 1);
        let top = activity.unmatched_commands(1);
        assert_eq!((top[0].command.as_str(), top[0].count), ("show me", 2));
        let totals = activity.totals();
        assert_eq!((totals.commands, totals.unmatched), (3, 3));
        assert_eq!(totals.response_times[3], 2, "limits are inclusive");
        assert_eq!(totals.response_times[BUCKETS.len()], 1);
    }

    #[test]
    fn made_up_commands_do_not_push_out_common_ones_or_fill_memory() {
        let (activity, device) = (Activity::default(), device());
        send(&activity, &device, "common", 1);
        send(&activity, &device, "common", 1);
        for i in 0..10_000 {
            send(&activity, &device, &format!("{i} {}", "é".repeat(500)), 1);
        }
        let table = lock(&activity.missing);
        assert!(table.size <= 2 * MAX_COMMANDS);
        let rows = table.list(usize::MAX);
        assert_eq!(rows[0].command, "common");
        assert_eq!(rows[1].command.chars().count(), MAX_COMMAND_LENGTH);
    }

    #[test]
    fn a_storm_of_session_events_is_cut_short() {
        let (activity, device) = (Activity::default(), device());
        for i in 0..60 {
            activity.login_failed(&Login {
                device: &device,
                username: &format!("user{i}\n"),
                client: "192.0.2.1:1".parse().unwrap(),
            });
        }
        let taken = activity.take_session_events();
        assert_eq!((taken.events.len(), taken.omitted), (50, 10));
        assert_eq!(taken.events[49].username, "user59");
        assert_eq!(activity.take_session_events().events.len(), 0);
    }

    #[test]
    fn a_device_remembers_only_what_happened_last() {
        let (activity, device) = (Activity::default(), device());
        for i in 0..30 {
            send(&activity, &device, &format!("show {i}"), 1);
        }
        let recent = activity.device_activity(1);
        assert_eq!(recent.len(), MAX_DEVICE_ACTIVITY);
        assert_eq!(recent[0].text, "show 29");
        assert_eq!(recent[0].kind, DeviceActivityKind::UnmatchedCommand);
        assert_eq!(activity.device_activity(2).len(), 0);

        activity.forget_unmatched_command("p", "show 1");
        activity.forget_unmatched_command("p", "never sent");
        let left = activity.unmatched_commands(100);
        assert_eq!(left.len(), 29);
        assert!(left.iter().all(|row| row.command != "show 1"));

        assert_eq!(activity.devices_seen(), 1);
        activity.forget_devices_except(&HashSet::new());
        assert_eq!(activity.devices_seen(), 0);
    }
}
