//! Installs, finds and probes the Java runtimes that games use.

mod folder;
mod install;
mod manifest;
mod model;
mod probe;
mod zulu;

pub use folder::{
    ManagedRuntimeCache, ManagedRuntimeComponent, ManagedRuntimeLaunchReceipt,
    is_known_runtime_component, parse_runtime_override, preferred_runtime_component,
};
pub use model::{
    JAVA_8_MINIMUM_UPDATE, JavaRequirement, JavaRequirementRefusal, JavaRuntimeInfo,
    JavaRuntimeResult, RuntimeId, RuntimeOverride, RuntimeSourceFailureKind,
};
#[cfg(any(test, feature = "test-support"))]
pub use probe::probe_java_within;
pub use probe::{
    JavaAnswers, JavaArchitecture, JavaProbeError, JavaProbeReceipt, probe_java,
    probe_java_with_options,
};
