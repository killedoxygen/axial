//! The Java types of the API, and which Java is chosen.

pub use axial_minecraft::{
    JavaArchitecture, JavaProbeError, JavaRequirement, JavaRequirementRefusal, JavaRuntimeInfo,
    JavaRuntimeResult,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ts_rs::TS;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, TS)]
pub struct JavaRuntimesResponse {
    pub runtimes: Vec<JavaRuntimeResult>,
}

/// The player reads these, so they hold no paths, output or system errors.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum JavaDiscoveryError {
    #[error(transparent)]
    Probe(#[from] JavaProbeError),
    #[error(transparent)]
    Requirement(#[from] JavaRequirementRefusal),
    #[error("The managed Java runtime is not ready.")]
    ManagedNotReady,
    #[error("Managed Java runtime acquisition failed: {}.", .0.as_str())]
    ManagedSource(axial_minecraft::runtime::RuntimeSourceFailureKind),
    #[error("The managed Java runtime is unavailable for this platform.")]
    ManagedUnsupportedPlatform,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(major: u32, update: u32) -> JavaRuntimeInfo {
        JavaRuntimeInfo {
            id: String::new(),
            major,
            update,
            distribution: "zulu".into(),
            path: String::new(),
        }
    }

    #[test]
    fn selection_enforces_major_update_and_architecture() {
        let request = JavaRequirement {
            major: 8,
            architecture: JavaArchitecture::Aarch64,
            translates_x86_64: false,
        };
        let request = |info: &JavaRuntimeInfo, architecture| request.validate(info, architecture);
        assert_eq!(
            request(&info(8, 311), JavaArchitecture::Aarch64),
            Err(JavaRequirementRefusal::OutdatedJava8)
        );
        assert!(request(&info(8, 312), JavaArchitecture::Aarch64).is_ok());
        assert!(matches!(
            request(&info(17, 10), JavaArchitecture::Aarch64),
            Err(JavaRequirementRefusal::IncompatibleVersion { .. })
        ));
        assert!(matches!(
            request(&info(8, 312), JavaArchitecture::X86_64),
            Err(JavaRequirementRefusal::IncompatibleArchitecture { .. })
        ));
        assert_eq!(
            request(&info(8, 312), JavaArchitecture::Unknown),
            Err(JavaRequirementRefusal::UnknownArchitecture)
        );
        assert!(
            JavaRequirement {
                major: 8,
                architecture: JavaArchitecture::Aarch64,
                translates_x86_64: true,
            }
            .validate(&info(8, 312), JavaArchitecture::X86_64)
            .is_ok()
        );
    }

    #[test]
    fn runtime_response_keeps_existing_wire_shape() {
        let value = JavaRuntimesResponse {
            runtimes: vec![JavaRuntimeResult {
                path: "/java/bin/java".into(),
                component: "java-runtime-delta".into(),
                major: 21,
                source: "managed".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            serde_json::json!({"runtimes":[{"path":"/java/bin/java","component":"java-runtime-delta","major":21,"source":"managed"}]})
        );
    }
}
