//! In-process cache for agent-option probes.
//!
//! A probe starts a real agent process (seconds, sometimes tens of them), so
//! answering every `get_agent_options` — or resolving an unknown agent's
//! option ids on each delegation — with a fresh one would cost a launch per
//! call. This keeps the last answer per `(agent, working dir, requested
//! selection, settings revision)` for a short while, and collapses concurrent
//! identical requests into ONE probe.
//!
//! What it deliberately does NOT do: cache a failure (the next call retries),
//! or serve an answer across a settings change (the revision in the key moves
//! with the agent's settings row). Nothing here holds a credential — only the
//! probe's own snapshot.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::acp::types::AgentOptionsSnapshot;
use crate::models::AgentType;

/// How long an answer stays usable. Long enough that a delegating agent
/// asking twice in a row pays for one launch, short enough that a model added
/// to a provider's catalog shows up without restarting codeg.
pub const DEFAULT_TTL: Duration = Duration::from_secs(5 * 60);

/// How many distinct answers are kept. Each is a small option list; the bound
/// is there so a caller sweeping many directories / models cannot grow the
/// map without limit.
pub const DEFAULT_CAPACITY: usize = 128;

/// What one cached answer is about. Two calls that differ in ANY of these get
/// their own answer — a model list from another directory or another model
/// selection would be a wrong answer, not a stale one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentOptionsCacheKey {
    pub agent_type: AgentType,
    pub working_dir: Option<String>,
    /// The selection the probe applies before reading the snapshot.
    pub preferred_config_values: BTreeMap<String, String>,
    /// A fingerprint of the agent's settings (see the spawner's revision).
    /// Moves when the user edits them, which retires the old answer without
    /// anyone having to remember to invalidate it.
    pub revision: String,
}

struct Entry {
    snapshot: AgentOptionsSnapshot,
    stored_at: Instant,
    /// Monotonic tick of the last read — the LRU order.
    last_used: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<AgentOptionsCacheKey, Entry>,
    /// One lock per key whose holder is probing (or about to). Weak, so a
    /// finished probe's lock disappears with its last holder and the map
    /// cannot grow with dead entries.
    inflight: HashMap<AgentOptionsCacheKey, Weak<Mutex<()>>>,
    tick: u64,
}

/// A bounded, expiring cache with single-flight probing.
pub struct AgentOptionsCache {
    inner: Mutex<Inner>,
    ttl: Duration,
    capacity: usize,
}

impl Default for AgentOptionsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentOptionsCache {
    pub fn new() -> Self {
        Self::with_ttl_and_capacity(DEFAULT_TTL, DEFAULT_CAPACITY)
    }

    pub fn with_ttl_and_capacity(ttl: Duration, capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ttl,
            capacity: capacity.max(1),
        }
    }

    /// The answer for `key`: a live cached one when there is one, otherwise
    /// the result of `probe` — which is then cached. The bool says whether the
    /// answer was already there when the call arrived (`false` = it comes
    /// from a probe that started at or after this call, this call's own or a
    /// concurrent one it joined).
    ///
    /// `refresh` skips a cached answer — and still joins a probe already in
    /// flight for the same key, so ten concurrent refreshes start one agent.
    ///
    /// A probe that fails is not cached: the next call tries again.
    pub async fn get_or_probe<F, Fut, E>(
        &self,
        key: AgentOptionsCacheKey,
        refresh: bool,
        probe: F,
    ) -> Result<(AgentOptionsSnapshot, bool), E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<AgentOptionsSnapshot, E>>,
    {
        let started = Instant::now();
        // Join whoever is already probing this key, or become the one who
        // does. The lock is taken before the cache is read, so the second of
        // two concurrent callers waits for the first and then finds its
        // answer instead of launching a second agent.
        let flight = {
            let mut inner = self.inner.lock().await;
            match inner.inflight.get(&key).and_then(Weak::upgrade) {
                Some(flight) => flight,
                None => {
                    let flight = Arc::new(Mutex::new(()));
                    inner.inflight.insert(key.clone(), Arc::downgrade(&flight));
                    flight
                }
            }
        };
        let _guard = flight.lock().await;
        {
            let mut guard = self.inner.lock().await;
            // Split the borrow through the guard so the entry and the tick
            // counter can be touched together.
            let inner = &mut *guard;
            if let Some(entry) = inner.entries.get_mut(&key) {
                // An answer stored after this call arrived was produced by a
                // probe that started later than this call did — fresher than
                // anything a refresh of our own could be, and the reason a
                // caller that waited for an in-flight probe reports `cached:
                // false` below.
                let fresher_than_us = entry.stored_at > started;
                let unexpired = Instant::now()
                    .checked_duration_since(entry.stored_at)
                    .is_some_and(|age| age < self.ttl);
                if fresher_than_us || (!refresh && unexpired) {
                    inner.tick += 1;
                    entry.last_used = inner.tick;
                    return Ok((entry.snapshot.clone(), !fresher_than_us));
                }
            }
        }
        let snapshot = probe().await?;
        let mut inner = self.inner.lock().await;
        inner.tick += 1;
        let tick = inner.tick;
        inner.entries.insert(
            key,
            Entry {
                snapshot: snapshot.clone(),
                stored_at: Instant::now(),
                last_used: tick,
            },
        );
        self.evict(&mut inner);
        Ok((snapshot, false))
    }

    /// Drop every answer for one agent — for a caller that knows the agent's
    /// options just changed and does not want to wait for the revision.
    pub async fn invalidate_agent(&self, agent_type: AgentType) {
        let mut inner = self.inner.lock().await;
        inner.entries.retain(|key, _| key.agent_type != agent_type);
    }

    pub async fn clear(&self) {
        self.inner.lock().await.entries.clear();
    }

    /// How many answers are currently held (expired ones included — they are
    /// dropped lazily).
    pub async fn len(&self) -> usize {
        self.inner.lock().await.entries.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }

    /// Keep the map inside its bound: expired answers first, then the least
    /// recently read. Also sweeps locks no probe is holding any more.
    fn evict(&self, inner: &mut Inner) {
        let now = Instant::now();
        inner.inflight.retain(|_, flight| flight.strong_count() > 0);
        if inner.entries.len() <= self.capacity {
            return;
        }
        inner.entries.retain(|_, e| {
            now.checked_duration_since(e.stored_at)
                .is_some_and(|age| age < self.ttl)
        });
        while inner.entries.len() > self.capacity {
            let oldest = inner
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    inner.entries.remove(&key);
                }
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn key(model: Option<&str>) -> AgentOptionsCacheKey {
        AgentOptionsCacheKey {
            agent_type: AgentType::Pi,
            working_dir: Some("/repo".into()),
            preferred_config_values: model
                .map(|m| BTreeMap::from([("model".to_string(), m.to_string())]))
                .unwrap_or_default(),
            revision: "r1".into(),
        }
    }

    fn snapshot(model: &str) -> AgentOptionsSnapshot {
        AgentOptionsSnapshot {
            unapplied_config_ids: vec![model.to_string()],
            ..Default::default()
        }
    }

    /// A probe that counts its calls and answers with `model`.
    fn counting(
        calls: Arc<AtomicUsize>,
        model: &'static str,
    ) -> impl FnOnce() -> std::future::Ready<Result<AgentOptionsSnapshot, String>> {
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(snapshot(model)))
        }
    }

    #[tokio::test]
    async fn a_second_call_is_served_from_the_cache() {
        let cache = AgentOptionsCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let (first, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        assert!(!cached);
        assert_eq!(first.unapplied_config_ids, vec!["one".to_string()]);
        let (second, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "two"))
            .await
            .unwrap();
        assert!(cached);
        assert_eq!(second.unapplied_config_ids, vec!["one".to_string()]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn refresh_probes_again_and_the_answer_is_kept() {
        let cache = AgentOptionsCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        let (refreshed, cached) = cache
            .get_or_probe(key(None), true, counting(calls.clone(), "two"))
            .await
            .unwrap();
        assert!(!cached);
        assert_eq!(refreshed.unapplied_config_ids, vec!["two".to_string()]);
        // …and the refreshed answer is what a later plain call reads.
        let (again, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "three"))
            .await
            .unwrap();
        assert!(cached);
        assert_eq!(again.unapplied_config_ids, vec!["two".to_string()]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_expired_answer_is_replaced() {
        let cache = AgentOptionsCache::with_ttl_and_capacity(Duration::from_millis(20), 8);
        let calls = Arc::new(AtomicUsize::new(0));
        cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        let (after, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "two"))
            .await
            .unwrap();
        assert!(!cached);
        assert_eq!(after.unapplied_config_ids, vec!["two".to_string()]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_failed_probe_is_not_cached() {
        let cache = AgentOptionsCache::new();
        let err: Result<(AgentOptionsSnapshot, bool), String> = cache
            .get_or_probe(key(None), false, || async { Err("boom".to_string()) })
            .await;
        assert_eq!(err.unwrap_err(), "boom");
        assert!(cache.is_empty().await);
        let calls = Arc::new(AtomicUsize::new(0));
        let (_, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        assert!(!cached, "the next call must try again");
    }

    #[tokio::test]
    async fn a_different_model_directory_or_revision_is_a_different_answer() {
        let cache = AgentOptionsCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        cache
            .get_or_probe(key(Some("b/two")), false, counting(calls.clone(), "two"))
            .await
            .unwrap();
        let mut elsewhere = key(None);
        elsewhere.working_dir = Some("/other".into());
        cache
            .get_or_probe(elsewhere, false, counting(calls.clone(), "three"))
            .await
            .unwrap();
        let mut edited = key(None);
        edited.revision = "r2".into();
        let (after_edit, cached) = cache
            .get_or_probe(edited, false, counting(calls.clone(), "four"))
            .await
            .unwrap();
        assert!(!cached, "a settings change must not read the old answer");
        assert_eq!(after_edit.unapplied_config_ids, vec!["four".to_string()]);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn invalidating_an_agent_drops_only_its_answers() {
        let cache = AgentOptionsCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        let mut codex = key(None);
        codex.agent_type = AgentType::Codex;
        cache
            .get_or_probe(codex.clone(), false, counting(calls.clone(), "two"))
            .await
            .unwrap();
        cache.invalidate_agent(AgentType::Pi).await;
        let (_, cached) = cache
            .get_or_probe(key(None), false, counting(calls.clone(), "three"))
            .await
            .unwrap();
        assert!(!cached);
        let (_, cached) = cache
            .get_or_probe(codex, false, counting(calls.clone(), "four"))
            .await
            .unwrap();
        assert!(cached);
    }

    #[tokio::test]
    async fn concurrent_identical_calls_start_one_probe() {
        let cache = Arc::new(AgentOptionsCache::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let cache = cache.clone();
            let calls = calls.clone();
            let gate = gate.clone();
            handles.push(tokio::spawn(async move {
                cache
                    .get_or_probe(key(None), false, move || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let gate = gate.clone();
                        async move {
                            // Hold the probe open until every caller has
                            // arrived, so they really do overlap.
                            tokio::time::timeout(Duration::from_secs(5), gate.notified())
                                .await
                                .ok();
                            Ok::<_, String>(snapshot("one"))
                        }
                    })
                    .await
                    .unwrap()
            }));
        }
        // Let the waiters pile up behind the first probe, then release it.
        tokio::time::sleep(Duration::from_millis(50)).await;
        gate.notify_waiters();
        let mut cached_flags = Vec::new();
        for handle in handles {
            let (_, cached) = handle.await.unwrap();
            cached_flags.push(cached);
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "one agent for eight callers"
        );
        // Nobody was served an answer that predates their call: every one of
        // them got the probe that ran for the batch.
        assert!(cached_flags.iter().all(|c| !c));
    }

    #[tokio::test]
    async fn concurrent_refreshes_also_collapse_into_one_probe() {
        let cache = Arc::new(AgentOptionsCache::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let cache = cache.clone();
            let calls = calls.clone();
            let gate = gate.clone();
            handles.push(tokio::spawn(async move {
                cache
                    .get_or_probe(key(None), true, move || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        let gate = gate.clone();
                        async move {
                            tokio::time::timeout(Duration::from_secs(5), gate.notified())
                                .await
                                .ok();
                            Ok::<_, String>(snapshot("one"))
                        }
                    })
                    .await
                    .unwrap()
            }));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        gate.notify_waiters();
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn the_cache_stays_inside_its_capacity() {
        let cache = AgentOptionsCache::with_ttl_and_capacity(Duration::from_secs(60), 3);
        let calls = Arc::new(AtomicUsize::new(0));
        for i in 0..6 {
            let mut k = key(None);
            k.revision = format!("r{i}");
            cache
                .get_or_probe(k, false, counting(calls.clone(), "one"))
                .await
                .unwrap();
        }
        assert_eq!(cache.len().await, 3);
        // The oldest went: a call for it probes again.
        let mut oldest = key(None);
        oldest.revision = "r0".into();
        let (_, cached) = cache
            .get_or_probe(oldest, false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        assert!(!cached);
        assert_eq!(calls.load(Ordering::SeqCst), 7);
    }

    #[tokio::test]
    async fn clearing_empties_the_cache() {
        let cache = AgentOptionsCache::new();
        let calls = Arc::new(AtomicUsize::new(0));
        cache
            .get_or_probe(key(None), false, counting(calls.clone(), "one"))
            .await
            .unwrap();
        cache.clear().await;
        assert!(cache.is_empty().await);
    }
}
