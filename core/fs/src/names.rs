use super::*;

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LeafName(pub(crate) OsString);

impl LeafName {
    pub fn new(value: impl Into<OsString>) -> Result<Self, InvalidLeafName> {
        let value = value.into();
        validate_leaf_name(&value)?;
        Ok(Self(value))
    }

    pub fn as_os_str(&self) -> &OsStr {
        &self.0
    }
}

pub(crate) fn leaf_names_equivalent(first: &OsStr, second: &OsStr) -> bool {
    platform::leaf_names_equal(first, second)
}

impl fmt::Debug for LeafName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("LeafName").finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("filesystem capability leaf name is invalid")]
pub struct InvalidLeafName;

pub(crate) fn validate_leaf_name(value: &OsStr) -> Result<(), InvalidLeafName> {
    if value.is_empty() || value == OsStr::new(".") || value == OsStr::new("..") {
        return Err(InvalidLeafName);
    }

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let bytes = value.as_bytes();
        if bytes.len() > MAX_LEAF_UNITS || bytes.iter().any(|byte| matches!(byte, 0 | b'/')) {
            return Err(InvalidLeafName);
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let units = value.encode_wide().collect::<Vec<_>>();
        if units.len() > MAX_LEAF_UNITS
            || units
                .iter()
                .any(|unit| matches!(*unit, 0 | 0x2f | 0x3a | 0x5c))
        {
            return Err(InvalidLeafName);
        }
    }

    #[cfg(not(any(unix, windows)))]
    if value.to_string_lossy().contains(['\0', '/', '\\']) {
        return Err(InvalidLeafName);
    }

    Ok(())
}
