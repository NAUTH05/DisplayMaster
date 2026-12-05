//! Platform-independent display management domain and fake backend.
//!
//! The Windows adapter lives behind a platform boundary in the application layer;
//! this crate deliberately keeps the state machine testable without touching host
//! display settings.

mod backend;
mod model;
mod operations;
mod profiles;

pub use backend::{BackendError, DisplayBackend, FakeBackend, Snapshot};
pub use model::{
    AdapterId, ConnectionState, DisplayId, DisplayPathId, DisplayState, Mode, MonitorAction,
    PhysicalTargetId, PnpInstanceId, TargetRef,
};
pub use operations::{
    apply_profile, apply_topology, apply_with_confirmation, ApplyError, OperationOutcome,
    OperationStatus, ProfilePlan, TopologyAction,
};
pub use profiles::{
    load_profiles, resolve_target, save_profiles, Profile, ProfileError, ProfileStore,
    TargetResolution,
};
