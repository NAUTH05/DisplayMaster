use crate::{
    backend::{DisplayBackend, Snapshot},
    model::{DisplayId, Mode, MonitorAction},
    profiles::Profile,
};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OperationStatus {
    Success,
    PartialSuccess,
    Failure,
    RolledBack,
    RollbackFailure,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationOutcome {
    pub status: OperationStatus,
    pub applied: Vec<String>,
    pub errors: Vec<String>,
    pub rollback_errors: Vec<String>,
}
impl OperationOutcome {
    fn success(applied: Vec<String>) -> Self {
        Self {
            status: OperationStatus::Success,
            applied,
            errors: vec![],
            rollback_errors: vec![],
        }
    }
    fn failure(
        status: OperationStatus,
        applied: Vec<String>,
        errors: Vec<String>,
        rollback_errors: Vec<String>,
    ) -> Self {
        Self {
            status,
            applied,
            errors,
            rollback_errors,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProfilePlan {
    pub target: DisplayId,
    pub mode: Mode,
    pub monitor_actions: BTreeMap<DisplayId, MonitorAction>,
}
impl ProfilePlan {
    pub fn from_profile(
        profile: &Profile,
        target: DisplayId,
        actions: BTreeMap<DisplayId, MonitorAction>,
    ) -> Self {
        Self {
            target,
            mode: profile.mode.clone(),
            monitor_actions: actions,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TopologyAction {
    Clone {
        source: DisplayId,
        target: DisplayId,
    },
    Extend {
        target: DisplayId,
    },
}

#[derive(Debug, Error)]
pub enum ApplyError {
    #[error("target disappeared while applying")]
    TargetDisappeared,
    #[error("invalid operation: {0}")]
    Invalid(String),
}

/// Apply a profile using explicit IDs. Enable operations are staged before
/// disables, and the entire operation is preflighted against the current set
/// of usable displays. Per-device failures are reported instead of swallowed.
pub fn apply_profile<B: DisplayBackend>(backend: &mut B, plan: &ProfilePlan) -> OperationOutcome {
    let before = backend.enumerate();
    let target = match before.iter().find(|d| d.id == plan.target) {
        Some(d) if d.usable() && d.supports(&plan.mode) => d,
        Some(_) => {
            return OperationOutcome::failure(
                OperationStatus::Failure,
                vec![],
                vec!["target is inactive or mode is unsupported".into()],
                vec![],
            )
        }
        None => {
            return OperationOutcome::failure(
                OperationStatus::Failure,
                vec![],
                vec!["target disappeared before apply".into()],
                vec![],
            )
        }
    };
    let mut projected_usable = before
        .iter()
        .filter(|d| d.usable())
        .map(|d| d.id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    for (id, action) in &plan.monitor_actions {
        match action {
            MonitorAction::Enable => {
                projected_usable.insert(id.clone());
            }
            MonitorAction::Disable => {
                projected_usable.remove(id);
            }
            MonitorAction::None => {}
        }
    }
    if projected_usable.is_empty() {
        return OperationOutcome::failure(
            OperationStatus::Failure,
            vec![],
            vec!["operation would disable the last usable display".into()],
            vec![],
        );
    }
    let _ = target;
    let mut applied = Vec::new();
    let mut errors = Vec::new();
    if let Err(e) = backend.set_mode(&plan.target, &plan.mode) {
        errors.push(format!("mode: {e}"));
    } else {
        applied.push(format!("mode:{}", plan.target.key()));
    }
    // Explicitly stage enables first so a replacement becomes usable before
    // any old display is disconnected.
    let mut actions = plan.monitor_actions.iter().collect::<Vec<_>>();
    actions.sort_by_key(|(_, action)| {
        if **action == MonitorAction::Enable {
            0
        } else {
            1
        }
    });
    for (id, action) in actions {
        if *action == MonitorAction::None {
            continue;
        }
        match backend.set_monitor_action(id, *action) {
            Ok(()) => applied.push(format!("action:{id}:{action:?}")),
            Err(e) => errors.push(format!("action:{id}: {e}")),
        }
    }
    if errors.is_empty() {
        OperationOutcome::success(applied)
    } else if applied.is_empty() {
        OperationOutcome::failure(OperationStatus::Failure, applied, errors, vec![])
    } else {
        OperationOutcome::failure(OperationStatus::PartialSuccess, applied, errors, vec![])
    }
}

/// Apply a topology change transactionally. A hot-unplug or API failure rolls
/// back the captured state; callers can expose the rollback outcome to users.
pub fn apply_topology<B: DisplayBackend>(
    backend: &mut B,
    action: &TopologyAction,
) -> OperationOutcome {
    let snapshot = backend.snapshot();
    let result = match action {
        TopologyAction::Clone { source, target } => backend
            .clone_pair(source, target)
            .map(|_| format!("clone:{}->{}", source.key(), target.key())),
        TopologyAction::Extend { target } => backend
            .extend(target)
            .map(|_| format!("extend:{}", target.key())),
    };
    match result {
        Ok(applied) => OperationOutcome::success(vec![applied]),
        Err(error) => rollback(backend, snapshot, vec![error.to_string()]),
    }
}

/// Apply a disruptive operation temporarily. `keep_changes=false` is the
/// timeout/Revert path used by the confirmation countdown in the UI.
pub fn apply_with_confirmation<B, F>(
    backend: &mut B,
    keep_changes: bool,
    operation: F,
) -> OperationOutcome
where
    B: DisplayBackend,
    F: FnOnce(&mut B) -> OperationOutcome,
{
    let snapshot = backend.snapshot();
    let mut outcome = operation(backend);
    if !keep_changes
        && matches!(
            outcome.status,
            OperationStatus::Success | OperationStatus::PartialSuccess
        )
    {
        let rollback_result = backend.restore(&snapshot);
        match rollback_result {
            Ok(()) => {
                outcome.status = OperationStatus::RolledBack;
                outcome.applied.push("rollback".into());
            }
            Err(e) => {
                outcome.status = OperationStatus::RollbackFailure;
                outcome.rollback_errors.push(e.to_string());
            }
        }
    }
    outcome
}

fn rollback<B: DisplayBackend>(
    backend: &mut B,
    snapshot: Snapshot,
    errors: Vec<String>,
) -> OperationOutcome {
    match backend.restore(&snapshot) {
        Ok(()) => OperationOutcome::failure(OperationStatus::RolledBack, vec![], errors, vec![]),
        Err(e) => OperationOutcome::failure(
            OperationStatus::RollbackFailure,
            vec![],
            errors,
            vec![e.to_string()],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::FakeBackend,
        model::{
            AdapterId, ConnectionState, DisplayPathId, DisplayState, PhysicalTargetId,
            PnpInstanceId,
        },
    };
    fn id(n: &str) -> DisplayId {
        DisplayId {
            adapter: AdapterId::from("gpu"),
            path: DisplayPathId::from(n),
            physical: PhysicalTargetId::from(n),
            pnp: PnpInstanceId::from(n),
        }
    }
    fn d(n: &str) -> DisplayState {
        DisplayState {
            id: id(n),
            name: n.into(),
            primary: n == "a",
            connection: ConnectionState::Active,
            current_mode: Some(Mode::new(1920, 1080, 60, 32)),
            supported_modes: vec![
                Mode::new(1920, 1080, 60, 32),
                Mode::new(2560, 1440, 144, 32),
            ],
            position: (0, 0),
            enabled: true,
            clone_group: None,
        }
    }
    #[test]
    fn partial_profile_failure_is_reported() {
        let b = id("b");
        let mut be = FakeBackend::new(vec![d("a"), d("b")]);
        be.fail_action_for(b.clone());
        let mut actions = BTreeMap::new();
        actions.insert(b, MonitorAction::Disable);
        let plan = ProfilePlan {
            target: id("a"),
            mode: Mode::new(1920, 1080, 60, 32),
            monitor_actions: actions,
        };
        let out = apply_profile(&mut be, &plan);
        assert_eq!(out.status, OperationStatus::PartialSuccess);
        assert!(!out.errors.is_empty());
    }
    #[test]
    fn stale_mode_is_rejected() {
        let a = id("a");
        let mut be = FakeBackend::new(vec![d("a")]);
        let plan = ProfilePlan {
            target: a,
            mode: Mode::new(3840, 2160, 60, 32),
            monitor_actions: BTreeMap::new(),
        };
        assert_eq!(
            apply_profile(&mut be, &plan).status,
            OperationStatus::Failure
        );
    }
    #[test]
    fn timeout_rolls_back() {
        let a = id("a");
        let mut be = FakeBackend::new(vec![d("a")]);
        let out = apply_with_confirmation(&mut be, false, |b| {
            b.set_mode(&a, &Mode::new(2560, 1440, 144, 32)).unwrap();
            OperationOutcome::success(vec!["mode".into()])
        });
        assert_eq!(out.status, OperationStatus::RolledBack);
        assert_eq!(
            be.state(&a).unwrap().current_mode,
            Some(Mode::new(1920, 1080, 60, 32))
        );
    }
    #[test]
    fn rollback_failure_is_reported() {
        let a = id("a");
        let mut be = FakeBackend::new(vec![d("a")]);
        be.set_restore_failure(true);
        let out = apply_with_confirmation(&mut be, false, |_| {
            OperationOutcome::success(vec!["mode".into()])
        });
        assert_eq!(out.status, OperationStatus::RollbackFailure);
    }
    #[test]
    fn hot_unplug_during_confirmation_is_not_resurrected() {
        let a = id("a");
        let mut be = FakeBackend::new(vec![d("a")]);
        let out = apply_with_confirmation(&mut be, false, |b| {
            b.unplug(&a);
            OperationOutcome::success(vec!["mode".into()])
        });
        assert_eq!(out.status, OperationStatus::RollbackFailure);
        assert_eq!(
            be.state(&a).unwrap().connection,
            ConnectionState::PhysicallyAbsent
        );
    }
}
