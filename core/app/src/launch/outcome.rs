//! Neutral launch evidence and terminal outcome classification.
//! No repair, retry, relaunch, or process ownership is granted by an outcome.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    Unknown,
    JvmUnsupportedOption,
    JvmExperimentalUnlock,
    JvmOptionOrdering,
    JavaRuntimeMismatch,
    OutOfMemory,
    GraphicsUnavailable,
    MissingDependency,
    ModTransformationFailure,
    ClasspathModuleConflict,
    LauncherManagedArtifactSignature,
    AuthModeIncompatible,
    LoaderBootstrapFailure,
    StartupStalled,
}

const PIXEL_ERROR: &str = "org.lwjgl.LWJGLException: Pixel format not accelerated";

#[derive(Default)]
pub(super) enum GlCheck {
    #[default]
    Disabled,
    Legacy,
    Header,
    PostRender,
    Startup,
    Initializing,
    InvalidEnum,
    CheckGlError,
}

impl GlCheck {
    pub(super) fn for_version(version: &str) -> Self {
        // These clients call System.exit(0) on a GL error. Later clients log it and continue.
        const EXIT_ON_GL_ERROR: &str = "
            b1.5_01 b1.5 b1.4_01 b1.4 b1.3_01 b1.3b b1.2_02 b1.2_01 b1.2
            b1.1_02 b1.1_01 b1.0.2 b1.0_01 b1.0
            a1.2.6 a1.2.5 a1.2.4_01 a1.2.3_04 a1.2.3_02 a1.2.3_01 a1.2.3 a1.2.2b a1.2.2a
            a1.2.1_01 a1.2.1 a1.2.0_02 a1.2.0_01 a1.2.0 a1.1.2_01 a1.1.2 a1.1.0
            a1.0.17_04 a1.0.17_02 a1.0.16 a1.0.15 a1.0.14 a1.0.11 a1.0.5_01 a1.0.4
            c0.30_01c c0.0.13a c0.0.13a_03 c0.0.11a";
        const WINDOWS_STARTUP: &str = "
            1.7.2 1.7.1 1.7 13w43a 13w42b 13w42a 13w41b 13w41a 13w39b 13w39a
            13w38c 13w38b 13w38a 13w37b 13w37a 13w36b 13w36a";
        let listed = |ids: &str| ids.split_ascii_whitespace().any(|id| id == version);
        if listed(EXIT_ON_GL_ERROR) {
            Self::Legacy
        } else if listed(WINDOWS_STARTUP) {
            Self::Startup
        } else {
            Self::Disabled
        }
    }

    pub(super) fn observe(&mut self, line: &str) -> bool {
        use GlCheck::*;
        const CHECK: &str = "at org.lwjgl.opengl.Util.checkGLError(Util.java:59)";
        const SWAP: &str = "at org.lwjgl.opengl.WindowsContextImplementation.setSwapInterval(WindowsContextImplementation.java:113)";
        *self = match (&*self, line) {
            (Disabled, _) => return false,
            (Header, "@ Post render") => PostRender,
            (PostRender, "1280: Invalid enum") => return true,
            (Legacy | Header | PostRender, "########## GL ERROR ##########") => Header,
            (Legacy | Header | PostRender, _) => Legacy,
            (_, "Description: Initializing game") => Initializing,
            (Initializing, PIXEL_ERROR) => return true,
            (Initializing, "org.lwjgl.opengl.OpenGLException: Invalid enum (1280)") => InvalidEnum,
            (InvalidEnum, frame) if frame.trim_start() == CHECK => CheckGlError,
            (CheckGlError, frame) if frame.trim_start() == SWAP => return true,
            _ => Startup,
        };
        false
    }
}

/// Captured evidence contains no command arguments, paths, credentials, or raw output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchEvidence {
    pub boot_observed: bool,
    pub failure_classes: Vec<FailureClass>,
    pub(super) graphics_api_unavailable: bool,
    pub(super) graphics_window_creation_failed: bool,
    pub(super) pixel_format_refused: bool,
}

impl LaunchEvidence {
    pub fn observe_line(&mut self, line: &str) {
        self.boot_observed |= boot_marker_detected(line);
        self.observe_failure(classify_startup_failure_text(line));
        self.graphics_api_unavailable |= line.trim() == "[LWJGL] GLFW_API_UNAVAILABLE error";
        self.graphics_window_creation_failed |= is_uncaught_glfw_window_failure(line);
        // Old clients retry once before showing the persistent driver error.
        let pixel_error = line.trim() == PIXEL_ERROR;
        if self.graphics_api_unavailable && self.graphics_window_creation_failed
            || pixel_error && self.pixel_format_refused
        {
            self.observe_failure(FailureClass::GraphicsUnavailable);
        }
        self.pixel_format_refused |= pixel_error;
    }

    pub fn observe_failure(&mut self, class: FailureClass) {
        if class != FailureClass::Unknown && !self.failure_classes.contains(&class) {
            self.failure_classes.push(class);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionExitFacts {
    pub process_exited: bool,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stop_requested: bool,
    pub was_running: bool,
    pub tree_settled: bool,
    pub outputs_drained: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionOutcomeKind {
    Clean,
    Stopped,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionExitReason {
    SpawnFailed,
    CleanExit,
    ExternalUserClosed,
    LauncherStopped,
    StartupStalled,
    StartupFailed,
    CrashedBeforeBoot,
    CrashedAfterBoot,
    UnknownExit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SessionOutcome {
    pub kind: SessionOutcomeKind,
    pub reason: SessionExitReason,
    pub failure_class: Option<FailureClass>,
    pub summary: String,
}

impl SessionOutcome {
    /// Used only when the process owner knows spawn did not create a child.
    pub fn spawn_failed() -> Self {
        Self {
            kind: SessionOutcomeKind::Failed,
            reason: SessionExitReason::SpawnFailed,
            failure_class: None,
            summary: "The game process could not be started.".to_owned(),
        }
    }

    pub fn summary(&self) -> &'static str {
        match self.reason {
            SessionExitReason::SpawnFailed => "The game process could not be started.",
            SessionExitReason::CleanExit => "The game closed normally.",
            SessionExitReason::ExternalUserClosed => {
                "The game was closed outside the launcher after startup."
            }
            SessionExitReason::LauncherStopped => "The game was stopped from the launcher.",
            SessionExitReason::StartupStalled => "Game startup did not complete.",
            SessionExitReason::StartupFailed => match self.failure_class {
                Some(FailureClass::GraphicsUnavailable) => {
                    "The game could not start because OpenGL is unavailable or incompatible."
                }
                Some(FailureClass::MissingDependency) => {
                    "A mod needs another mod or loader version that isn't installed, so the game could not start."
                }
                _ => "The game could not finish starting.",
            },
            SessionExitReason::CrashedBeforeBoot => "The game exited unexpectedly during startup.",
            SessionExitReason::CrashedAfterBoot => "The game exited unexpectedly after startup.",
            SessionExitReason::UnknownExit => {
                "The game exited without enough evidence to classify the result."
            }
        }
    }
}

/// Child exit, descendant settlement and output drainage are separate facts.
/// Incomplete settlement must remain visibly nonterminal in the session owner.
pub fn classify_session_outcome(
    facts: SessionExitFacts,
    evidence: &LaunchEvidence,
) -> Option<SessionOutcome> {
    if !facts.process_exited || !facts.tree_settled || !facts.outputs_drained {
        return None;
    }
    let stalled = evidence
        .failure_classes
        .contains(&FailureClass::StartupStalled);
    let failure_class = if stalled {
        Some(FailureClass::StartupStalled)
    } else {
        classify_launch_failure(&evidence.failure_classes, facts.exit_code)
    };
    use SessionExitReason::*;
    use SessionOutcomeKind::{Clean, Failed, Stopped, Unknown};
    let abnormal = facts.signal.is_some() || facts.exit_code.is_some_and(|code| code != 0);
    let (kind, reason) = if stalled {
        (Failed, StartupStalled)
    } else if failure_class == Some(FailureClass::GraphicsUnavailable)
        || (!evidence.boot_observed && failure_class == Some(FailureClass::MissingDependency))
    {
        // A startup error dialog can keep the JVM alive until the user stops it.
        (Failed, StartupFailed)
    } else if facts.stop_requested {
        (Stopped, LauncherStopped)
    } else if evidence.boot_observed && facts.exit_code == Some(0) && !abnormal {
        let reason = if facts.was_running {
            ExternalUserClosed
        } else {
            CleanExit
        };
        (Clean, reason)
    } else if evidence.boot_observed && abnormal {
        (Failed, CrashedAfterBoot)
    } else if !evidence.boot_observed
        && failure_class.is_some_and(|class| class != FailureClass::Unknown)
    {
        (Failed, StartupFailed)
    } else if abnormal {
        (Failed, CrashedBeforeBoot)
    } else {
        (Unknown, UnknownExit)
    };
    let mut outcome = SessionOutcome {
        kind,
        reason,
        failure_class: failure_class.filter(|_| kind == SessionOutcomeKind::Failed),
        summary: String::new(),
    };
    outcome.summary = outcome.summary().to_owned();
    Some(outcome)
}

pub fn boot_marker_detected(text: &str) -> bool {
    ["Setting user:", "LWJGL Version", "Minecraft Launcher"]
        .iter()
        .any(|marker| text.contains(marker))
        || text.trim() == "OpenAL initialized."
        || (text.contains("[Render thread")
            && text.contains("Created:")
            && (text.contains("textures/atlas/") || text.contains("-atlas")))
}

fn is_out_of_memory_failure_line(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    let marker = "java.lang.outofmemoryerror";
    let throwable = lower
        .strip_prefix(marker)
        .is_some_and(has_throwable_boundary)
        || lower
            .strip_prefix("caused by: ")
            .and_then(|value| value.strip_prefix(marker))
            .is_some_and(has_throwable_boundary)
        || lower
            .strip_prefix("exception in thread ")
            .is_some_and(|value| {
                value.find(marker).is_some_and(|index| {
                    index > 0 && has_throwable_boundary(&value[index + marker.len()..])
                })
            });
    throwable
        || lower == "gc overhead limit exceeded"
        || lower == "# there is insufficient memory for the java runtime environment to continue."
        || lower
            .strip_prefix("# native memory allocation (")
            .and_then(|detail| detail.split_once(") failed to "))
            .is_some_and(|(_, failure)| {
                failure.starts_with("allocate ") || failure.starts_with("map ")
            })
        || lower
            .strip_prefix("# out of memory error (")
            .is_some_and(|detail| detail.ends_with(')'))
}

fn has_throwable_boundary(remainder: &str) -> bool {
    remainder
        .chars()
        .next()
        .is_none_or(|character| character == ':' || character.is_ascii_whitespace())
}

pub fn classify_startup_failure_text(text: &str) -> FailureClass {
    if is_graphics_unavailable_failure(text) {
        return FailureClass::GraphicsUnavailable;
    }
    let lower = text.trim().to_lowercase();
    if lower.is_empty() {
        return FailureClass::Unknown;
    }
    if lower.contains("unrecognized vm option") || lower.contains("unsupported vm option") {
        return FailureClass::JvmUnsupportedOption;
    }
    if lower.contains("must be enabled via -xx:+unlockexperimentalvmoptions") {
        return FailureClass::JvmExperimentalUnlock;
    }
    if lower.contains("unlock option must precede")
        || lower.contains("unlockexperimentalvmoptions must precede")
        || lower.contains("unlockdiagnosticvmoptions must precede")
    {
        return FailureClass::JvmOptionOrdering;
    }
    if lower.contains("unsupportedclassversionerror")
        || lower.contains("compiled by a more recent version of the java runtime")
        || contains_requires_java_version(&lower)
    {
        return FailureClass::JavaRuntimeMismatch;
    }
    if contains_out_of_memory_failure(&lower) {
        return FailureClass::OutOfMemory;
    }
    if contains_artifact_signature_failure(&lower) {
        return FailureClass::LauncherManagedArtifactSignature;
    }
    if contains_missing_dependency_failure(&lower) {
        return FailureClass::MissingDependency;
    }
    if contains_mod_transformation_failure(&lower) {
        return FailureClass::ModTransformationFailure;
    }
    if lower.contains("resolutionexception: modules")
        || lower.contains("export package")
        || lower.contains("modulelayerhandler.buildlayer")
        || lower.contains("noclassdeffounderror")
        || lower.contains("classnotfoundexception")
        || lower.contains("failed to locate library:")
        || lower.contains("unsatisfiedlinkerror")
    {
        return FailureClass::ClasspathModuleConflict;
    }
    if lower.contains("nosuchelementexception: no value present")
        || (contains_loader_bootstrap_marker(&lower) && contains_failure_context(&lower))
    {
        return FailureClass::LoaderBootstrapFailure;
    }
    if lower.contains("microsoft account")
        || lower.contains("check your microsoft account")
        || lower.contains("multiplayer is disabled")
    {
        return FailureClass::AuthModeIncompatible;
    }
    FailureClass::Unknown
}

fn is_graphics_unavailable_failure(text: &str) -> bool {
    let text = text.trim();
    // Minecraft 26.x aborts the JVM when its render thread has no usable OpenGL context.
    if let Some((thread, message)) = text
        .strip_prefix("FATAL ERROR in native method: [LWJGL] Thread[")
        .and_then(|rest| rest.split_once("]: "))
    {
        return thread.contains("Render thread")
            && message.starts_with(
                "No context is current or a function that is not available in the current context was called.",
            );
    }
    let Some(throwable) = text.strip_prefix("<log4j:Throwable><![CDATA[") else {
        return false;
    };
    let Some((class, message)) = throwable.split_once(": ") else {
        return false;
    };
    !class.is_empty()
        && class
            .chars()
            .all(|value| value.is_ascii_alphanumeric() || matches!(value, '.' | '$' | '_'))
        && message
            .strip_suffix("]]></log4j:Throwable>")
            .unwrap_or(message)
            == "GLFW error 65542: WGL: The driver does not appear to support OpenGL"
}

fn is_uncaught_glfw_window_failure(text: &str) -> bool {
    let text = text.trim();
    let text = text
        .strip_prefix("<log4j:Message><![CDATA[")
        .and_then(|text| text.strip_suffix("]]></log4j:Message>"))
        .unwrap_or(text);
    let Some((line, message)) = text
        .strip_prefix("[java.lang.ThreadGroup:uncaughtException:")
        .and_then(|text| text.split_once("]: "))
    else {
        return false;
    };
    !line.is_empty()
        && line.bytes().all(|value| value.is_ascii_digit())
        && message == "java.lang.RuntimeException: Failed to create the GLFW window"
}

pub fn classify_launch_failure(
    stdout_classes: &[FailureClass],
    exit_code: Option<i32>,
) -> Option<FailureClass> {
    if exit_code == Some(0) {
        return stdout_classes
            .contains(&FailureClass::GraphicsUnavailable)
            .then_some(FailureClass::GraphicsUnavailable);
    }
    Some(
        stdout_classes
            .iter()
            .copied()
            .filter(|class| *class != FailureClass::StartupStalled)
            .min_by_key(|class| failure_class_precedence(*class))
            .unwrap_or(FailureClass::Unknown),
    )
}

fn failure_class_precedence(class: FailureClass) -> u8 {
    match class {
        FailureClass::StartupStalled => 0,
        FailureClass::JvmUnsupportedOption => 1,
        FailureClass::JvmExperimentalUnlock => 2,
        FailureClass::JvmOptionOrdering => 3,
        FailureClass::JavaRuntimeMismatch => 4,
        FailureClass::OutOfMemory => 5,
        FailureClass::LauncherManagedArtifactSignature => 6,
        FailureClass::GraphicsUnavailable => 7,
        FailureClass::MissingDependency => 8,
        FailureClass::ModTransformationFailure => 9,
        FailureClass::ClasspathModuleConflict => 10,
        FailureClass::LoaderBootstrapFailure => 11,
        FailureClass::AuthModeIncompatible => 12,
        FailureClass::Unknown => 13,
    }
}

fn contains_out_of_memory_failure(text: &str) -> bool {
    text.lines().any(is_out_of_memory_failure_line)
}

fn contains_requires_java_version(text: &str) -> bool {
    text.lines().any(|line| {
        ["requires java ", "requires java version "]
            .into_iter()
            .any(|marker| {
                line.find(marker).is_some_and(|index| {
                    line[index + marker.len()..]
                        .trim_start()
                        .chars()
                        .next()
                        .is_some_and(|character| character.is_ascii_digit())
                })
            })
    })
}

fn contains_artifact_signature_failure(text: &str) -> bool {
    text.contains("invalid signature file digest")
        || (text.contains("securityexception")
            && text.contains("signer information does not match")
            && text.contains("same package"))
        || (text.contains("securityexception")
            && text.contains("signature file")
            && text.contains("digest"))
        || (text.contains("securityexception")
            && text.contains("manifest main attributes")
            && text.contains("digest"))
        || (text.contains("securityexception") && text.contains("digest error"))
}

fn contains_missing_dependency_failure(text: &str) -> bool {
    text.lines().map(str::trim).any(|line| {
        throwable_line_names(line, "net.minecraftforge.fml.common.missingmodsexception")
            || throwable_line_names(line, "cpw.mods.fml.common.missingmodsexception")
            || line == "missing or unsupported mandatory dependencies:"
            // Fabric's resolver failure, also inside a log4j XML throwable.
            || line.contains(
                "net.fabricmc.loader.impl.formattedexception: some of your mods are incompatible",
            )
            || (line.starts_with("- mod '")
                && ((line.contains(" requires ")
                    && (line.ends_with(", which is missing!")
                        || line.contains(", but only the wrong version is present: ")))
                    || (line.contains(" is incompatible with ")
                        && line.contains(", yet a conflicting version is present: "))))
    })
}

fn contains_mod_transformation_failure(text: &str) -> bool {
    const MIXIN_THROWABLES: [&str; 6] = [
        "org.spongepowered.asm.mixin.transformer.throwables.mixinapplyerror",
        "org.spongepowered.asm.mixin.transformer.throwables.mixintransformererror",
        "org.spongepowered.asm.mixin.transformer.throwables.invalidmixinexception",
        "org.spongepowered.asm.mixin.injection.throwables.injectionerror",
        "org.spongepowered.asm.mixin.injection.throwables.invalidinjectionexception",
        "org.spongepowered.asm.mixin.injection.throwables.injectionvalidationexception",
    ];
    text.lines().map(str::trim).any(|line| {
        MIXIN_THROWABLES
            .iter()
            .any(|class| throwable_line_names(line, class))
            || line.starts_with("failed to load coremod ")
            || line.starts_with("error loading coremod ")
    })
}

fn throwable_line_names(line: &str, class: &str) -> bool {
    line.split_ascii_whitespace()
        .map(|token| token.trim_end_matches(':'))
        .any(|token| token == class)
}

fn contains_loader_bootstrap_marker(text: &str) -> bool {
    text.contains("bootstraplauncher")
        || text.contains("modlauncher")
        || text.contains("fml loading")
}

fn contains_failure_context(text: &str) -> bool {
    text.contains("exception")
        || text.contains("error")
        || text.contains("fail")
        || text.contains("unable")
        || text.contains("could not")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_memory_lines_require_a_throwable_boundary() {
        for line in [
            "java.lang.OutOfMemoryError: Java heap space",
            "Caused by: java.lang.OutOfMemoryError",
            "Exception in thread main java.lang.OutOfMemoryError: Metaspace",
        ] {
            assert!(is_out_of_memory_failure_line(line), "{line}");
        }
        for line in [
            "java.lang.OutOfMemoryErrorHelper: decoy",
            "Caused by: java.lang.OutOfMemoryErrorGuide: decoy",
            "Exception in thread main java.lang.OutOfMemoryErrorHelper: decoy",
            "Comment: Out of Memory Error is the title of this guide",
        ] {
            assert!(!is_out_of_memory_failure_line(line), "{line}");
        }
    }

    fn exit_facts() -> SessionExitFacts {
        SessionExitFacts {
            process_exited: true,
            exit_code: Some(0),
            signal: None,
            stop_requested: false,
            was_running: false,
            tree_settled: true,
            outputs_drained: true,
        }
    }

    #[test]
    fn terminal_outcome_waits_for_process_tree_and_both_output_streams() {
        let evidence = LaunchEvidence {
            boot_observed: true,
            ..Default::default()
        };
        let complete = exit_facts();
        let classify = |facts| classify_session_outcome(facts, &evidence);
        let mut no_exit = complete;
        no_exit.process_exited = false;
        let mut live_tree = complete;
        live_tree.tree_settled = false;
        let mut pending_output = complete;
        pending_output.outputs_drained = false;
        for facts in [no_exit, live_tree, pending_output] {
            assert!(classify(facts).is_none());
        }
        assert_eq!(classify(complete).unwrap().kind, SessionOutcomeKind::Clean);
    }

    #[test]
    fn zero_exit_before_boot_is_unknown_and_stop_is_not_a_crash() {
        let evidence = LaunchEvidence::default();
        let reason = |facts| classify_session_outcome(facts, &evidence).unwrap().reason;
        assert_eq!(reason(exit_facts()), SessionExitReason::UnknownExit);
        let mut signalled = SessionExitFacts {
            exit_code: None,
            signal: Some(9),
            ..exit_facts()
        };
        assert_eq!(reason(signalled), SessionExitReason::CrashedBeforeBoot);
        signalled.stop_requested = true;
        assert_eq!(reason(signalled), SessionExitReason::LauncherStopped);
    }

    #[test]
    fn stopping_a_start_held_on_a_loader_dependency_error_is_a_failure() {
        let mut evidence = LaunchEvidence::default();
        for line in [
            "<log4j:Message><![CDATA[Incompatible mods found!]]></log4j:Message>",
            "<log4j:Throwable><![CDATA[net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!",
            "\t - Mod 'Nuit Interop' (nuit_interop) 1.0.0 requires version 1.0.0 of nuit, which is missing!",
        ] {
            evidence.observe_line(line);
        }
        let facts = SessionExitFacts {
            exit_code: None,
            signal: Some(15),
            stop_requested: true,
            was_running: true,
            ..exit_facts()
        };
        let outcome = classify_session_outcome(facts, &evidence).unwrap();
        assert_eq!(
            (outcome.kind, outcome.reason, outcome.failure_class),
            (
                SessionOutcomeKind::Failed,
                SessionExitReason::StartupFailed,
                Some(FailureClass::MissingDependency)
            )
        );
        assert!(
            outcome
                .summary
                .starts_with("A mod needs another mod or loader version")
        );
        evidence.boot_observed = true;
        assert_eq!(
            classify_session_outcome(facts, &evidence).unwrap().reason,
            SessionExitReason::LauncherStopped
        );
    }

    #[test]
    fn explicit_stall_remains_the_reason_when_the_process_is_stopped() {
        let evidence = LaunchEvidence {
            boot_observed: false,
            failure_classes: vec![FailureClass::StartupStalled],
            ..Default::default()
        };
        let facts = SessionExitFacts {
            stop_requested: true,
            exit_code: Some(1),
            ..exit_facts()
        };
        assert_eq!(
            classify_session_outcome(facts, &evidence).unwrap().reason,
            SessionExitReason::StartupStalled
        );
    }
    fn assert_class(expected: FailureClass, lines: &[&str]) {
        for line in lines {
            assert_eq!(classify_startup_failure_text(line), expected, "{line:?}");
        }
    }

    #[test]
    fn startup_failure_text_classification_is_bounded_to_failure_class() {
        use FailureClass::*;
        assert_class(
            Unknown,
            &[
                "FATAL ERROR in native method: [LWJGL] Thread[#41,Worker-Main-2,5,main]: No context is current or a function that is not available in the current context was called. The JVM will abort execution.",
                "[LWJGL] No context is current or a function that is not available in the current context was called.",
                "at com.mojang.renderpearl.backend.opengl.GlBackend.createDevice(GlBackend.java:68)",
                "[main/INFO] [cpw.mods.modlauncher.Launcher/MODLAUNCHER]: ModLauncher running",
                "[EARLYDISPLAY/]: If this message is the only thing at the bottom of your log before a crash, you probably have a driver issue.",
                "This troubleshooting guide requires Java knowledge",
                "The Example mod must precede another mod in the load order",
                "ordinary launcher output",
            ],
        );
        for (output, expected) in [
            (
                "Unrecognized VM option '-XX:+UseZGC' in /home/alice/.axial/instances/secret",
                JvmUnsupportedOption,
            ),
            (
                "java.lang.UnsupportedClassVersionError: compiled by a more recent version of the Java Runtime",
                JavaRuntimeMismatch,
            ),
            ("Mod Example requires Java 17 or later", JavaRuntimeMismatch),
            (
                "UnlockExperimentalVMOptions must precede 'UseZGC'",
                JvmOptionOrdering,
            ),
            (
                "Caused by: java.lang.NoClassDefFoundError: org/lwjgl/glfw/GLFW",
                ClasspathModuleConflict,
            ),
            (
                "java.lang.UnsatisfiedLinkError: Failed to locate library: lwjgl.dll",
                ClasspathModuleConflict,
            ),
            (
                "java.lang.SecurityException: class net.minecraft.SomeClass signer information does not match signer information of other classes in the same package",
                LauncherManagedArtifactSignature,
            ),
            (
                "Exception in thread \"main\" java.lang.SecurityException: Invalid signature file digest for Manifest main attributes",
                LauncherManagedArtifactSignature,
            ),
            (
                "java.lang.SecurityException: SHA-256 digest error for net/minecraft/client/Minecraft.class",
                LauncherManagedArtifactSignature,
            ),
            (
                "FATAL ERROR in native method: [LWJGL] Thread[#3,Render thread,5,main]: No context is current or a function that is not available in the current context was called. The JVM will abort execution.",
                GraphicsUnavailable,
            ),
            (
                "cpw.mods.modlauncher.api.IncompatibleEnvironmentException: failed to load transformation service",
                LoaderBootstrapFailure,
            ),
        ] {
            assert_class(expected, &[output]);
        }
    }

    #[test]
    fn glfw_api_diagnostics_require_an_uncaught_window_failure_in_either_stream_order() {
        const API: &str = "[LWJGL] GLFW_API_UNAVAILABLE error";
        const FATAL: &str = "<log4j:Message><![CDATA[[java.lang.ThreadGroup:uncaughtException:1052]: java.lang.RuntimeException: Failed to create the GLFW window]]></log4j:Message>";
        let graphics = FailureClass::GraphicsUnavailable;
        for (lines, stop_requested) in [([API, FATAL], false), ([FATAL, API], true)] {
            let mut evidence = LaunchEvidence::default();
            evidence.observe_line("Setting user: player");
            evidence.observe_failure(FailureClass::LoaderBootstrapFailure);
            for line in lines {
                evidence.observe_line(line);
            }
            let outcome = classify_session_outcome(
                SessionExitFacts {
                    exit_code: Some(1),
                    stop_requested,
                    ..exit_facts()
                },
                &evidence,
            )
            .unwrap();
            assert_eq!(outcome.reason, SessionExitReason::StartupFailed);
            assert_eq!(outcome.failure_class, Some(graphics));
            assert_eq!(
                outcome.summary,
                "The game could not start because OpenGL is unavailable or incompatible."
            );
        }
        for lines in [
            [
                API,
                "<log4j:Message><![CDATA[Failed to create window: ]]></log4j:Message>",
            ],
            [
                FATAL,
                "GLFW_API_UNAVAILABLE error troubleshooting documentation",
            ],
            [
                API,
                "<log4j:Message><![CDATA[[java.lang.ThreadGroup:uncaughtException:unknown]: java.lang.RuntimeException: Failed to create the GLFW window]]></log4j:Message>",
            ],
            [
                API,
                "<log4j:Message><![CDATA[java.lang.RuntimeException: Failed to create the GLFW window]]></log4j:Message>",
            ],
        ] {
            let mut evidence = LaunchEvidence::default();
            for line in lines {
                evidence.observe_line(line);
            }
            assert!(!evidence.failure_classes.contains(&graphics));
        }
    }

    #[test]
    fn startup_failure_text_classifies_only_exact_memory_failures() {
        assert_class(
            FailureClass::OutOfMemory,
            &[
                "Exception in thread \"Render thread\" java.lang.OutOfMemoryError: Java heap space",
                "java.lang.OutOfMemoryError: GC overhead limit exceeded",
                "GC overhead limit exceeded",
                "# There is insufficient memory for the Java Runtime Environment to continue.",
                "# Native memory allocation (malloc) failed to allocate 1048576 bytes. Error detail: AllocateHeap",
                "# Native memory allocation (mmap) failed to map 65536 bytes. Error detail: committing reserved memory.",
                "# Out of Memory Error (allocation.cpp:44)",
            ],
        );
        assert_class(
            FailureClass::Unknown,
            &[
                "[main/INFO] Loading MemoryLeakFix 1.1.5 and ModernFix",
                "[main/INFO] Allocated memory: 4096 MiB",
                "Memory settings saved successfully",
                "Native memory allocation completed",
                "Out of Memory Error is the title of this troubleshooting guide",
                "# Out of Memory Error handling is enabled",
            ],
        );
    }

    #[test]
    fn dependency_and_transformation_text_markers_are_narrow() {
        assert_class(
            FailureClass::MissingDependency,
            &[
                "Caused by: net.minecraftforge.fml.common.MissingModsException: missing mods",
                "cpw.mods.fml.common.MissingModsException: missing mods",
                "Missing or unsupported mandatory dependencies:",
                "- Mod 'Example' requires library 1.0, which is missing!",
                "\t - Mod 'Sodium Extra' (sodium-extra) 0.9.5 requires version 0.20.1 or later of mod 'Fabric Loader' (fabricloader), but only the wrong version is present: 0.19.3!",
                "net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!",
                "<log4j:Throwable><![CDATA[net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!",
                "- Mod 'Sodium' (sodium) 0.8.13 is incompatible with any version before 0.8.7 of mod 'Sodium Extra' (sodium-extra), yet a conflicting version is present: 0.6.0!",
            ],
        );
        assert_class(
            FailureClass::ModTransformationFailure,
            &[
                "Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinApplyError: failed",
                "org.spongepowered.asm.mixin.injection.throwables.InjectionError: failed",
                "Failed to load coremod example.CorePlugin",
                "Error loading coremod example.CorePlugin",
            ],
        );
        assert_class(
            FailureClass::Unknown,
            &[
                "Missing dependency documentation loaded",
                "- Mod 'Example' recommends library 1.0, which is missing!",
                "net.minecraftforge.fml.common.MissingModsExceptionHelper: decoy",
                "[main/INFO] Loading mixin configuration example.mixins.json",
                "org.spongepowered.asm.mixin.transformer.MixinTransformer running",
                "Failed to load coremodel example.Model",
            ],
        );
    }

    #[test]
    fn fusion_is_independent_of_candidate_order_and_ignores_lifecycle_state() {
        let mut candidates = vec![
            FailureClass::Unknown,
            FailureClass::OutOfMemory,
            FailureClass::JvmUnsupportedOption,
            FailureClass::MissingDependency,
            FailureClass::StartupStalled,
        ];
        assert_eq!(
            classify_launch_failure(&candidates, Some(1)),
            Some(FailureClass::JvmUnsupportedOption)
        );
        candidates.reverse();
        assert_eq!(
            classify_launch_failure(&candidates, Some(1)),
            Some(FailureClass::JvmUnsupportedOption)
        );
        assert_eq!(
            classify_launch_failure(&[FailureClass::StartupStalled], Some(1)),
            Some(FailureClass::Unknown)
        );
    }

    #[test]
    fn exit_status_table_distinguishes_clean_and_failed_processes_exactly() {
        let semantic = [FailureClass::JvmUnsupportedOption];
        for (exit_code, classes, expected) in [
            (Some(0), &[][..], None),
            (Some(0), &semantic[..], None),
            (Some(1), &[][..], Some(FailureClass::Unknown)),
            (None, &[][..], Some(FailureClass::Unknown)),
            (
                Some(-1),
                &semantic[..],
                Some(FailureClass::JvmUnsupportedOption),
            ),
        ] {
            assert_eq!(
                classify_launch_failure(classes, exit_code),
                expected,
                "exit code {exit_code:?}"
            );
        }
    }
}
