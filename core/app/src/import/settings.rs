//! Settings of a foreign instance that have a place in an Axial instance.

use crate::{
    launch::plan::sort_foreign_args,
    settings::{HEAP_MAX_MB, InstanceSettings},
};

/// Zero and empty mean "not set for this instance", as in Axial itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Settings {
    pub max_memory_mb: i32,
    pub min_memory_mb: i32,
    pub java_arguments: String,
    pub window_width: i32,
    pub window_height: i32,
}

impl Settings {
    pub(super) fn set_memory(&mut self, max: Option<i64>, min: Option<i64>) {
        let usable = |value: Option<i64>| {
            value
                .and_then(|value| i32::try_from(value).ok())
                .filter(|value| (1..=HEAP_MAX_MB).contains(value))
        };
        if let Some(max) = usable(max) {
            self.max_memory_mb = max;
        }
        if let Some(min) = usable(min) {
            self.min_memory_mb = min;
        }
    }

    pub(super) fn into_instance(self) -> InstanceSettings {
        InstanceSettings {
            max_memory_mb: self.max_memory_mb,
            min_memory_mb: self.min_memory_mb.min(self.max_memory_mb),
            window_width: self.window_width,
            window_height: self.window_height,
            extra_jvm_args: self.java_arguments,
            auto_optimize: true,
            ..Default::default()
        }
    }
}

/// `-Xmx` and `-Xms` are memory settings in Axial; the rest stay arguments.
pub(super) fn split_memory(arguments: &str, settings: &mut Settings) {
    let Some(words) = shlex::split(arguments) else {
        return;
    };
    let mut rest = Vec::new();
    for word in words {
        if let Some(size) = word.strip_prefix("-Xmx") {
            settings.set_memory(megabytes(size), None);
        } else if let Some(size) = word.strip_prefix("-Xms") {
            settings.set_memory(None, megabytes(size));
        } else {
            rest.push(word);
        }
    }
    settings.java_arguments = joined(&rest);
}

/// Removes arguments that Axial sets itself and would refuse to start with.
/// Returns whether there were any.
pub(super) fn drop_refused(settings: &mut Settings) -> bool {
    match sort_foreign_args(&settings.java_arguments) {
        Ok((_, refused)) if refused.is_empty() => false,
        Ok((accepted, _)) => {
            settings.java_arguments = joined(&accepted);
            true
        }
        Err(_) => {
            settings.java_arguments.clear();
            true
        }
    }
}

pub(super) fn window(width: Option<i64>, height: Option<i64>, settings: &mut Settings) {
    let usable = |value: Option<i64>| {
        value
            .and_then(|value| i32::try_from(value).ok())
            .filter(|value| (1..=16_384).contains(value))
    };
    if let (Some(width), Some(height)) = (usable(width), usable(height)) {
        settings.window_width = width;
        settings.window_height = height;
    }
}

fn joined(words: &[String]) -> String {
    shlex::try_join(words.iter().map(String::as_str)).unwrap_or_default()
}

fn megabytes(size: &str) -> Option<i64> {
    let digits = size.trim_end_matches(|character: char| character.is_ascii_alphabetic());
    let amount: i64 = digits.parse().ok()?;
    match size[digits.len()..].to_ascii_lowercase().as_str() {
        "g" => amount.checked_mul(1024),
        "m" => Some(amount),
        "k" => Some(amount / 1024),
        "" => Some(amount / (1024 * 1024)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_arguments_become_memory_settings() {
        let mut settings = Settings::default();
        split_memory(
            "-Xmx6G -Xms512m -XX:+UseG1GC \"-Dname=two words\"",
            &mut settings,
        );
        assert_eq!(settings.max_memory_mb, 6144);
        assert_eq!(settings.min_memory_mb, 512);
        assert_eq!(
            shlex::split(&settings.java_arguments).unwrap(),
            ["-XX:+UseG1GC", "-Dname=two words"]
        );
        settings.into_instance().validate().unwrap();
    }

    #[test]
    fn arguments_that_would_stop_every_launch_stay_behind() {
        let mut settings = Settings {
            java_arguments:
                "-XX:+UseZGC -javaagent:/opt/agent.jar -Djava.library.path=/opt/natives".into(),
            ..Default::default()
        };
        assert!(drop_refused(&mut settings));
        assert_eq!(settings.java_arguments, "-XX:+UseZGC");
        assert!(!drop_refused(&mut settings));
    }
}
