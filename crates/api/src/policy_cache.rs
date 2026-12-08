//! Per-project ingest policy cache (redaction + kill switch) with a generation guard.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use lighttrack_core::Redaction;

use crate::error::ApiError;
use crate::state::{env_parsed, spawn_db, AppState};

/// Env: how long a cached redaction policy may be served before it is re-read from the store.
/// `0` disables caching entirely (every ingest re-reads the project). Default [`DEFAULT_POLICY_TTL`].
const ENV_POLICY_TTL: &str = "LIGHTTRACK_REDACTION_CACHE_TTL_SECS";
const DEFAULT_POLICY_TTL: Duration = Duration::from_secs(60);

/// The slice of a project row the ingest path enforces on every event: the payload-persistence
/// policy, and whether the project is accepting events at all. Cached together because they are
/// read together, on the same hot path, from the same row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectPolicy {
    pub(crate) redaction: Redaction,
    /// `Project.enabled`. A disabled project's keys still authenticate (its operators keep reading),
    /// but neither ingest door records an event for it — the switch the projects API accepts is a
    /// switch, not a label.
    pub(crate) enabled: bool,
}

impl Default for ProjectPolicy {
    /// What ingest assumes when there is no project row yet (keyless dev traffic before the default
    /// project is bootstrapped): store as sent, accept.
    fn default() -> Self {
        Self {
            redaction: Redaction::default(),
            enabled: true,
        }
    }
}

impl From<&lighttrack_core::Project> for ProjectPolicy {
    fn from(p: &lighttrack_core::Project) -> Self {
        Self {
            redaction: p.redaction,
            enabled: p.enabled,
        }
    }
}

/// Read-through cache of per-project ingest policies, with two independent freshness guarantees — a
/// redaction policy is a *compliance* control and `enabled` is a kill switch, so "eventually, after
/// a restart" is not an acceptable propagation story:
///
/// 1. **Explicit invalidation.** `PUT /v1/projects/:id` drops the entry, so a tightening made through
///    this instance takes effect on the very next event (see [`ProjectPolicyCache::invalidate`]).
/// 2. **A TTL bound.** Entries expire after [`ENV_POLICY_TTL`], which bounds staleness for changes
///    this instance did *not* make — another replica's write, or a direct DB edit. This is the slice:
///    a bounded window, not a cross-replica invalidation bus.
///
/// A third guard closes the race between them: a read-through that *began* before an invalidation
/// must not publish what it read, or the pre-update policy would be resurrected for a full TTL. A
/// generation counter, bumped by every `invalidate`/`put`, is captured before the store read and
/// checked under the write lock at publish time. It is cache-wide rather than per-project: a spurious
/// skip only costs one extra read, and avoids an unbounded per-key map.
pub(crate) struct ProjectPolicyCache {
    entries: RwLock<HashMap<String, (ProjectPolicy, Instant)>>,
    ttl: Duration,
    generation: AtomicU64,
}

impl ProjectPolicyCache {
    /// Build a cache pre-warmed with the policies read at startup, with the TTL resolved from env.
    pub(crate) fn new(warm: HashMap<String, ProjectPolicy>) -> Self {
        let ttl = Duration::from_secs(env_parsed(ENV_POLICY_TTL, DEFAULT_POLICY_TTL.as_secs()));
        Self::with_ttl(warm, ttl)
    }

    /// [`ProjectPolicyCache::new`] with the TTL given rather than read from env — the seam the
    /// freshness contract is tested through without mutating process-global state.
    pub(crate) fn with_ttl(warm: HashMap<String, ProjectPolicy>, ttl: Duration) -> Self {
        let now = Instant::now();
        let entries = warm.into_iter().map(|(k, v)| (k, (v, now))).collect();
        Self {
            entries: RwLock::new(entries),
            ttl,
            generation: AtomicU64::new(0),
        }
    }

    /// The cached policy for `pid`, or `None` when absent or expired.
    pub(crate) fn get_fresh(&self, pid: &str) -> Option<ProjectPolicy> {
        if self.ttl.is_zero() {
            return None;
        }
        let entries = self.entries.read().ok()?;
        let (policy, stamped) = entries.get(pid)?;
        (stamped.elapsed() < self.ttl).then_some(*policy)
    }

    /// Remember an authoritative `policy` for `pid` (the project was just written through this
    /// instance), restamping its clock and invalidating any read-through still in flight.
    pub(crate) fn put(&self, pid: &str, policy: ProjectPolicy) {
        if let Ok(mut e) = self.entries.write() {
            self.generation.fetch_add(1, Ordering::SeqCst);
            e.insert(pid.to_string(), (policy, Instant::now()));
        }
    }

    /// Forget `pid` so the next ingest re-reads it from the store. Called when a project is updated
    /// through this instance — the path that makes a tightening effective *immediately*.
    pub(crate) fn invalidate(&self, pid: &str) {
        if let Ok(mut e) = self.entries.write() {
            self.generation.fetch_add(1, Ordering::SeqCst);
            e.remove(pid);
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Publish a read-through result only if nothing was invalidated since `seen` was captured.
    fn put_if_current(&self, pid: &str, policy: ProjectPolicy, seen: u64) {
        if let Ok(mut e) = self.entries.write() {
            if self.generation.load(Ordering::SeqCst) == seen {
                e.insert(pid.to_string(), (policy, Instant::now()));
            }
        }
    }

    /// Cache hit, or `read` once and publish the result under the generation guard. The result is
    /// returned to this caller either way — it is only *remembering* it that the guard can refuse.
    pub(crate) async fn get_or_load<F, Fut>(
        &self,
        pid: &str,
        read: F,
    ) -> Result<ProjectPolicy, ApiError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ProjectPolicy, ApiError>>,
    {
        if let Some(p) = self.get_fresh(pid) {
            return Ok(p);
        }
        let seen = self.generation();
        let policy = read().await?;
        self.put_if_current(pid, policy, seen);
        Ok(policy)
    }
}

/// The ingest policy for `pid`, from the cache — falling back to one store read when the cache has
/// no fresh answer (then remembered, including the "no project row" default, so a hot project costs
/// at most one read per TTL). This is what makes the stored `Project.redaction` and `Project.enabled`
/// fields *enforced* on ingest instead of decorative columns.
pub(crate) async fn project_policy_for(
    st: &AppState,
    pid: &str,
) -> Result<ProjectPolicy, ApiError> {
    let store = st.store.clone();
    let id = pid.to_string();
    st.project_policies
        .get_or_load(pid, || async move {
            Ok(spawn_db(move || store.get_project(&id))
                .await?
                .as_ref()
                .map(ProjectPolicy::from)
                .unwrap_or_default())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(redaction: Redaction) -> ProjectPolicy {
        ProjectPolicy {
            redaction,
            enabled: true,
        }
    }

    /// The two freshness guarantees the doc comment promises, pinned: an explicit invalidation is
    /// immediate, and the TTL bounds how stale an entry this instance did not write can get. A
    /// redaction policy is a compliance control, so "until restart" is the failure this guards.
    #[test]
    fn an_entry_is_served_until_it_is_invalidated_or_its_ttl_runs_out() {
        let warm = HashMap::from([("p".to_string(), policy(Redaction::None))]);
        let cache = ProjectPolicyCache::with_ttl(warm, Duration::from_millis(40));
        assert_eq!(cache.get_fresh("p"), Some(policy(Redaction::None)));
        assert_eq!(cache.get_fresh("absent"), None);

        cache.invalidate("p");
        assert_eq!(
            cache.get_fresh("p"),
            None,
            "a tightening takes effect on the next event"
        );

        cache.put("p", policy(Redaction::Drop));
        assert_eq!(cache.get_fresh("p"), Some(policy(Redaction::Drop)));
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            cache.get_fresh("p"),
            None,
            "past the TTL the entry is re-read, bounding staleness for another replica's write"
        );
    }

    /// `0` means "never cache": every read misses, even one written a moment ago.
    #[test]
    fn a_zero_ttl_disables_the_cache_entirely() {
        let cache = ProjectPolicyCache::with_ttl(HashMap::new(), Duration::ZERO);
        cache.put("p", policy(Redaction::Hash));
        assert_eq!(cache.get_fresh("p"), None);
    }

    /// The race itself, interleaved deterministically: the read has captured the OLD policy, the
    /// update then invalidates, and only then does the read finish. It must not republish the old
    /// policy — the next ingest has to miss and re-read.
    #[tokio::test]
    async fn a_read_that_began_before_an_invalidation_cannot_republish() {
        let cache = ProjectPolicyCache::with_ttl(HashMap::new(), Duration::from_secs(60));
        let got = cache
            .get_or_load("p", || async {
                // The store answered with the pre-update row; the update lands before we publish.
                let old = policy(Redaction::None);
                cache.invalidate("p");
                Ok(old)
            })
            .await
            .ok()
            .unwrap();
        assert_eq!(
            got,
            policy(Redaction::None),
            "this caller still gets its read"
        );
        assert_eq!(
            cache.get_fresh("p"),
            None,
            "but the stale answer is not remembered"
        );

        // With no interleaved invalidation the same path does populate the cache.
        cache
            .get_or_load("p", || async { Ok(policy(Redaction::Drop)) })
            .await
            .ok();
        assert_eq!(cache.get_fresh("p"), Some(policy(Redaction::Drop)));
    }
}
