//! Settings of a foreign instance that have a place in an Axial instance.

use crate::{
    launch::plan::sort_foreign_args,
    settings::{HEAP_MAX_MB, HEAP_MIN_MB, INITIAL_HEAP_MIN_MB, InstanceSettings},
};

/// The smallest window a launch accepts.
const WINDOW: std::ops::RangeInclusive<i32> = 320..=16_384;

pub(super) fn memory(settings: &mut InstanceSettings, max: Option<i64>, min: Option<i64>) {
    let usable = |value: Option<i64>, least: i32| {
        value
            .and_then(|value| i32::try_from(value).ok())
            .filter(|value| (1..=HEAP_MAX_MB).contains(value))
            .map(|value| value.max(least))
    };
    if let Some(max) = usable(max, HEAP_MIN_MB) {
        settings.max_memory_mb = max;
    }
    if let Some(min) = usable(min, INITIAL_HEAP_MIN_MB) {
        settings.min_memory_mb = min;
    }
    settings.min_memory_mb = settings.min_memory_mb.min(settings.max_memory_mb);
}

pub(super) fn window(settings: &mut InstanceSettings, width: Option<i64>, height: Option<i64>) {
    let usable = |value: Option<i64>| {
        value
            .and_then(|value| i32::try_from(value).ok())
            .filter(|value| WINDOW.contains(value))
    };
    if let (Some(width), Some(height)) = (usable(width), usable(height)) {
        settings.window_width = width;
        settings.window_height = height;
    }
}

/// `-Xmx` and `-Xms` are memory settings in Axial; the rest stay arguments.
pub(super) fn java_arguments(settings: &mut InstanceSettings, written: &str) {
    let mut words = shlex::split(written).unwrap_or_default();
    let (mut max, mut min) = (None, None);
    words.retain(|word| {
        if let Some(size) = word.strip_prefix("-Xmx") {
            max = megabytes(size);
        } else if let Some(size) = word.strip_prefix("-Xms") {
            min = megabytes(size);
        } else {
            return true;
        }
        false
    });
    memory(settings, max, min);
    settings.extra_jvm_args = joined(&words);
}

/// Removes arguments that Axial would refuse to start with. Returns whether
/// there were any.
pub(super) fn drop_refused(settings: &mut InstanceSettings) -> bool {
    let (accepted, refused) = sort_foreign_args(&settings.extra_jvm_args);
    settings.extra_jvm_args = joined(&accepted);
    refused
}

pub(super) fn joined(words: &[String]) -> String {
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
        let mut settings = InstanceSettings::default();
        java_arguments(
            &mut settings,
            "-Xms128m -Xmx6G -XX:+UseG1GC \"-Dname=two words\"",
        );
        assert_eq!(
            (settings.max_memory_mb, settings.min_memory_mb),
            (6144, 256)
        );
        assert_eq!(
            shlex::split(&settings.extra_jvm_args).unwrap(),
            ["-XX:+UseG1GC", "-Dname=two words"]
        );
        settings.validate().unwrap();
    }

    #[test]
    fn arguments_that_would_stop_every_launch_stay_behind() {
        let mut settings = InstanceSettings {
            extra_jvm_args:
                "-XX:+UseZGC -javaagent:/opt/agent.jar -Djava.library.path=/opt/natives".into(),
            ..Default::default()
        };
        assert!(drop_refused(&mut settings));
        assert_eq!(settings.extra_jvm_args, "-XX:+UseZGC");
        assert!(!drop_refused(&mut settings));
    }
}
