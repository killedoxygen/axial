use crate::launch::JavaVersion;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaRuntimeInfo {
    pub id: String,
    pub major: u32,
    #[serde(default)]
    pub update: u32,
    #[serde(default)]
    pub distribution: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JavaRuntimeResult {
    pub path: String,
    pub component: String,
    pub major: i32,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RuntimeId(pub String);

impl RuntimeId {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<String> for RuntimeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for RuntimeId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSourceFailureKind {
    Unavailable,
    MetadataInvalid,
    IntegrityMismatch,
    PolicyRejected,
}

impl RuntimeSourceFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::MetadataInvalid => "metadata_invalid",
            Self::IntegrityMismatch => "integrity_mismatch",
            Self::PolicyRejected => "policy_rejected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeOverride {
    None,
    Component(RuntimeId),
    ExecutablePath(PathBuf),
}

pub const JAVA_8_MINIMUM_UPDATE: u32 = 312;

/// Which Java a game or a loader's tool needs: the major version, for Java 8 at
/// least update [`JAVA_8_MINIMUM_UPDATE`], and the architecture of this
/// computer, or x86_64 where Windows on Arm translates it. The libraries for
/// Apple silicon are native, so an Intel Java can't load them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JavaRequirement {
    pub major: u32,
    pub architecture: super::probe::JavaArchitecture,
    pub translates_x86_64: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JavaRequirementRefusal {
    InvalidVersion,
    IncompatibleVersion {
        required: u32,
        actual: u32,
    },
    OutdatedJava8,
    UnknownArchitecture,
    IncompatibleArchitecture {
        required: super::probe::JavaArchitecture,
        actual: super::probe::JavaArchitecture,
    },
}

impl JavaRequirement {
    pub fn for_current_host(major: u32) -> Self {
        Self {
            major,
            architecture: super::probe::JavaArchitecture::parse(std::env::consts::ARCH),
            translates_x86_64: cfg!(all(target_os = "windows", target_arch = "aarch64")),
        }
    }

    pub fn for_game(java: &JavaVersion) -> Result<Self, JavaRequirementRefusal> {
        java.major_version
            .try_into()
            .map(Self::for_current_host)
            .map_err(|_| JavaRequirementRefusal::InvalidVersion)
    }

    /// Checks the version alone, as the metadata states it before the download.
    pub fn admits_version(&self, major: u32, update: u32) -> Result<(), JavaRequirementRefusal> {
        if self.major == 0 || major == 0 {
            return Err(JavaRequirementRefusal::InvalidVersion);
        }
        if major != self.major {
            return Err(JavaRequirementRefusal::IncompatibleVersion {
                required: self.major,
                actual: major,
            });
        }
        if major == 8 && update < JAVA_8_MINIMUM_UPDATE {
            return Err(JavaRequirementRefusal::OutdatedJava8);
        }
        Ok(())
    }

    pub fn admits_architecture(
        &self,
        architecture: super::probe::JavaArchitecture,
    ) -> Result<(), JavaRequirementRefusal> {
        use super::probe::JavaArchitecture;
        if architecture == JavaArchitecture::Unknown
            || self.architecture == JavaArchitecture::Unknown
        {
            return Err(JavaRequirementRefusal::UnknownArchitecture);
        }
        let translated = self.translates_x86_64
            && self.architecture == JavaArchitecture::Aarch64
            && architecture == JavaArchitecture::X86_64;
        if architecture != self.architecture && !translated {
            return Err(JavaRequirementRefusal::IncompatibleArchitecture {
                required: self.architecture,
                actual: architecture,
            });
        }
        Ok(())
    }

    pub fn validate(
        &self,
        info: &JavaRuntimeInfo,
        architecture: super::probe::JavaArchitecture,
    ) -> Result<(), JavaRequirementRefusal> {
        self.admits_version(info.major, info.update)?;
        self.admits_architecture(architecture)
    }
}
