//! Live updates: one summary per second, however many clients or devices.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::broadcast;
use utoipa::ToSchema;

use crate::activity::{Activity, BUCKETS, SessionEvents, Totals};
use crate::fleet::Fleet;

const INTERVAL: Duration = Duration::from_secs(1);
/// Updates a slow client can fall behind before it misses some.
const BACKLOG: usize = 8;
/// Seconds of metrics to keep, so that charts do not start empty.
const HISTORY: usize = 300;

/// Load over the last second.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Metrics {
    /// Unix time in milliseconds.
    pub time_ms: u64,
    pub devices: usize,
    pub devices_enabled: usize,
    /// Open TCP connections, including those that have not logged in.
    pub connections_open: i64,
    pub sessions_active: i64,
    pub connections_per_second: f64,
    pub logins_per_second: f64,
    pub login_failures_per_second: f64,
    pub commands_per_second: f64,
    pub unmatched_per_second: f64,
    /// Estimated from histogram buckets. Missing if there were no commands.
    pub response_ms_p50: Option<f64>,
    pub response_ms_p99: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Update {
    pub metrics: Metrics,
    pub sessions: SessionEvents,
}

pub struct Live {
    updates: broadcast::Sender<Arc<Update>>,
    latest: RwLock<Arc<Update>>,
    /// Oldest first.
    history: RwLock<VecDeque<Metrics>>,
}

impl Live {
    /// Starts a task that runs until this is dropped.
    pub fn start(fleet: Arc<Fleet>, activity: Arc<Activity>) -> Arc<Self> {
        let live = Arc::new(Self {
            updates: broadcast::Sender::new(BACKLOG),
            latest: RwLock::default(),
            history: RwLock::default(),
        });
        let weak = Arc::downgrade(&live);
        tokio::spawn(async move {
            let mut timer = tokio::time::interval(INTERVAL);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let (mut before, mut then) = (activity.totals(), Instant::now());
            loop {
                timer.tick().await;
                let Some(live) = weak.upgrade() else { return };
                let (now, elapsed) = (activity.totals(), then.elapsed());
                then = Instant::now();
                let mut metrics = metrics(&before, &now, elapsed);
                before = now;
                let devices = fleet.devices();
                metrics.devices = devices.len();
                let enabled = devices.iter().filter(|entry| entry.record.enabled);
                metrics.devices_enabled = enabled.count();
                if activity.devices_seen() > devices.len() {
                    let ids: HashSet<u32> = devices.iter().map(|entry| entry.record.id).collect();
                    activity.forget_devices_except(&ids);
                }
                live.remember(metrics.clone());
                let sessions = activity.take_session_events();
                let update = Arc::new(Update { metrics, sessions });
                *live.latest.write().unwrap_or_else(PoisonError::into_inner) = Arc::clone(&update);
                // Fails when nobody is watching.
                let _ = live.updates.send(update);
            }
        });
        live
    }

    pub fn latest(&self) -> Arc<Update> {
        Arc::clone(&self.latest.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The metrics of the last five minutes, oldest first.
    pub fn history(&self) -> Vec<Metrics> {
        let history = self.history.read().unwrap_or_else(PoisonError::into_inner);
        history.iter().cloned().collect()
    }

    fn remember(&self, metrics: Metrics) {
        let mut history = self.history.write().unwrap_or_else(PoisonError::into_inner);
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back(metrics);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Update>> {
        self.updates.subscribe()
    }
}

fn metrics(before: &Totals, now: &Totals, elapsed: Duration) -> Metrics {
    let seconds = elapsed.as_secs_f64().max(0.001);
    let rate = |before: u64, now: u64| (now - before) as f64 / seconds;
    let recent = std::array::from_fn(|i| now.response_times[i] - before.response_times[i]);
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    Metrics {
        time_ms: time.map_or(0, |t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX)),
        connections_open: now.connections_open,
        sessions_active: now.sessions_active,
        connections_per_second: rate(before.connections, now.connections),
        logins_per_second: rate(before.logins, now.logins),
        login_failures_per_second: rate(before.login_failures, now.login_failures),
        commands_per_second: rate(before.commands, now.commands),
        unmatched_per_second: rate(before.unmatched, now.unmatched),
        response_ms_p50: percentile(&recent, 0.50),
        response_ms_p99: percentile(&recent, 0.99),
        ..Metrics::default()
    }
}

/// Assumes that the times in one bucket are spread evenly.
fn percentile(counts: &[u64; BUCKETS.len() + 1], share: f64) -> Option<f64> {
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return None;
    }
    let mut rank = share * total as f64;
    let mut lower = 0.0;
    for (count, upper) in counts.iter().zip(BUCKETS) {
        let count = *count as f64;
        if count > 0.0 && rank <= count {
            return Some((lower + (upper - lower) * rank / count) * 1000.0);
        }
        rank -= count;
        lower = upper;
    }
    Some(lower * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_come_from_the_right_bucket() {
        let mut counts = [0; BUCKETS.len() + 1];
        assert_eq!(percentile(&counts, 0.5), None);
        counts[3] = 98; // up to 1 ms
        counts[8] = 2; // 25 to 50 ms
        let p50 = percentile(&counts, 0.50).unwrap();
        let p99 = percentile(&counts, 0.99).unwrap();
        assert!((0.5..=1.0).contains(&p50), "{p50}");
        assert!((25.0..=50.0).contains(&p99), "{p99}");
        counts = [0; BUCKETS.len() + 1];
        counts[BUCKETS.len()] = 1;
        assert_eq!(percentile(&counts, 0.5), Some(5000.0), "at least");
    }
}
