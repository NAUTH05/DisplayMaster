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
    pub fn success(applied: Vec<String>) -> Self {
        Self {
            status: OperationStatus::Success,
            applied,
            errors: vec![],
            rollback_errors: vec![],
        }
    }
    pub fn failure(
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
    let before = match backend.try_enumerate() {
        Ok(displays) => displays,
        Err(error) => {
            return OperationOutcome::failure(
                OperationStatus::Failure,
                vec![],
                vec![format!("preflight enumeration: {error}")],
                vec![],
            )
        }
    };
    let target = match before.iter().find(|d| d.id == plan.target) {
        Some(d)
            if d.supports(&plan.mode)
                && (d.usable()
                    || plan.monitor_actions.get(&d.id) == Some(&MonitorAction::Enable)) =>
        {
            d
        }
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
                if !before.iter().any(|display| {
                    display.id == *id
                        && matches!(
                            display.connection,
                            crate::ConnectionState::Active
                                | crate::ConnectionState::SoftwareDisconnected
                                | crate::ConnectionState::Disabled
                        )
                        && (display.current_mode.is_some() || !display.supported_modes.is_empty())
                }) {
                    return OperationOutcome::failure(
                        OperationStatus::Failure,
                        vec![],
                        vec![format!(
                            "enable target {id} is absent or has no usable mode"
                        )],
                        vec![],
                    );
                }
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
    // Explicitly stage enables first so a replacement becomes usable before
    // the mode is applied or any old display is disconnected.
    let mut enable_failed = false;
    for (id, action) in &plan.monitor_actions {
        if *action != MonitorAction::Enable {
            continue;
        }
        match backend.set_monitor_action(id, *action) {
            Ok(()) => applied.push(format!("action:{id}:{action:?}")),
            Err(error) => {
                enable_failed = true;
                errors.push(format!("action:{id}: {error}"));
            }
        }
    }
    // A disconnected target is legal only when this plan enabled that exact
    // identity, and fresh discovery confirms that the enable really succeeded.
    match backend.try_enumerate() {
        Ok(current)
            if current.iter().any(|display| {
                display.id == plan.target && display.usable() && display.supports(&plan.mode)
            }) =>
        {
            match backend.set_mode(&plan.target, &plan.mode) {
                Ok(()) => applied.push(format!("mode:{}", plan.target.key())),
                Err(error) => errors.push(format!("mode: {error}")),
            }
        }
        Ok(_) => errors.push(
            "mode: target is not usable or requested mode is no longer supported after enables"
                .into(),
        ),
        Err(error) => errors.push(format!(
            "mode: could not verify target after enables: {error}"
        )),
    }
    for (id, action) in &plan.monitor_actions {
        if *action != MonitorAction::Disable {
            continue;
        }
        if *action == MonitorAction::Disable {
            if enable_failed {
                errors.push(format!(
                    "action:{id}: disable skipped because a replacement display failed to enable"
                ));
                continue;
            }
            // An enable call may return successfully before the display is
            // actually usable. Re-read before every disable instead of trusting
            // the projected preflight set or an earlier API return value.
            match backend.try_enumerate() {
                Ok(current) => {
                    let removing_usable = current
                        .iter()
                        .any(|display| display.id == *id && display.usable());
                    if removing_usable
                        && current.iter().filter(|display| display.usable()).count() <= 1
                    {
                        errors.push(format!(
                            "action:{id}: would disable the last usable display"
                        ));
                        continue;
                    }
                }
                Err(error) => {
                    errors.push(format!(
                        "action:{id}: could not verify safe disable: {error}"
                    ));
                    continue;
                }
            }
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
    let snapshot = match backend.try_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return OperationOutcome::failure(
                OperationStatus::Failure,
                vec![],
                vec![format!("could not capture topology before apply: {error}")],
                vec![],
            )
        }
    };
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
    let snapshot = match backend.try_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return OperationOutcome::failure(
                OperationStatus::Failure,
                vec![],
                vec![format!("could not capture state before apply: {error}")],
                vec![],
            )
        }
    };
    let mut outcome = operation(backend);
    if !keep_changes
        && matches!(
            outcome.status,
            OperationStatus::Success | OperationStatus::PartialSuccess
        )
    {
        let rollback_result = crate::lifecycle::restore_snapshot_verified(backend, &snapshot);
        match rollback_result {
            Ok(()) => {
                outcome.status = OperationStatus::RolledBack;
                outcome.applied.push("rollback verified".into());
            }
            Err(errors) => {
                outcome.status = OperationStatus::RollbackFailure;
                outcome.rollback_errors.extend(errors);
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
    match crate::lifecycle::restore_snapshot_verified(backend, &snapshot) {
        Ok(()) => OperationOutcome::failure(OperationStatus::RolledBack, vec![], errors, vec![]),
        Err(rollback_errors) => OperationOutcome::failure(
            OperationStatus::RollbackFailure,
            vec![],
            errors,
            rollback_errors,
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
    fn failed_replacement_enable_never_disables_current_display() {
        let mut replacement = d("b");
        replacement.connection = ConnectionState::Disabled;
        replacement.enabled = false;
        replacement.current_mode = None;
        let mut be = FakeBackend::new(vec![d("a"), replacement]);
        be.fail_action_for(id("b"));
        let plan = ProfilePlan {
            target: id("a"),
            mode: Mode::new(1920, 1080, 60, 32),
            monitor_actions: BTreeMap::from([
                (id("a"), MonitorAction::Disable),
                (id("b"), MonitorAction::Enable),
            ]),
        };
        let outcome = apply_profile(&mut be, &plan);
        assert_eq!(outcome.status, OperationStatus::PartialSuccess);
        assert!(be.state(&id("a")).unwrap().usable());
        assert!(outcome
            .errors
            .iter()
            .any(|error| error.contains("disable skipped")));
    }

    #[test]
    fn absent_replacement_is_rejected_before_any_change() {
        let mut absent = d("b");
        absent.connection = ConnectionState::PhysicallyAbsent;
        absent.enabled = false;
        absent.current_mode = None;
        let mut be = FakeBackend::new(vec![d("a"), absent]);
        let before = be.snapshot();
        let plan = ProfilePlan {
            target: id("a"),
            mode: Mode::new(2560, 1440, 144, 32),
            monitor_actions: BTreeMap::from([
                (id("a"), MonitorAction::Disable),
                (id("b"), MonitorAction::Enable),
            ]),
        };
        let outcome = apply_profile(&mut be, &plan);
        assert_eq!(outcome.status, OperationStatus::Failure);
        assert_eq!(be.snapshot(), before);
    }

    #[test]
    fn inactive_target_is_enabled_before_applying_its_mode() {
        let mut target = d("b");
        target.connection = ConnectionState::Disabled;
        target.enabled = false;
        target.current_mode = None;
        let mut be = FakeBackend::new(vec![d("a"), target]);
        let desired = Mode::new(2560, 1440, 144, 32);
        let plan = ProfilePlan {
            target: id("b"),
            mode: desired.clone(),
            monitor_actions: BTreeMap::from([(id("b"), MonitorAction::Enable)]),
        };
        assert_eq!(
            apply_profile(&mut be, &plan).status,
            OperationStatus::Success
        );
        assert_eq!(be.state(&id("b")).unwrap().current_mode, Some(desired));
        assert!(be.state(&id("b")).unwrap().usable());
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
