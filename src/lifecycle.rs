//! Generation-safe Keep/Revert lifecycle shared by native and fake backends.
//!
//! Timers must retain the `OperationId` returned by `begin` and pass that exact
//! ID to `timeout`. A timer from an earlier operation can never resolve a later
//! operation, even if the earlier timer runs after Keep or Revert.

use crate::{DisplayBackend, DisplayState, OperationOutcome, OperationStatus, Snapshot};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use thiserror::Error;

// Process-wide allocation also prevents an old queued UI command from
// matching a new controller created after a backend/session reconnect.
static LAST_OPERATION_ID: AtomicU64 = AtomicU64::new(0);

/// An opaque operation identifier, also used as the confirmation timer generation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OperationId(u64);

impl OperationId {
    pub fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for OperationId {
    type Err = std::num::ParseIntError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self)
    }
}

/// The single operation that is currently awaiting the user's decision.
#[derive(Clone, Debug)]
pub struct PendingOperation {
    pub id: OperationId,
    pub deadline: Instant,
    pub outcome: OperationOutcome,
    snapshot: Snapshot,
}

impl PendingOperation {
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now)
    }
}

#[derive(Clone, Debug)]
pub struct OperationStarted {
    pub id: OperationId,
    /// `Some` for an operation awaiting confirmation; `None` for an operation
    /// whose failure/rollback result completed synchronously.
    pub deadline: Option<Instant>,
    pub outcome: OperationOutcome,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum LifecycleError {
    #[error("operation {0:?} is still awaiting Keep or Revert")]
    AlreadyPending(OperationId),
    #[error("could not capture display state: {0}")]
    Capture(crate::BackendError),
    #[error("operation identifier space is exhausted")]
    IdentifierExhausted,
    #[error("confirmation deadline exceeds the monotonic clock range")]
    DeadlineOverflow,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LifecycleTransition {
    /// The ID is no longer current (or there is no pending operation).
    Ignored { id: OperationId },
    /// A current timer fired early; the operation remains pending.
    NotDue { id: OperationId, deadline: Instant },
    Kept {
        id: OperationId,
        outcome: OperationOutcome,
    },
    /// Restore succeeded and fresh enumeration matches the captured configuration.
    Restored {
        id: OperationId,
        outcome: OperationOutcome,
    },
    /// The restore call or its fresh verification failed. Never present this as
    /// a successful restoration to the user.
    RestoreFailed {
        id: OperationId,
        outcome: OperationOutcome,
    },
}

impl LifecycleTransition {
    pub fn operation_id(&self) -> OperationId {
        match self {
            Self::Ignored { id }
            | Self::NotDue { id, .. }
            | Self::Kept { id, .. }
            | Self::Restored { id, .. }
            | Self::RestoreFailed { id, .. } => *id,
        }
    }

    pub fn outcome(&self) -> Option<&OperationOutcome> {
        match self {
            Self::Kept { outcome, .. }
            | Self::Restored { outcome, .. }
            | Self::RestoreFailed { outcome, .. } => Some(outcome),
            Self::Ignored { .. } | Self::NotDue { .. } => None,
        }
    }
}

/// Owns confirmation state, without owning a backend or scheduling UI timers.
///
/// Call `begin` before scheduling a timer. Successful/partial operations await
/// confirmation. Failed operations complete immediately only when fresh state
/// proves the captured configuration is unchanged. Ambiguous or changed failure
/// results retain recovery state, so Revert/timeout can undo a native write that
/// reported failure after mutating the system.
#[derive(Debug)]
pub struct OperationController {
    confirmation_timeout: Duration,
    pending: Option<PendingOperation>,
}

impl Default for OperationController {
    fn default() -> Self {
        Self::new(Duration::from_secs(15))
    }
}

impl OperationController {
    pub fn new(confirmation_timeout: Duration) -> Self {
        Self {
            confirmation_timeout,
            pending: None,
        }
    }

    pub fn pending(&self) -> Option<&PendingOperation> {
        self.pending.as_ref()
    }

    /// Capture state before invoking `operation`. Overlapping calls are refused
    /// before the closure runs. `now` is supplied by the caller so tests and UI
    /// timers use the same monotonic deadline without sleeping.
    pub fn begin<B, F>(
        &mut self,
        backend: &mut B,
        now: Instant,
        operation: F,
    ) -> Result<OperationStarted, LifecycleError>
    where
        B: DisplayBackend + ?Sized,
        F: FnOnce(&mut B) -> OperationOutcome,
    {
        self.begin_with_completion_clock(backend, now, operation, Instant::now)
    }

    /// Deterministic-clock variant of `begin`. The clock is sampled only after
    /// the native mutation returns, so API/UAC latency never consumes the
    /// user's confirmation interval. `now` is the earliest completion instant.
    pub fn begin_with_completion_clock<B, F, C>(
        &mut self,
        backend: &mut B,
        now: Instant,
        operation: F,
        completion_clock: C,
    ) -> Result<OperationStarted, LifecycleError>
    where
        B: DisplayBackend + ?Sized,
        F: FnOnce(&mut B) -> OperationOutcome,
        C: FnOnce() -> Instant,
    {
        if let Some(pending) = &self.pending {
            return Err(LifecycleError::AlreadyPending(pending.id));
        }
        now.checked_add(self.confirmation_timeout)
            .ok_or(LifecycleError::DeadlineOverflow)?;
        let snapshot = backend.try_snapshot().map_err(LifecycleError::Capture)?;
        let id = allocate_operation_id()?;
        let mut outcome = operation(backend);
        let mut awaiting_confirmation = matches!(
            outcome.status,
            OperationStatus::Success | OperationStatus::PartialSuccess
        );
        if !awaiting_confirmation {
            if let Err(error) = backend.verify_snapshot(&snapshot) {
                outcome.errors.push(format!(
                    "post-apply verification unavailable or changed: {error}"
                ));
                outcome.errors.push(
                    "original snapshot retained for Revert or automatic timeout recovery".into(),
                );
                outcome.status = match outcome.status {
                    OperationStatus::Failure => OperationStatus::PartialSuccess,
                    OperationStatus::RolledBack => OperationStatus::RollbackFailure,
                    status => status,
                };
                awaiting_confirmation = true;
            }
        }
        let deadline = if awaiting_confirmation {
            let completed_at = completion_clock().max(now);
            let Some(deadline) = completed_at.checked_add(self.confirmation_timeout) else {
                // If the clock advanced out of its representable range while
                // applying, restore immediately rather than lose a changed
                // configuration without a valid confirmation deadline.
                let completion = Self::restore(
                    backend,
                    PendingOperation {
                        id,
                        deadline: completed_at,
                        snapshot,
                        outcome,
                    },
                );
                return Ok(OperationStarted {
                    id,
                    deadline: None,
                    outcome: completion
                        .outcome()
                        .expect("restore always has an outcome")
                        .clone(),
                });
            };
            self.pending = Some(PendingOperation {
                id,
                deadline,
                snapshot,
                outcome: outcome.clone(),
            });
            Some(deadline)
        } else {
            None
        };
        Ok(OperationStarted {
            id,
            deadline,
            outcome,
        })
    }

    /// Keep only the operation identified by this exact ID. Removing `pending`
    /// invalidates its timer generation before the caller can begin another one.
    pub fn confirm(&mut self, id: OperationId) -> LifecycleTransition {
        match self.take_current(id) {
            Some(pending) => LifecycleTransition::Kept {
                id,
                outcome: pending.outcome,
            },
            None => LifecycleTransition::Ignored { id },
        }
    }

    pub fn revert<B: DisplayBackend + ?Sized>(
        &mut self,
        backend: &mut B,
        id: OperationId,
    ) -> LifecycleTransition {
        match self.take_current(id) {
            Some(pending) => Self::restore(backend, pending),
            None => LifecycleTransition::Ignored { id },
        }
    }

    pub fn timeout<B: DisplayBackend + ?Sized>(
        &mut self,
        backend: &mut B,
        id: OperationId,
        now: Instant,
    ) -> LifecycleTransition {
        match self.pending.as_ref() {
            Some(pending) if pending.id == id && now < pending.deadline => {
                return LifecycleTransition::NotDue {
                    id,
                    deadline: pending.deadline,
                };
            }
            Some(pending) if pending.id == id => {}
            _ => return LifecycleTransition::Ignored { id },
        }
        self.revert(backend, id)
    }

    fn take_current(&mut self, id: OperationId) -> Option<PendingOperation> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            self.pending.take()
        } else {
            None
        }
    }

    fn restore<B: DisplayBackend + ?Sized>(
        backend: &mut B,
        pending: PendingOperation,
    ) -> LifecycleTransition {
        // `pending` was removed before native calls. Even failed restoration
        // consumes the operation, so a queued callback cannot repeat it.
        let mut outcome = pending.outcome;
        match restore_snapshot_verified(backend, &pending.snapshot) {
            Ok(()) => {
                outcome.status = OperationStatus::RolledBack;
                outcome.applied.push("rollback verified".into());
                LifecycleTransition::Restored {
                    id: pending.id,
                    outcome,
                }
            }
            Err(restore_errors) => {
                outcome.status = OperationStatus::RollbackFailure;
                outcome.rollback_errors.extend(restore_errors);
                LifecycleTransition::RestoreFailed {
                    id: pending.id,
                    outcome,
                }
            }
        }
    }
}

fn allocate_operation_id() -> Result<OperationId, LifecycleError> {
    let mut last = LAST_OPERATION_ID.load(Ordering::Relaxed);
    loop {
        let next = last
            .checked_add(1)
            .ok_or(LifecycleError::IdentifierExhausted)?;
        match LAST_OPERATION_ID.compare_exchange_weak(
            last,
            next,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return Ok(OperationId(next)),
            Err(current) => last = current,
        }
    }
}

/// Shared by the asynchronous controller and the synchronous compatibility
/// helpers so neither can claim success from the native return code alone.
pub(crate) fn restore_snapshot_verified<B: DisplayBackend + ?Sized>(
    backend: &mut B,
    snapshot: &Snapshot,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    if let Err(error) = backend.restore(snapshot) {
        errors.push(format!("restore: {error}"));
    }
    if let Err(error) = backend.verify_snapshot(snapshot) {
        errors.push(format!("restore verification: {error}"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub(crate) fn verification_errors(snapshot: &Snapshot, observed: &[DisplayState]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut actual = BTreeMap::new();
    for display in observed {
        if actual.insert(&display.id, display).is_some() {
            errors.push(format!("duplicate identity {}", display.id.key()));
        }
    }
    let mut expected = BTreeMap::new();
    for display in &snapshot.displays {
        if expected.insert(&display.id, display).is_some() {
            errors.push(format!("duplicate captured identity {}", display.id.key()));
        }
    }
    for (id, saved) in &expected {
        match actual.get(id) {
            None => errors.push(format!("display {} is missing", id.key())),
            Some(current) if !same_configuration(saved, current) => {
                errors.push(format!(
                    "display {} does not match the captured configuration",
                    id.key()
                ));
            }
            Some(_) => {}
        }
    }
    for id in actual.keys() {
        if !expected.contains_key(id) {
            errors.push(format!("unexpected display {}", id.key()));
        }
    }
    errors
}

fn same_configuration(expected: &DisplayState, actual: &DisplayState) -> bool {
    // Friendly names and advertised supported modes are discovery metadata,
    // not settings restored by this operation. Identity matching is separate.
    expected.connection == actual.connection
        && expected.enabled == actual.enabled
        && expected.primary == actual.primary
        && expected.current_mode == actual.current_mode
        && expected.position == actual.position
        && expected.clone_group == actual.clone_group
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackendError, ConnectionState, DisplayId, FakeBackend, Mode, MonitorAction};
    use std::cell::Cell;

    fn display(name: &str) -> DisplayState {
        DisplayState {
            id: DisplayId {
                adapter: "gpu".into(),
                path: name.into(),
                physical: name.into(),
                pnp: name.into(),
            },
            name: name.into(),
            primary: name == "a",
            connection: ConnectionState::Active,
            current_mode: Some(Mode::new(1920, 1080, 60, 32)),
            supported_modes: vec![Mode::new(1920, 1080, 60, 32), Mode::new(2560, 1440, 60, 32)],
            position: (0, 0),
            enabled: true,
            clone_group: None,
        }
    }

    fn successful_change<B: DisplayBackend + ?Sized>(
        backend: &mut B,
        mode: Mode,
    ) -> OperationOutcome {
        backend.set_mode(&display("a").id, &mode).unwrap();
        OperationOutcome {
            status: OperationStatus::Success,
            applied: vec!["mode".into()],
            errors: vec![],
            rollback_errors: vec![],
        }
    }

    #[test]
    fn kept_a_timer_cannot_revert_pending_b() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::new(Duration::from_secs(10));
        let start = Instant::now();
        let mode_a = Mode::new(2560, 1440, 60, 32);
        let a = controller
            .begin(&mut backend, start, |b| {
                successful_change(b, mode_a.clone())
            })
            .unwrap();
        assert!(matches!(
            controller.confirm(a.id),
            LifecycleTransition::Kept { .. }
        ));
        let b_started = start + Duration::from_secs(2);
        let b = controller
            .begin(&mut backend, b_started, |b| {
                successful_change(b, Mode::new(1920, 1080, 60, 32))
            })
            .unwrap();
        assert_ne!(a.id, b.id);
        assert!(matches!(
            controller.timeout(&mut backend, a.id, start + Duration::from_secs(10)),
            LifecycleTransition::Ignored { .. }
        ));
        assert_eq!(controller.pending().unwrap().id, b.id);
        assert_eq!(
            backend.state(&display("a").id).unwrap().current_mode,
            Some(Mode::new(1920, 1080, 60, 32))
        );
        assert!(matches!(
            controller.timeout(&mut backend, b.id, start + Duration::from_secs(11)),
            LifecycleTransition::NotDue { .. }
        ));
        assert!(matches!(
            controller.timeout(&mut backend, b.id, start + Duration::from_secs(12)),
            LifecycleTransition::Restored { .. }
        ));
        assert_eq!(
            backend.state(&display("a").id).unwrap().current_mode,
            Some(mode_a)
        );
        assert!(controller.pending().is_none());
    }

    #[test]
    fn overlapping_apply_is_refused_before_closure_runs() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let now = Instant::now();
        let first = controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        let ran = Cell::new(false);
        let result = controller.begin(&mut backend, now, |_| {
            ran.set(true);
            unreachable!()
        });
        assert_eq!(
            result.unwrap_err(),
            LifecycleError::AlreadyPending(first.id)
        );
        assert!(!ran.get());
        assert_eq!(controller.pending().unwrap().id, first.id);
    }

    #[test]
    fn stale_keep_and_revert_do_not_resolve_a_new_operation() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let now = Instant::now();
        let a = controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        assert!(matches!(
            controller.revert(&mut backend, a.id),
            LifecycleTransition::Restored { .. }
        ));
        let b = controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        assert!(matches!(
            controller.confirm(a.id),
            LifecycleTransition::Ignored { .. }
        ));
        assert!(matches!(
            controller.revert(&mut backend, a.id),
            LifecycleTransition::Ignored { .. }
        ));
        assert_eq!(controller.pending().unwrap().id, b.id);
    }

    #[test]
    fn restore_failure_is_visible_and_consumes_the_generation() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let now = Instant::now();
        let started = controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        backend.set_restore_failure(true);
        let result = controller.revert(&mut backend, started.id);
        let outcome = result.outcome().unwrap();
        assert!(matches!(result, LifecycleTransition::RestoreFailed { .. }));
        assert_eq!(outcome.status, OperationStatus::RollbackFailure);
        assert!(!outcome.rollback_errors.is_empty());
        assert!(controller.pending().is_none());
        assert!(matches!(
            controller.timeout(&mut backend, started.id, now + Duration::from_secs(30)),
            LifecycleTransition::Ignored { .. }
        ));
        backend.set_restore_failure(false);
        assert!(controller
            .begin(&mut backend, now, |b| successful_change(
                b,
                Mode::new(1920, 1080, 60, 32)
            ))
            .is_ok());
    }

    #[test]
    fn partial_apply_keeps_snapshot_and_errors_until_revert() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |b| {
                let mut outcome = successful_change(b, Mode::new(2560, 1440, 60, 32));
                outcome.status = OperationStatus::PartialSuccess;
                outcome.errors.push("another display failed".into());
                outcome
            })
            .unwrap();
        assert!(started.deadline.is_some());
        assert_eq!(
            controller.pending().unwrap().snapshot().displays[0].current_mode,
            Some(Mode::new(1920, 1080, 60, 32))
        );
        let result = controller.revert(&mut backend, started.id);
        assert_eq!(
            result.outcome().unwrap().errors,
            vec!["another display failed"]
        );
        assert_eq!(
            result.outcome().unwrap().status,
            OperationStatus::RolledBack
        );
    }

    struct UnreliableBackend {
        inner: FakeBackend,
        ignore_restore: bool,
        enumeration_fails: bool,
        hidden_setting_changed: bool,
    }

    impl DisplayBackend for UnreliableBackend {
        fn enumerate(&self) -> Vec<DisplayState> {
            self.inner.enumerate()
        }
        fn snapshot(&self) -> Snapshot {
            self.inner.snapshot()
        }
        fn try_enumerate(&self) -> Result<Vec<DisplayState>, BackendError> {
            if self.enumeration_fails {
                Err(BackendError::Native("enumeration failed".into()))
            } else {
                Ok(self.enumerate())
            }
        }
        fn verify_snapshot(&self, snapshot: &Snapshot) -> Result<(), BackendError> {
            let observed = self.try_enumerate()?;
            let mut errors = verification_errors(snapshot, &observed);
            if self.hidden_setting_changed {
                errors.push("hidden native setting changed".into());
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(BackendError::Verification(errors.join("; ")))
            }
        }
        fn set_mode(&mut self, id: &DisplayId, mode: &Mode) -> Result<(), BackendError> {
            self.inner.set_mode(id, mode)
        }
        fn set_monitor_action(
            &mut self,
            id: &DisplayId,
            action: MonitorAction,
        ) -> Result<(), BackendError> {
            self.inner.set_monitor_action(id, action)
        }
        fn set_primary(&mut self, id: &DisplayId) -> Result<(), BackendError> {
            self.inner.set_primary(id)
        }
        fn clone_pair(
            &mut self,
            source: &DisplayId,
            target: &DisplayId,
        ) -> Result<(), BackendError> {
            self.inner.clone_pair(source, target)
        }
        fn extend(&mut self, id: &DisplayId) -> Result<(), BackendError> {
            self.inner.extend(id)
        }
        fn restore(&mut self, snapshot: &Snapshot) -> Result<(), BackendError> {
            if self.ignore_restore {
                Ok(())
            } else {
                self.inner.restore(snapshot)?;
                self.hidden_setting_changed = false;
                Ok(())
            }
        }
    }

    fn unreliable() -> UnreliableBackend {
        UnreliableBackend {
            inner: FakeBackend::new(vec![display("a")]),
            ignore_restore: false,
            enumeration_fails: false,
            hidden_setting_changed: false,
        }
    }

    #[test]
    fn successful_native_return_without_restored_state_is_failure() {
        let mut backend = unreliable();
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        backend.ignore_restore = true;
        let result = controller.revert(&mut backend, started.id);
        assert!(matches!(result, LifecycleTransition::RestoreFailed { .. }));
        assert!(result
            .outcome()
            .unwrap()
            .rollback_errors
            .iter()
            .any(|error| error.contains("does not match")));
    }

    #[test]
    fn native_verification_hook_protects_state_not_visible_in_enumeration() {
        let mut backend = unreliable();
        let initial = backend.enumerate();
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |backend| {
                backend.hidden_setting_changed = true;
                OperationOutcome::failure(
                    OperationStatus::Failure,
                    vec![],
                    vec!["native write failed after changing hidden state".into()],
                    vec![],
                )
            })
            .unwrap();
        assert_eq!(backend.enumerate(), initial);
        assert_eq!(started.outcome.status, OperationStatus::PartialSuccess);
        assert!(controller.pending().is_some());
        backend.ignore_restore = true;
        let result = controller.revert(&mut backend, started.id);
        assert!(matches!(result, LifecycleTransition::RestoreFailed { .. }));
        assert!(result
            .outcome()
            .unwrap()
            .rollback_errors
            .iter()
            .any(|error| error.contains("hidden native setting changed")));
    }

    #[test]
    fn failed_verification_is_not_reported_as_restored() {
        let mut backend = unreliable();
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        backend.enumeration_fails = true;
        let result = controller.revert(&mut backend, started.id);
        assert!(matches!(result, LifecycleTransition::RestoreFailed { .. }));
        assert!(result
            .outcome()
            .unwrap()
            .rollback_errors
            .iter()
            .any(|error| error.contains("enumeration failed")));
    }

    #[test]
    fn failed_capture_does_not_apply_or_start_countdown() {
        let mut backend = unreliable();
        backend.enumeration_fails = true;
        let mut controller = OperationController::default();
        let ran = Cell::new(false);
        let result = controller.begin(&mut backend, Instant::now(), |_| {
            ran.set(true);
            unreachable!()
        });
        assert!(matches!(result, Err(LifecycleError::Capture(_))));
        assert!(!ran.get());
        assert!(controller.pending().is_none());
    }

    #[test]
    fn failed_apply_completes_without_pending_but_uses_a_fresh_id_next_time() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let now = Instant::now();
        let failed = controller
            .begin(&mut backend, now, |_| {
                OperationOutcome::failure(
                    OperationStatus::Failure,
                    vec![],
                    vec!["preflight refused the change".into()],
                    vec![],
                )
            })
            .unwrap();
        assert!(failed.deadline.is_none());
        assert!(controller.pending().is_none());
        let next = controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        assert_ne!(failed.id, next.id);
        assert_eq!(next.id.to_string().parse::<OperationId>().unwrap(), next.id);
    }

    #[test]
    fn controller_recreation_does_not_reuse_an_old_ui_token() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut first_controller = OperationController::default();
        let now = Instant::now();
        let old = first_controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(2560, 1440, 60, 32))
            })
            .unwrap();
        first_controller.confirm(old.id);
        let mut new_controller = OperationController::default();
        let current = new_controller
            .begin(&mut backend, now, |b| {
                successful_change(b, Mode::new(1920, 1080, 60, 32))
            })
            .unwrap();
        assert_ne!(old.id, current.id);
        assert!(matches!(
            new_controller.confirm(old.id),
            LifecycleTransition::Ignored { .. }
        ));
        assert_eq!(new_controller.pending().unwrap().id, current.id);
    }

    #[test]
    fn native_apply_duration_does_not_consume_confirmation_time() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::new(Duration::from_secs(10));
        let began_at = Instant::now();
        let completed_at = began_at + Duration::from_secs(25);
        let started = controller
            .begin_with_completion_clock(
                &mut backend,
                began_at,
                |b| successful_change(b, Mode::new(2560, 1440, 60, 32)),
                || completed_at,
            )
            .unwrap();
        assert_eq!(
            started.deadline,
            Some(completed_at + Duration::from_secs(10))
        );
        assert!(matches!(
            controller.timeout(
                &mut backend,
                started.id,
                completed_at + Duration::from_secs(9)
            ),
            LifecycleTransition::NotDue { .. }
        ));
        assert!(matches!(
            controller.timeout(
                &mut backend,
                started.id,
                completed_at + Duration::from_secs(10)
            ),
            LifecycleTransition::Restored { .. }
        ));
    }

    #[test]
    fn mutation_that_reports_failure_retains_the_original_recovery_snapshot() {
        let mut backend = FakeBackend::new(vec![display("a")]);
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |backend| {
                backend
                    .set_mode(&display("a").id, &Mode::new(2560, 1440, 60, 32))
                    .unwrap();
                OperationOutcome::failure(
                    OperationStatus::Failure,
                    vec![],
                    vec!["native apply returned failure after writing".into()],
                    vec![],
                )
            })
            .unwrap();
        assert_eq!(started.outcome.status, OperationStatus::PartialSuccess);
        assert!(started.deadline.is_some());
        assert!(controller.pending().is_some());
        let result = controller.revert(&mut backend, started.id);
        assert!(matches!(result, LifecycleTransition::Restored { .. }));
        assert_eq!(
            backend.state(&display("a").id).unwrap().current_mode,
            Some(Mode::new(1920, 1080, 60, 32))
        );
        assert!(result
            .outcome()
            .unwrap()
            .errors
            .iter()
            .any(|error| error.contains("native apply returned failure")));
    }

    #[test]
    fn failed_apply_with_unavailable_verification_retains_recovery() {
        let mut backend = unreliable();
        let mut controller = OperationController::default();
        let started = controller
            .begin(&mut backend, Instant::now(), |backend| {
                backend.enumeration_fails = true;
                OperationOutcome::failure(
                    OperationStatus::RollbackFailure,
                    vec![],
                    vec!["native state uncertain".into()],
                    vec![],
                )
            })
            .unwrap();
        assert_eq!(started.outcome.status, OperationStatus::RollbackFailure);
        assert!(started.deadline.is_some());
        assert!(controller.pending().is_some());
        backend.enumeration_fails = false;
        assert!(matches!(
            controller.revert(&mut backend, started.id),
            LifecycleTransition::Restored { .. }
        ));
    }

    #[test]
    fn synchronous_compatibility_helper_also_verifies_restore() {
        let mut backend = unreliable();
        backend.ignore_restore = true;
        let outcome = crate::apply_with_confirmation(&mut backend, false, |b| {
            successful_change(b, Mode::new(2560, 1440, 60, 32))
        });
        assert_eq!(outcome.status, OperationStatus::RollbackFailure);
        assert!(!outcome.rollback_errors.is_empty());
    }

    #[test]
    fn verification_matches_identity_not_enumeration_order_or_labels() {
        let before = Snapshot {
            displays: vec![display("a"), display("b")],
        };
        let mut after = before.displays.clone();
        after.reverse();
        after[0].name = "renamed monitor".into();
        after[0].supported_modes.clear();
        assert!(verification_errors(&before, &after).is_empty());
        after[0].id.pnp = "replacement physical target".into();
        assert_eq!(verification_errors(&before, &after).len(), 2);
    }
}
