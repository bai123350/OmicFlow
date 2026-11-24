//! Independent background sampling of registered hosts. A view reads cached
//! observations; rendering or hiding that view does not drive the probes.
use crate::resources::{Counters, Resources};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio::time::{self, Instant, MissedTickBehavior};

const SAMPLE_PERIOD: Duration = Duration::from_secs(15);
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_AGE: Duration = Duration::from_secs(45);
const PROBE_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Availability {
    Pending,
    Ok,
    Degraded,
    Unreachable,
}

#[derive(Serialize)]
pub struct HostStatus {
    pub status: Availability,
    pub stale: bool,
    pub last_success_ms: Option<u64>,
    pub consecutive_failures: u32,
    pub error: Option<String>,
    pub resources: Option<Resources>,
}

struct SampleTime {
    monotonic: Instant,
    wall: SystemTime,
}

impl SampleTime {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn older_than(&self, limit: Duration) -> bool {
        // Monotonic time handles small wall-clock corrections. Wall time also
        // catches suspend on clocks that stop ticking while the OS sleeps.
        self.monotonic.elapsed() > limit || self.wall.elapsed().map_or(true, |age| age > limit)
    }

    fn epoch_ms(&self) -> Option<u64> {
        self.wall
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()
    }
}

#[derive(Default)]
struct Observations {
    success: Option<SampleTime>,
    resources: Option<Resources>,
    failures: u32,
    error: Option<String>,
}

impl Observations {
    fn snapshot(&self) -> HostStatus {
        let status = match self.failures {
            0 if self.success.is_none() => Availability::Pending,
            0 => Availability::Ok,
            1 | 2 => Availability::Degraded,
            _ => Availability::Unreachable,
        };
        HostStatus {
            status,
            stale: self
                .success
                .as_ref()
                .is_some_and(|time| time.older_than(MAX_AGE)),
            last_success_ms: self.success.as_ref().and_then(SampleTime::epoch_ms),
            consecutive_failures: self.failures,
            error: self.error.clone(),
            resources: self.resources.clone(),
        }
    }
}

struct Sampler {
    observations: Arc<Mutex<Observations>>,
    task: JoinHandle<()>,
    subscribers: usize,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct Registry {
    hosts: HashMap<String, Sampler>,
    subscriptions: HashMap<u64, String>,
    next_id: u64,
}

pub struct FleetMonitor {
    registry: Mutex<Registry>,
    slots: Arc<Semaphore>,
}

impl Default for FleetMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl FleetMonitor {
    pub fn new() -> Self {
        Self {
            registry: Mutex::new(Registry::default()),
            slots: Arc::new(Semaphore::new(PROBE_SLOTS)),
        }
    }

    /// Register inside a Tokio runtime. Multiple views of the same host share
    /// its existing probe and each receive their own cancellation token.
    pub fn subscribe<F, Fut>(&self, host: String, probe: F) -> u64
    where
        F: Fn(String) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Counters, String>> + Send + 'static,
    {
        let mut registry = self.registry.lock().expect("monitor registry poisoned");
        let sampler = registry.hosts.entry(host.clone()).or_insert_with(|| {
            let observations = Arc::new(Mutex::new(Observations::default()));
            let task = tokio::spawn(sample_host(
                host.clone(),
                probe,
                self.slots.clone(),
                observations.clone(),
            ));
            Sampler {
                observations,
                task,
                subscribers: 0,
            }
        });
        sampler.subscribers += 1;
        registry.next_id += 1;
        let id = registry.next_id;
        registry.subscriptions.insert(id, host);
        id
    }

    pub fn snapshot(&self, id: u64) -> Option<HostStatus> {
        let registry = self.registry.lock().expect("monitor registry poisoned");
        let host = registry.subscriptions.get(&id)?;
        let result = registry
            .hosts
            .get(host)?
            .observations
            .lock()
            .expect("host observations poisoned")
            .snapshot();
        Some(result)
    }

    /// Take one fresh view per enrolled host for a read-only agent turn.
    pub fn all_snapshots(&self) -> BTreeMap<String, HostStatus> {
        let registry = self.registry.lock().expect("monitor registry poisoned");
        registry
            .hosts
            .iter()
            .map(|(host, sampler)| {
                let state = sampler
                    .observations
                    .lock()
                    .expect("host observations poisoned");
                (host.clone(), state.snapshot())
            })
            .collect()
    }

    pub fn unsubscribe(&self, id: u64) {
        let mut registry = self.registry.lock().expect("monitor registry poisoned");
        let Some(host) = registry.subscriptions.remove(&id) else {
            return;
        };
        if let Some(sampler) = registry.hosts.get_mut(&host) {
            sampler.subscribers -= 1;
            if sampler.subscribers == 0 {
                registry.hosts.remove(&host);
            }
        }
    }

    /// Release a closing view's subscriptions. IDs never get recycled on reset.
    pub fn clear(&self) {
        let mut registry = self.registry.lock().expect("monitor registry poisoned");
        registry.subscriptions.clear();
        registry.hosts.clear();
    }
}

async fn sample_host<F, Fut>(
    host: String,
    probe: F,
    slots: Arc<Semaphore>,
    observations: Arc<Mutex<Observations>>,
) where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Counters, String>>,
{
    let mut timer = time::interval(SAMPLE_PERIOD);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut previous = None;
    loop {
        timer.tick().await;
        let Ok(permit) = slots.acquire().await else {
            return;
        };
        let start = SampleTime::now();
        let result = match time::timeout(SAMPLE_TIMEOUT, probe(host.clone())).await {
            Ok(sample) if !start.older_than(SAMPLE_TIMEOUT) => sample,
            _ => Err("主机资源采样超时".into()),
        };
        drop(permit);
        let mut state = observations.lock().expect("host observations poisoned");
        match result {
            Ok(counters) => {
                if state
                    .success
                    .as_ref()
                    .is_some_and(|t| t.older_than(MAX_AGE))
                {
                    previous = None;
                }
                state.resources = Some(counters.resources(previous.as_ref()));
                state.success = Some(SampleTime::now());
                state.failures = 0;
                state.error = None;
                previous = Some(counters);
            }
            Err(error) => {
                state.failures = state.failures.saturating_add(1);
                state.error = Some(error);
                previous = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::parse_counters;
    use std::future::{pending, ready};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use tokio::task::yield_now;

    fn counting_probe(
        calls: Arc<AtomicUsize>,
    ) -> impl Fn(String) -> std::future::Ready<Result<Counters, String>> {
        move |_| {
            let n = calls.fetch_add(1, SeqCst);
            ready(parse_counters(&format!(
                "cpu {n} 0 0 {n}\nboot_id a\nloadavg 0.25"
            )))
        }
    }

    async fn advance(seconds: u64) {
        time::advance(Duration::from_secs(seconds)).await;
        yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn cache_lifetime_is_shared_but_subscription_ids_are_independent() {
        let monitor = FleetMonitor::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let first = monitor.subscribe("a".into(), counting_probe(calls.clone()));
        let second = monitor.subscribe("a".into(), |_| ready(Err("duplicate".into())));
        assert_eq!(
            monitor.snapshot(first).unwrap().status,
            Availability::Pending
        );
        yield_now().await;
        assert_eq!(monitor.snapshot(second).unwrap().status, Availability::Ok);
        monitor.unsubscribe(first);
        advance(15).await;
        assert!(monitor.snapshot(first).is_none());
        assert_eq!(calls.load(SeqCst), 2);
        assert_eq!(
            monitor
                .snapshot(second)
                .unwrap()
                .resources
                .unwrap()
                .cpu_percent,
            Some(50.0)
        );

        monitor.clear();
        let replacement = monitor.subscribe("a".into(), |_| ready(Err("new probe".into())));
        monitor.unsubscribe(second);
        advance(30).await;
        assert_eq!(calls.load(SeqCst), 2);
        assert!(monitor.snapshot(second).is_none());
        assert_eq!(
            monitor.snapshot(replacement).unwrap().error.as_deref(),
            Some("new probe")
        );
        monitor.unsubscribe(replacement);
        assert!(monitor.snapshot(replacement).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn failures_retain_evidence_until_stale_and_recovery_resets_cpu() {
        let monitor = FleetMonitor::new();
        let calls = AtomicUsize::new(0);
        let id = monitor.subscribe("a".into(), move |_| {
            let n = calls.fetch_add(1, SeqCst);
            ready(match n {
                1..=3 => Err("unavailable".into()),
                _ => parse_counters(&format!("cpu {n} 0 0 {n}\nboot_id a\nloadavg 4")),
            })
        });
        yield_now().await;
        let stamp = monitor.snapshot(id).unwrap().last_success_ms.unwrap();
        for n in 1..=3 {
            advance(15).await;
            let state = monitor.snapshot(id).unwrap();
            assert_eq!(state.consecutive_failures, n);
            assert_eq!(
                state.status,
                if n < 3 {
                    Availability::Degraded
                } else {
                    Availability::Unreachable
                }
            );
            assert_eq!(state.resources.unwrap().load_one, Some(4.0));
            assert_eq!(state.last_success_ms, Some(stamp));
        }
        advance(1).await;
        assert!(monitor.snapshot(id).unwrap().stale);
        advance(14).await;
        let recovered = monitor.snapshot(id).unwrap();
        assert_eq!(recovered.status, Availability::Ok);
        assert_eq!(recovered.resources.unwrap().cpu_percent, None);
        assert!(!recovered.stale);
        assert!(recovered.error.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn long_pause_skips_missed_probes_and_refreshes_cpu_baseline() {
        let monitor = FleetMonitor::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let id = monitor.subscribe("a".into(), counting_probe(calls.clone()));
        yield_now().await;
        advance(15).await;
        assert_eq!(
            monitor.snapshot(id).unwrap().resources.unwrap().cpu_percent,
            Some(50.0)
        );
        advance(95).await;
        advance(1).await;
        assert_eq!(calls.load(SeqCst), 3);
        assert_eq!(
            monitor.snapshot(id).unwrap().resources.unwrap().cpu_percent,
            None
        );
    }

    #[tokio::test(start_paused = true)]
    async fn slow_host_times_out_without_delaying_healthy_host() {
        let monitor = FleetMonitor::new();
        let slow = monitor.subscribe("slow".into(), |_| pending());
        let fast = monitor.subscribe("fast".into(), |_| ready(parse_counters("loadavg 0")));
        yield_now().await;
        assert_eq!(monitor.snapshot(fast).unwrap().status, Availability::Ok);
        assert_eq!(
            monitor.snapshot(slow).unwrap().status,
            Availability::Pending
        );
        advance(5).await;
        assert_eq!(
            monitor.snapshot(slow).unwrap().error.as_deref(),
            Some("主机资源采样超时")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn probe_concurrency_is_bounded_and_cancel_releases_capacity() {
        let monitor = FleetMonitor::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ids = Vec::new();
        for i in 0..=PROBE_SLOTS {
            let calls = calls.clone();
            ids.push(monitor.subscribe(i.to_string(), move |_| {
                calls.fetch_add(1, SeqCst);
                pending()
            }));
            yield_now().await;
        }
        assert_eq!(calls.load(SeqCst), PROBE_SLOTS);
        monitor.unsubscribe(ids[0]);
        yield_now().await;
        yield_now().await;
        assert_eq!(calls.load(SeqCst), PROBE_SLOTS + 1);
    }
}
