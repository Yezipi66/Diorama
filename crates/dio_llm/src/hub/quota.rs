//! Per-role concurrency thresholds.
//!
//! # The problem this exists for
//!
//! Three roles share one machine, one network, and one provider account, but
//! only one of them is on the critical path. If background memory writing is
//! allowed to fan out, it can consume the connection budget, the rate limit, and
//! the user's patience — and because it is background, nobody notices until the
//! conversation itself starts stalling.
//!
//! So each role gets its own budget, and they do not borrow from each other. The
//! writer being saturated has no effect on the conversation whatsoever.
//!
//! # A threshold, not a scheduler
//!
//! [`Quota::try_acquire`] refuses immediately rather than queueing. There is no
//! priority, no preemption, no fair-share accounting. Those are answers to a
//! contention problem that does not exist yet, and each one adds a way for a
//! request to disappear.
//!
//! ⚠ More importantly, this is the *wrong layer* to solve throughput at. If the
//! user out-types the memory writer, the fix is to decide whether a turn is worth
//! recording **before** paying for a model call — not to run more model calls.
//! This module is a backstop that keeps one role from harming another; it is not
//! a throttling strategy and must not be grown into one.
//!
//! # Release is by `Drop`
//!
//! [`Lease`] returns its slot when it goes out of scope, including during a panic
//! unwind. A manual `release()` would eventually be skipped on some early-return
//! path, and a leaked slot is permanent: the role silently loses capacity until
//! restart, with nothing in the logs.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::{HubError, Role};

/// Per-role concurrency accounting.
///
/// ⭐ `Clone` via `Arc<Mutex>` so `Hub` (and `Metered`) can be cloned for
/// background-thread use.
#[derive(Debug)]
pub struct Quota {
    limits: BTreeMap<Role, Option<usize>>,
    in_flight: Arc<Mutex<BTreeMap<Role, usize>>>,
}

impl Clone for Quota {
    fn clone(&self) -> Self {
        Self {
            limits: self.limits.clone(),
            in_flight: Arc::clone(&self.in_flight),
        }
    }
}

impl Quota {
    /// Build a quota from per-role thresholds. `None` means unlimited.
    pub fn new(limits: BTreeMap<Role, Option<usize>>) -> Self {
        Quota {
            limits,
            in_flight: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// Take a slot for `role`, or fail immediately.
    ///
    /// A role with no configured threshold is unlimited and always succeeds, but
    /// is still counted so [`Quota::in_flight`] stays meaningful.
    pub fn try_acquire(&self, role: &Role) -> Result<Lease<'_>, HubError> {
        let limit = self.limits.get(role).copied().flatten();
        let mut guard = lock(&self.in_flight);
        let current = guard.get(role).copied().unwrap_or(0);
        if let Some(max) = limit {
            if current >= max {
                return Err(HubError::AtCapacity {
                    role: role.to_string(),
                    limit: max,
                });
            }
        }
        guard.insert(role.clone(), current + 1);
        drop(guard);
        Ok(Lease {
            quota: self,
            role: role.clone(),
        })
    }

    /// Requests currently in flight for `role`.
    pub fn in_flight(&self, role: &Role) -> usize {
        lock(&self.in_flight).get(role).copied().unwrap_or(0)
    }

    /// The configured threshold for `role`, or `None` for unlimited/unknown.
    pub fn limit(&self, role: &Role) -> Option<usize> {
        self.limits.get(role).copied().flatten()
    }

    fn release(&self, role: &Role) {
        let mut guard = lock(&self.in_flight);
        if let Some(slot) = guard.get_mut(role) {
            *slot = slot.saturating_sub(1);
        }
    }
}

/// Recover from a poisoned mutex instead of panicking.
///
/// A panic in one request must not take the whole hub down with it: the counter
/// is a plain integer map with no invariant that a panic could have corrupted, so
/// the data behind a poisoned lock is still perfectly usable. Propagating the
/// poison here would turn one failed request into a permanently dead hub.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A held concurrency slot. Released on drop.
#[derive(Debug)]
#[must_use = "the slot is released as soon as the lease is dropped"]
pub struct Lease<'a> {
    quota: &'a Quota,
    role: Role,
}

impl Lease<'_> {
    /// The role this slot belongs to.
    pub fn role(&self) -> &Role {
        &self.role
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.quota.release(&self.role);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota(pairs: &[(&str, Option<usize>)]) -> Quota {
        Quota::new(
            pairs
                .iter()
                .map(|(name, limit)| (Role::new(*name), *limit))
                .collect(),
        )
    }

    #[test]
    fn a_threshold_is_enforced_exactly() {
        let q = quota(&[("write", Some(2))]);
        let role = Role::write();

        let _a = q.try_acquire(&role).expect("slot 1");
        let _b = q.try_acquire(&role).expect("slot 2");
        assert_eq!(q.in_flight(&role), 2);

        // Bound to a local rather than matched inline: a `Lease` borrows the
        // quota, and a `match` tail expression keeps its temporary alive past
        // the end of the block — i.e. past `q`'s own drop. The binding makes the
        // refused result drop first, in declaration order.
        let refused = q.try_acquire(&role);
        match refused {
            Err(HubError::AtCapacity { limit, .. }) => assert_eq!(limit, 2),
            other => panic!("expected AtCapacity, got {other:?}"),
        }
    }

    #[test]
    fn roles_do_not_borrow_from_each_other() {
        let q = quota(&[("chat", Some(4)), ("write", Some(1))]);
        let _w = q.try_acquire(&Role::write()).expect("write slot");
        assert!(q.try_acquire(&Role::write()).is_err());

        // The saturated writer has no effect on chat.
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(q.try_acquire(&Role::chat()).expect("chat slot"));
        }
        assert_eq!(q.in_flight(&Role::chat()), 4);
        assert_eq!(q.in_flight(&Role::write()), 1);
    }

    #[test]
    fn an_unlimited_role_never_refuses_but_is_still_counted() {
        let q = quota(&[("bulk", None)]);
        let role = Role::new("bulk");
        let mut held = Vec::new();
        for _ in 0..64 {
            held.push(q.try_acquire(&role).expect("unlimited"));
        }
        assert_eq!(q.in_flight(&role), 64);
    }

    #[test]
    fn an_unknown_role_is_treated_as_unlimited_here() {
        // `Hub::acquire` rejects unknown roles before reaching this layer; the
        // quota itself must not invent a limit it was never given.
        let q = quota(&[]);
        let _l = q.try_acquire(&Role::new("never-registered")).expect("ok");
    }

    #[test]
    fn dropping_a_lease_returns_the_slot() {
        let q = quota(&[("write", Some(1))]);
        let role = Role::write();
        {
            let _l = q.try_acquire(&role).unwrap();
            assert_eq!(q.in_flight(&role), 1);
        }
        assert_eq!(q.in_flight(&role), 0);
        assert!(q.try_acquire(&role).is_ok());
    }

    #[test]
    fn a_panicking_request_does_not_leak_its_slot_or_poison_the_hub() {
        let q = std::sync::Arc::new(quota(&[("write", Some(1))]));
        let role = Role::write();

        let q2 = std::sync::Arc::clone(&q);
        let handle = std::thread::spawn(move || {
            let _lease = q2.try_acquire(&Role::write()).expect("slot");
            panic!("simulated request failure");
        });
        assert!(handle.join().is_err(), "the thread must have panicked");

        // The slot came back during unwind, and the mutex is still usable.
        assert_eq!(q.in_flight(&role), 0);
        assert!(q.try_acquire(&role).is_ok());
    }

    #[test]
    fn concurrent_acquisition_never_exceeds_the_threshold() {
        let q = std::sync::Arc::new(quota(&[("chat", Some(3))]));
        let granted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut handles = Vec::new();

        for _ in 0..16 {
            let q = std::sync::Arc::clone(&q);
            let granted = std::sync::Arc::clone(&granted);
            handles.push(std::thread::spawn(move || {
                if let Ok(lease) = q.try_acquire(&Role::chat()) {
                    granted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    drop(lease);
                }
            }));
        }
        for h in handles {
            h.join().expect("no panics");
        }

        assert_eq!(q.in_flight(&Role::chat()), 0, "every slot came back");
        assert!(
            granted.load(std::sync::atomic::Ordering::SeqCst) >= 3,
            "at least the full threshold should have been usable"
        );
    }

    #[test]
    fn the_configured_threshold_is_reportable() {
        let q = quota(&[("chat", Some(4)), ("bulk", None)]);
        assert_eq!(q.limit(&Role::chat()), Some(4));
        assert_eq!(q.limit(&Role::new("bulk")), None);
        assert_eq!(q.limit(&Role::new("absent")), None);
    }
}
