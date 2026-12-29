//! Session-local bounded output ingestion. Raw bytes never enter history or public events.

use std::{borrow::Cow, collections::VecDeque, sync::LazyLock};

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::outcome::{GlCheck, LaunchEvidence};

pub const MAX_RAW_LINE_BYTES: usize = 16 * 1024;
pub const MAX_LOG_LINE_CHARS: usize = 1_000;
pub const MAX_LOG_ENTRIES: usize = 2_000;
pub const MAX_LOG_HISTORY_BYTES: usize = 512 * 1024;
pub const MAX_OUTPUT_CHUNK_BYTES: usize = 8 * 1024;
pub const REDACTED_LINE: &str = "[Private launch output redacted]";
pub const OVERSIZED_LINE: &str = "[Oversized launch output omitted]";

/// Stands for a part of a line that nobody else may read.
const HIDDEN: &str = "***";
/// Only a line that prints how the game was started has these.
const COMMAND: [&str; 3] = ["--accessToken", " -cp ", " -classpath "];

/// A sign-in that an address has before its host.
static LOGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://[^/\s@]+@").unwrap());

/// What follows a word for a sign-in, a web token, or a long run of letters and digits.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(\bbearer\s+|\bsession id is\s+",
        r"|(?:token|secret|password|passwd|authorization|credentials?|session_?id)[\x22']?\s*[:=]\s*)",
        r"(?:(?:bearer|basic)\s+)?(?:\x22[^\x22]*\x22|'[^']*'|[^\s,;&)\]}]+)",
        r"|\beyJ[\w-]+(?:\.[\w-]+)+|([\w-]{48,})",
    ))
    .unwrap()
});

/// The player's own folder in every way that a game prints it, or the one of somebody else.
static HOME: LazyLock<Regex> = LazyLock::new(|| {
    let home = dirs::home_dir().unwrap_or_default();
    let home = home.to_string_lossy();
    let parts = home.split(['/', '\\']).filter(|part| !part.is_empty());
    let parts: Vec<_> = parts
        .map(|part| regex::escape(part).replace(' ', "(?: |%20)"))
        .collect();
    let own = match parts.join(r"[\\/]+") {
        own if own.is_empty() => String::new(),
        own if cfg!(windows) => format!(r"[\\/]*{own}|"),
        own => format!(r"[\\/]+{own}|"),
    };
    let other = r"(?:[\\/]*\b[a-z]:)?[\\/]+(?:users|home)[\\/]+[^\\/\s\x22':;,)\]]+";
    Regex::new(&format!("(?i){own}{other}")).unwrap()
});

static EVENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*<log4j:Event .*timestamp="(\d+)" level="(\w+)" thread="([^"]*)">\s*$"#)
        .unwrap()
});
static EVENT_PART: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*<log4j:(?:Message|Throwable)><!\[CDATA\[|\]\]></log4j:(?:Message|Throwable)>\s*$|^\s*</log4j:Event>\s*$",
    )
    .unwrap()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct LogEntry {
    pub sequence: u64,
    pub source: LogStream,
    pub text: String,
    pub truncated: bool,
}

/// No Debug/Serialize implementation: exact credentials remain private to the session.
pub struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    pub fn new(secrets: Vec<String>) -> Self {
        Self {
            secrets: secrets
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect(),
        }
    }

    pub fn contains_secret(&self, value: &str) -> bool {
        self.secrets.iter().any(|secret| value.contains(secret))
    }

    /// Hides what is private in a complete line, before anything is cut off.
    pub fn redact_line(&self, value: &str) -> String {
        if value.len() > MAX_RAW_LINE_BYTES {
            return OVERSIZED_LINE.to_owned();
        }
        if value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\t'))
            || COMMAND.iter().any(|part| value.contains(part))
        {
            return REDACTED_LINE.to_owned();
        }
        let mut value = Cow::Borrowed(value);
        for secret in &self.secrets {
            if value.contains(secret) {
                value = value.replace(secret, HIDDEN).into();
            }
        }
        let value = LOGIN.replace_all(&value, "://***@");
        let value = TOKEN.replace_all(&value, |found: &Captures| {
            let before = found.get(1).map_or("", |word| word.as_str());
            match found.get(2).map(|run| run.as_str()) {
                Some(name) if !name.contains(|c: char| c.is_ascii_digit()) => name.to_owned(),
                _ => format!("{before}{HIDDEN}"),
            }
        });
        HOME.replace_all(&value, "~")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(MAX_LOG_LINE_CHARS)
            .collect()
    }
}

#[derive(Default)]
struct PendingLine {
    bytes: Vec<u8>,
    gl_check: GlCheck,
    /// When and where the event happened whose text comes next.
    event: String,
    discarding: bool,
    finished: bool,
}

impl PendingLine {
    /// Newer games print each event as XML. It is shown the way they write it into their own
    /// log, and lines that hold nothing else are left out.
    fn plain(&mut self, line: &str) -> Option<String> {
        if let Some(found) = EVENT.captures(line) {
            let time = found[1].parse().ok().and_then(crate::timestamp::clock)?;
            self.event = format!("[{time}] [{}/{}]: ", &found[3], &found[2]);
            return None;
        }
        let text = EVENT_PART.replace_all(line, "");
        (!text.is_empty()).then(|| std::mem::take(&mut self.event) + &text)
    }
}

/// Create one collector per accepted session incarnation. The session actor fences
/// reader events before calling it, and never reuses a collector for a later attempt.
pub struct LogCollector {
    redactor: Redactor,
    stdout: PendingLine,
    stderr: PendingLine,
    history: VecDeque<LogEntry>,
    history_bytes: usize,
    next_sequence: u64,
    dropped_entries: u64,
    evidence: LaunchEvidence,
}

impl LogCollector {
    pub fn new(secrets: Vec<String>) -> Self {
        Self::for_version(secrets, "")
    }

    pub(super) fn for_version(secrets: Vec<String>, version: &str) -> Self {
        Self {
            redactor: Redactor::new(secrets),
            stdout: PendingLine {
                gl_check: GlCheck::for_version(version),
                ..Default::default()
            },
            stderr: PendingLine::default(),
            history: VecDeque::new(),
            history_bytes: 0,
            next_sequence: 1,
            dropped_entries: 0,
            evidence: LaunchEvidence::default(),
        }
    }

    /// The process reader supplies fixed, bounded chunks. Oversized caller input is
    /// discarded in full and produces one marker, preventing unbounded return vectors.
    pub fn push(&mut self, stream: LogStream, bytes: &[u8]) -> Vec<LogEntry> {
        if self.pending(stream).finished {
            return Vec::new();
        }
        if bytes.len() > MAX_OUTPUT_CHUNK_BYTES {
            let pending = self.pending(stream);
            pending.bytes.clear();
            pending.gl_check.observe("");
            pending.discarding = !bytes.ends_with(b"\n");
            return vec![self.publish(stream, OVERSIZED_LINE.to_owned(), true)];
        }
        let mut emitted = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if let Some(entry) = self.complete_line(stream) {
                    emitted.push(entry);
                }
                continue;
            }
            let pending = self.pending(stream);
            if pending.discarding {
                continue;
            }
            if pending.bytes.len() == MAX_RAW_LINE_BYTES {
                let prefix = std::mem::take(&mut pending.bytes);
                pending.gl_check.observe("");
                pending.discarding = true;
                if let Ok(text) = std::str::from_utf8(&prefix) {
                    self.evidence.observe_line(text);
                }
                emitted.push(self.publish(stream, OVERSIZED_LINE.to_owned(), true));
            } else {
                pending.bytes.push(byte);
            }
        }
        emitted
    }

    /// Flush only after actual EOF. Calling this on a read error would manufacture
    /// complete output drainage; the session owner instead retains unresolved state.
    pub fn finish_stream(&mut self, stream: LogStream) -> Vec<LogEntry> {
        if self.pending(stream).finished {
            return Vec::new();
        }
        let entry = self.complete_line(stream);
        self.pending(stream).finished = true;
        entry.into_iter().collect()
    }

    pub fn outputs_drained(&self) -> bool {
        self.stdout.finished && self.stderr.finished
    }

    /// Drop credentials after both streams have reached EOF. Until then late
    /// output still needs the complete session redaction context.
    pub fn clear_secrets(&mut self) -> bool {
        if !self.outputs_drained() {
            return false;
        }
        self.redactor.secrets.clear();
        true
    }

    pub fn entries(&self) -> Vec<LogEntry> {
        self.history.iter().cloned().collect()
    }

    pub(super) fn has_entries(&self) -> bool {
        !self.history.is_empty() || self.dropped_entries != 0
    }

    pub fn evidence(&self) -> &LaunchEvidence {
        &self.evidence
    }

    pub fn dropped_entries(&self) -> u64 {
        self.dropped_entries
    }

    fn pending(&mut self, stream: LogStream) -> &mut PendingLine {
        match stream {
            LogStream::Stdout => &mut self.stdout,
            LogStream::Stderr => &mut self.stderr,
        }
    }

    fn complete_line(&mut self, stream: LogStream) -> Option<LogEntry> {
        let pending = self.pending(stream);
        if pending.discarding {
            pending.discarding = false;
            pending.bytes.clear();
            return None;
        }
        if pending.bytes.is_empty() {
            return None;
        }
        let bytes = std::mem::take(&mut pending.bytes);
        let line = std::str::from_utf8(&bytes);
        let gl_failed = pending
            .gl_check
            .observe(line.unwrap_or_default().trim_end());
        if gl_failed {
            self.evidence
                .observe_failure(super::outcome::FailureClass::GraphicsUnavailable);
        }
        let Ok(line) = line else {
            return Some(self.publish(stream, REDACTED_LINE.to_owned(), false));
        };
        self.evidence.observe_line(line);
        let line = self.pending(stream).plain(line)?;
        let text = self.redactor.redact_line(&line);
        let truncated = line.chars().count() > MAX_LOG_LINE_CHARS;
        Some(self.publish(stream, text, truncated))
    }

    fn publish(&mut self, source: LogStream, text: String, truncated: bool) -> LogEntry {
        let entry = LogEntry {
            sequence: self.next_sequence,
            source,
            text,
            truncated,
        };
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .expect("launch log sequence exhausted");
        self.history_bytes += entry.text.len();
        self.history.push_back(entry.clone());
        while self.history.len() > MAX_LOG_ENTRIES || self.history_bytes > MAX_LOG_HISTORY_BYTES {
            if let Some(removed) = self.history.pop_front() {
                self.history_bytes -= removed.text.len();
                self.dropped_entries += 1;
            }
        }
        entry
    }
}

#[cfg(test)]
mod tests {
    use super::super::outcome::FailureClass;
    use super::*;

    #[test]
    fn credentials_crossing_every_chunk_boundary_are_never_published() {
        let raw = b"Before synthetic-value-12345 after\n";
        for split in 0..raw.len() {
            let mut collector = LogCollector::new(vec!["synthetic-value-12345".into()]);
            assert!(collector.push(LogStream::Stdout, &raw[..split]).is_empty());
            let events = collector.push(LogStream::Stdout, &raw[split..]);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].text, "Before *** after");
            assert!(
                !serde_json::to_string(&collector.entries())
                    .unwrap()
                    .contains("synthetic-value")
            );
        }
    }

    #[test]
    fn privacy_checks_precede_display_truncation() {
        let mut collector = LogCollector::new(Vec::new());
        let line = format!("{} accessToken=credential\n", "visible ".repeat(123));
        let events = collector.push(LogStream::Stderr, line.as_bytes());
        assert!(events[0].text.ends_with("accessToken=***"));
        assert!(events[0].truncated);
    }

    #[test]
    fn oversized_non_newline_output_is_bounded_and_recovers_at_the_next_line() {
        let mut collector = LogCollector::new(Vec::new());
        let mut events = Vec::new();
        for _ in 0..256 {
            events.extend(collector.push(LogStream::Stdout, &[b'x'; MAX_OUTPUT_CHUNK_BYTES]));
            assert!(collector.stdout.bytes.len() <= MAX_RAW_LINE_BYTES);
        }
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].text, OVERSIZED_LINE);
        let events = collector.push(LogStream::Stdout, b"\nordinary game output\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].text, "ordinary game output");
    }

    #[test]
    fn stream_eof_is_independent_and_a_closed_stream_cannot_accept_late_output() {
        let mut collector = LogCollector::new(Vec::new());
        collector.push(LogStream::Stdout, b"stdout tail");
        collector.push(LogStream::Stderr, b"stderr tail");
        assert_eq!(
            collector.finish_stream(LogStream::Stdout)[0].text,
            "stdout tail"
        );
        assert!(!collector.outputs_drained());
        assert!(
            collector
                .push(LogStream::Stdout, b"stale attempt\n")
                .is_empty()
        );
        assert_eq!(
            collector.finish_stream(LogStream::Stderr)[0].text,
            "stderr tail"
        );
        assert!(collector.outputs_drained());
        assert!(collector.finish_stream(LogStream::Stderr).is_empty());
    }

    #[test]
    fn logs_retain_classification_when_sensitive_output_is_hidden() {
        let mut collector = LogCollector::new(Vec::new());
        let events = collector.push(
            LogStream::Stderr,
            b"java.lang.NoClassDefFoundError in /home/alice/game\n",
        );
        assert_eq!(events[0].text, "java.lang.NoClassDefFoundError in ~/game");
        assert_eq!(
            collector.evidence().failure_classes,
            vec![FailureClass::ClasspathModuleConflict]
        );
        let events = collector.push(
            LogStream::Stdout,
            b"[Render thread/INFO]: LWJGL Version: 3.3.3\n",
        );
        assert!(collector.evidence().boot_observed);
        assert!(events[0].text.contains("LWJGL"));
    }

    #[test]
    fn a_line_loses_only_what_is_private() {
        let redactor = Redactor::new(Vec::new());
        for kept in [
            "\\-- mixinextras 0.5.5",
            "at net.minecraft.class_310.method_1514(client-1.21.1.jar:0.20.1)",
            "Loaded https://api.modrinth.com/v2/project/sodium and sounds.json",
            "JVM flags: -Xmx4G -XX:+UseG1GC --add-opens java.base/java.lang=ALL-UNNAMED",
            "InvalidTokenException in net.fabricmc.loader.impl.launch.knot.KnotClassDelegate",
        ] {
            assert_eq!(redactor.redact_line(kept), kept);
        }
        for (raw, shown) in [
            ("Session ID is token:0123:abcd)", "Session ID is ***)"),
            (
                "{\"accessToken\": \"a b\", \"id\": 1}",
                "{\"accessToken\": ***, \"id\": 1}",
            ),
            ("Authorization: Bearer abc.def x", "Authorization: *** x"),
            ("sent eyJhbGciOiJI.eyJzdWIi.c2ln.", "sent ***."),
            (
                "https://me:word@host/a?token=1&b=2",
                "https://***@host/a?token=***&b=2",
            ),
            (
                "jar:file:/C:/Users/ann/mods/a.jar!/",
                "jar:file:~/mods/a.jar!/",
            ),
            (r"C:\Users\ANN~1\AppData\Local", r"~\AppData\Local"),
            ("in '/home/ann', done", "in '~', done"),
            ("args [--username, Ann, --accessToken, x]", REDACTED_LINE),
        ] {
            assert_eq!(redactor.redact_line(raw), shown);
            assert_eq!(redactor.redact_line(shown), shown);
        }
        let own = dirs::home_dir().unwrap().join("Saved Games");
        assert!(
            redactor
                .redact_line(&own.to_string_lossy())
                .starts_with('~')
        );
    }

    #[test]
    fn an_event_reads_like_a_line_of_the_games_own_log() {
        let mut collector = LogCollector::new(Vec::new());
        let events = collector.push(
            LogStream::Stdout,
            b"  <log4j:Event logger=\"a.B\" timestamp=\"1798337953649\" level=\"WARN\" thread=\"Render thread\">\n\
              \x20   <log4j:Message><![CDATA[Two\nlines]]></log4j:Message>\n\
              \x20   <log4j:Throwable><![CDATA[java.lang.Error: x\n\tat a.B.c(B.java:1)\n]]></log4j:Throwable>\n\
              \x20 </log4j:Event>\nplain\n",
        );
        let shown: Vec<_> = events.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(shown[0][9..], *"] [Render thread/WARN]: Two");
        let rest = ["lines", "java.lang.Error: x", "at a.B.c(B.java:1)", "plain"];
        assert_eq!(shown[1..], rest);
    }

    #[test]
    fn invalid_utf8_and_terminal_controls_are_not_partially_exposed() {
        let mut collector = LogCollector::new(Vec::new());
        assert_eq!(
            collector.push(LogStream::Stdout, b"private\xffvalue\n")[0].text,
            REDACTED_LINE
        );
        assert_eq!(
            collector.push(LogStream::Stdout, b"\x1b[31mprivate\n")[0].text,
            REDACTED_LINE
        );
        assert_eq!(
            collector.push(LogStream::Stdout, b"ordinary\r\n")[0].text,
            "ordinary"
        );
    }

    #[test]
    fn history_is_bounded_and_sequence_cursors_expose_eviction() {
        let mut collector = LogCollector::new(Vec::new());
        for _ in 0..(MAX_LOG_ENTRIES + 10) {
            collector.push(LogStream::Stdout, b"hello\n");
        }
        assert_eq!(collector.entries().len(), MAX_LOG_ENTRIES);
        assert_eq!(collector.entries()[0].sequence, 11);
        assert_eq!(collector.dropped_entries(), 10);
        let line = format!("{}\n", "text ".repeat(200));
        for _ in 0..MAX_LOG_ENTRIES {
            collector.push(LogStream::Stderr, line.as_bytes());
        }
        assert!(
            collector
                .entries()
                .iter()
                .map(|entry| entry.text.len())
                .sum::<usize>()
                <= MAX_LOG_HISTORY_BYTES
        );
    }
}
