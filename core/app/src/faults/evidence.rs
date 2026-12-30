//! Reads what a failed game left behind and says which mods it names, and how
//! clearly. It is text from mods, so nothing in it is trusted or run.

use super::pack::Pack;
use crate::launch::bench::Stage;
use regex::Regex;
use std::sync::LazyLock;

/// The texts of one failed start. Any of them can be empty.
#[derive(Debug, Default)]
pub(super) struct Left {
    /// The game's own log, or what it printed when it wrote none.
    pub(super) log: String,
    /// The crash report of the game or of Java.
    pub(super) report: String,
    /// The calls that ended the game, or that it stood still at.
    pub(super) last: String,
    /// How far it came, if it stood still there.
    pub(super) stuck: Option<Stage>,
}

/// How something names a mod, the clearest first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum How {
    /// The loader refused it or could not load it.
    Loader,
    /// One of its changes to the game could not be applied.
    Mixin,
    /// Its code was running.
    Running,
    /// The report lists it as a suspect.
    Listed,
}

impl How {
    pub(super) fn is_firm(self) -> bool {
        self <= Self::Mixin
    }
}

#[derive(Clone, Debug)]
pub(super) struct Point {
    pub(super) who: usize,
    pub(super) how: How,
    /// The line that names it.
    pub(super) line: String,
}

/// Something that a mod asks for and does not find.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Need {
    pub(super) who: String,
    pub(super) what: String,
    pub(super) range: String,
    /// The version that is there and does not fit.
    pub(super) present: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Needs,
    /// Java itself crashed.
    Native,
    Memory,
    OldJava,
    Error,
}

/// Native code that crashed and that neither the game nor a mod brought along.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Outside {
    pub(super) file: String,
    /// The game was drawing with it.
    pub(super) is_graphics: bool,
}

#[derive(Debug, Default)]
pub(super) struct Reading {
    pub(super) kind: Option<Kind>,
    pub(super) needs: Vec<Need>,
    pub(super) points: Vec<Point>,
    pub(super) outside: Option<Outside>,
    /// Two mods that change the same place, so the first one's change failed.
    pub(super) rivals: Option<(usize, usize)>,
    /// Classes that nobody had, with the mod that asked.
    absent: Vec<(String, Option<usize>)>,
    /// What went wrong, in the words of the game.
    pub(super) headline: String,
    /// Two starts with the same one failed in the same way.
    pub(super) signature: String,
}

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).unwrap());
    };
}

const MAX_LINE: usize = 300;
/// Packages of the game, its loaders and its libraries.
const OWN: [&str; 32] = [
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "net.minecraft.",
    "com.mojang.",
    "net.fabricmc.",
    "org.quiltmc.",
    "net.minecraftforge.",
    "net.neoforged.",
    "cpw.mods.",
    "org.spongepowered.",
    "org.lwjgl.",
    "com.google.",
    "it.unimi.",
    "org.apache.",
    "io.netty.",
    "com.llamalad7.mixinextras",
    "org.objectweb.",
    "oshi.",
    "org.slf4j",
    "kotlin.",
    "scala.",
    "LZMA",
    "ibxm",
    "paulscode",
    "com.electronwill",
    "org.jetbrains.",
    "org.joml.",
    "joptsimple.",
    "com.ibm.icu.",
];

fn is_own(class: &str) -> bool {
    OWN.iter().any(|start| class.starts_with(start))
}

struct Frame {
    class: String,
    method: String,
    module: Option<String>,
    line: String,
}

/// A headline and the calls under it.
struct Trace {
    head: String,
    frames: Vec<Frame>,
}

pattern!(
    FRAME,
    r"^\s*at (?:([\w.\-]+)/)?(?:([\w.\-+]*)@?[^/\s]*/)?/?([\w.$/]+)\.([\w$<>]+)\(([^)]*)\)"
);
pattern!(
    HOOK,
    r"^(?:handler|redirect|wrapOperation|wrapWithCondition|modify\w*|localvar|constant|args|inject)\$[a-z0-9]{3,8}\$([a-z0-9_\-]+)\$"
);

fn traces(text: &str) -> Vec<Trace> {
    let mut out: Vec<Trace> = Vec::new();
    let mut is_open = false;
    let mut before = "";
    for line in text.lines() {
        if let Some(found) = FRAME.captures(line) {
            if !is_open {
                out.push(Trace {
                    head: before.trim().to_owned(),
                    frames: Vec::new(),
                });
                is_open = true;
            }
            let module = [2, 1].into_iter().filter_map(|i| found.get(i));
            let module = module.map(|module| module.as_str()).find(|module| {
                ![
                    "",
                    "knot",
                    "java.base",
                    "TRANSFORMER",
                    "MC-BOOTSTRAP",
                    "app",
                ]
                .contains(module)
            });
            if let Some(trace) = out.last_mut() {
                trace.frames.push(Frame {
                    class: found[3].replace('/', "."),
                    method: found[4].to_owned(),
                    module: module.map(str::to_owned),
                    line: line.trim().to_owned(),
                });
            }
            continue;
        }
        is_open = false;
        if !line.trim().is_empty() && !line.trim_start().starts_with("... ") {
            before = line;
        }
    }
    out
}

pattern!(
    ENTRY,
    r#"^(?:\[[^\]]+\] \[[^\]]*/(ERROR|FATAL|WARN|INFO|DEBUG|TRACE)\]|\s*<log4j:Event [^>]*level="(\w+)")"#
);

/// What the log reports as an error. Every entry can have many lines.
fn errors(log: &str) -> String {
    let mut out = String::new();
    let mut keeps = false;
    for line in log.lines() {
        if let Some(found) = ENTRY.captures(line) {
            let level = found.get(1).or(found.get(2)).map_or("", |m| m.as_str());
            keeps = matches!(level, "ERROR" | "FATAL");
        }
        if keeps {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The first entry that says which mod failed, and the calls under it.
fn first_failed(log: &str) -> Option<String> {
    let found = FAILED.find_iter(log).chain(CAUGHT.find_iter(log));
    let start = found.map(|found| found.start()).min()?;
    let start = log[..start].rfind('\n').map_or(0, |end| end + 1);
    let mut lines = log[start..].lines();
    let head = lines.next();
    let rest = lines.take_while(|line| !ENTRY.is_match(line));
    Some(head.into_iter().chain(rest).collect::<Vec<_>>().join("\n"))
}

pattern!(
    PRINTED,
    r"(?m)^\[[^\]]+\] \[[^\]]*\] \[(?:STDERR/|STDERR)\]: (?:\[[\w.$]+:\w+:\d+\]: ?)?"
);
pattern!(
    ABSENT,
    r"(?:NoClassDefFoundError|ClassNotFoundException): ([\w./$]+)"
);

struct Reader<'a> {
    pack: &'a Pack,
    out: Reading,
}

impl Reader<'_> {
    fn add(&mut self, who: Option<usize>, how: How, line: &str) {
        let Some(who) = who else {
            return;
        };
        let points = &mut self.out.points;
        if points.iter().all(|p| (p.who, p.how) != (who, how)) {
            points.push(Point {
                who,
                how,
                line: line.trim().chars().take(MAX_LINE).collect(),
            });
        }
    }

    fn owner(&self, frame: &Frame) -> Option<usize> {
        if let Some(found) = frame.module.as_deref().and_then(|id| self.pack.by_id(id)) {
            return Some(found);
        }
        if let Some(hook) = HOOK.captures(&frame.method) {
            return self.pack.by_method_id(&hook[1]);
        }
        if is_own(&frame.class) {
            return None;
        }
        self.pack.owner(&frame.class)
    }

    /// The id if the text has one, or else the owner of the Mixin config.
    fn mixer(&self, id: Option<regex::Match>, config: &str) -> Option<usize> {
        match id {
            Some(id) => self.pack.by_id(id.as_str()),
            None => self.pack.by_config(config),
        }
    }
}

pub(super) fn read(left: &Left, pack: &Pack) -> Reading {
    let log = PRINTED.replace_all(&left.log, "").into_owned();
    let report = left.report.as_str();
    let both = format!("{log}\n{report}");
    let mut reader = Reader {
        pack,
        out: Reading::default(),
    };
    for trace in traces(&both) {
        if let Some(found) = ABSENT.captures(&trace.head) {
            let class = found[1].replace('/', ".");
            if !is_own(&class) {
                let who = trace.frames.iter().find_map(|frame| reader.owner(frame));
                reader.out.absent.push((class, who));
            }
        }
    }
    let is_told = reader.needs(&log, report, &both) || reader.native(&both, report);
    if !is_told {
        reader.error(&log, report);
    }
    let is_firm = is_told || reader.out.points.iter().any(|point| point.how.is_firm());
    match left.stuck.filter(|_| !is_firm) {
        // A stuck game survived the errors in its log. Where it waits says more, but that also
        // changes with mods that have nothing to do with it.
        Some(stage) => {
            let survived = std::mem::take(&mut reader.out.points);
            reader.last(&left.last);
            reader.out.points.extend(survived);
            reader.out.signature = format!("stuck at {stage:?}");
        }
        None if reader.out.points.is_empty() && reader.out.outside.is_none() => {
            reader.last(&left.last);
        }
        None => (),
    }
    reader.out
}

pattern!(
    NEED_LISTED,
    r"Mod ID: '([^']+)', Requested by: '([^']+)', Expected range: '([^']+)', Actual version: '([^']+)'"
);
pattern!(
    NEED_COLOURED,
    r"Mod §e([^§]+)§r requires §6([^§]+)§r §o([^§]+)§r\s*§7Currently, §6[^§]+§r§7 is §o(?:§n)?([^\n]+)"
);
pattern!(
    NEED_FABRIC,
    r"Mod '[^\n]*?' \(([\w\-]+)\) \S+ requires ((?:any )?version[^\n]*?|any version) of (?:mod )?(?:'[^\n]*?' \()?([\w\-]+)\)?, (?:which is missing|but only the wrong version is present: ([^\n!]+))"
);
pattern!(
    NEED_OLD,
    r"Mod (\S+) \([^)]*\) requires \[([^\]@]+)@?([^\n\]]*)\]?"
);
pattern!(
    NEED_OLDER,
    r"The mod (\S+) \([^\n]*?\) requires mod(?: version)?s \[([^\n]*?)\] to be available"
);
pattern!(NAMED, r#"[‘'“"]([^'’"”]+)[’'”"] \(([a-z0-9_\-]+)\)"#);
pattern!(QUILT_FILE, r"is loaded from <mods>/(.+\.jar)");

impl Reader<'_> {
    /// The loader refuses before the game starts.
    fn needs(&mut self, log: &str, report: &str, both: &str) -> bool {
        const REFUSED: &str = "Incompatible mods found!";
        let mut needs = Vec::new();
        let mut need = |who: &str, what: &str, range: &str, present: Option<&str>| {
            needs.push(Need {
                who: who.to_owned(),
                what: what.trim().to_owned(),
                range: range.trim().to_owned(),
                present: present.map(|text| text.trim().to_owned()),
            });
        };
        for m in NEED_LISTED.captures_iter(both) {
            let present = Some(&m[4]).filter(|text| !text.contains("MISSING"));
            need(&m[2], &m[1], &m[3], present);
        }
        for m in NEED_COLOURED.captures_iter(both) {
            let present = Some(&m[4]).filter(|text| !text.contains("not installed"));
            need(&m[1], &m[2], &m[3], present);
        }
        for m in NEED_FABRIC.captures_iter(both) {
            let range = m[2].trim_start_matches("version").trim();
            let range = if range.starts_with("any") { "*" } else { range };
            need(&m[1], &m[3], range, m.get(4).map(|m| m.as_str()));
        }
        for m in NEED_OLD.captures_iter(both) {
            need(&m[1], &m[2], &m[3], None);
        }
        for m in NEED_OLDER.captures_iter(both) {
            for part in m[2].split(", ") {
                // A range can hold the same separator.
                if part.starts_with(|c: char| c.is_ascii_alphabetic()) {
                    let (what, range) = part.split_once('@').unwrap_or((part, ""));
                    need(&m[1], what, range, None);
                }
            }
        }
        let mut seen: Vec<Need> = Vec::new();
        for need in needs {
            if seen
                .iter()
                .all(|s| (&s.who, &s.what) != (&need.who, &need.what))
            {
                seen.push(need);
            }
        }
        self.out.needs = seen;
        let is_refused = log.contains(REFUSED)
            || log.contains("Some of your mods are incompatible")
            || report.contains("Quilt Loader: Failed to load");
        if self.out.needs.is_empty() && !is_refused {
            return false;
        }
        self.out.kind = Some(Kind::Needs);
        for need in self.out.needs.clone() {
            let line = format!("{} needs {} {}", need.who, need.what, need.range);
            self.add(self.pack.by_id(&need.who), How::Loader, &line);
        }
        let part = match log.find(REFUSED) {
            Some(start) => prefix(&log[start..], 6000),
            None => report.split("-- Plugin State").next().unwrap_or_default(),
        };
        for line in part.lines() {
            // A mod can also be named because the loader proposes to add it.
            for m in NAMED.captures_iter(line) {
                self.add(self.pack.by_id(&m[2]), How::Loader, line);
            }
            if let Some(m) = QUILT_FILE.captures(line) {
                self.add(self.pack.by_file(&m[1]), How::Loader, line);
            }
        }
        let first = self.out.points.first().map(|point| point.line.clone());
        self.out.headline = first.unwrap_or_else(|| REFUSED.to_owned());
        let points = self.out.points.iter();
        let mut named: Vec<_> = points.map(|point| self.pack.mods[point.who].id()).collect();
        named.sort_unstable();
        self.out.signature = format!("needs {named:?}");
        true
    }
}

pattern!(NATIVE_FRAME, r"# Problematic frame:\n# ([^\n]*)");
pattern!(
    JAVA_FRAME,
    r"^[jJ] +(?:\d+ +)?(?:c[12] +)?([\w.$/]+)\.([\w$<>]+)[(\s]"
);
pattern!(ADDRESS, r"0x\w+|\+\w+");
pattern!(NATIVE_FILE, r"^C +\[(.+)\+0x\w+\]");
// Whoever calls these with a bad address crashes in them.
pattern!(
    BASICS,
    r"(?i)^(?:ntdll|kernel\w+|ucrtbase|msvc\w+|vcruntime\w+|user32|win32u|lib(?:c|m|pthread|stdc\+\+|gcc_s|system_\w+)|ld-[\w\-]+)\."
);
pattern!(
    OF_SYSTEM,
    r"(?i)\s(?:[a-z]:\\(?:windows|program files[^\\]*)\\|/(?:usr|lib\w*|opt|nix|System|Library)/)"
);
pattern!(DRAWS, r"^org\.lwjgl\.(?:opengl|opengles|egl|vulkan|glfw)\.");
// On macOS a game also waits for keys with GLFW, so there the place of the file decides.
pattern!(OF_MACOS, r"/System/Library/|\.dylib$");
pattern!(
    MACOS_DRAWS,
    r"/System/Library/(?:Extensions|(?:Private)?Frameworks/(?:OpenGL|Metal|GPU|IOAccel))"
);

/// The file that crashed, if it belongs to the system or another program.
fn outside(place: &str, text: &str) -> Option<Outside> {
    let calls = text
        .lines()
        .skip_while(|line| !line.starts_with("Native frames:"));
    let file = std::iter::once(place)
        .chain(calls.skip(1))
        .map_while(|line| line.starts_with('C').then(|| NATIVE_FILE.captures(line)))
        .flatten()
        .map(|found| found.extract::<1>().1[0])
        .find(|file| !BASICS.is_match(file))?;
    // Linux lists `libGL.so.0` as the `libGL.so.0.0.0` that it leads to.
    let name = file.find(".so").map_or(file, |end| &file[..end + 3]);
    let listed = text
        .lines()
        .skip_while(|line| !line.starts_with("Dynamic libraries:"));
    let mut places = listed.filter(|line| {
        let file = line.rsplit(['/', '\\']).next();
        file.is_some_and(|file| file.starts_with(name))
    });
    let listed = places.next().filter(|line| OF_SYSTEM.is_match(line))?;
    let can_draw = !OF_MACOS.is_match(listed) || MACOS_DRAWS.is_match(listed);
    let is_graphics = can_draw
        && text
            .lines()
            .filter_map(|line| JAVA_FRAME.captures(line))
            .map(|frame| frame.extract::<2>().1[0])
            .take_while(|class| class.starts_with("org.lwjgl."))
            .any(|class| DRAWS.is_match(class));
    Some(Outside {
        file: file.to_owned(),
        is_graphics,
    })
}

impl Reader<'_> {
    /// Java crashed and wrote its own report.
    fn native(&mut self, both: &str, report: &str) -> bool {
        const FATAL: &str = "A fatal error has been detected by the Java Runtime";
        if !both.contains(FATAL) {
            return false;
        }
        self.out.kind = Some(Kind::Native);
        let text = if report.contains(FATAL) { report } else { both };
        let place = NATIVE_FRAME.captures(text);
        let place = place.map_or(String::new(), |m| m[1].trim().to_owned());
        self.out.outside = outside(&place, text);
        for line in text.lines() {
            if line.starts_with("VM Arguments") || self.out.outside.is_some() {
                break;
            }
            if let Some(m) = JAVA_FRAME.captures(line) {
                let who = self.owner(&Frame {
                    class: m[1].replace('/', "."),
                    method: m[2].to_owned(),
                    module: None,
                    line: String::new(),
                });
                self.add(who, How::Running, line);
            }
        }
        self.out.signature = format!("java {}", ADDRESS.replace_all(&place, ""));
        self.out.headline = place;
        true
    }
}

pattern!(PROVIDED, r"provided by '([^']+)' at");
pattern!(LOADING, r"-- (?:Mod loading issue for: |MOD )(\S+) --");
pattern!(
    FAILED,
    r"dispatch for modid ([\w\-]+)|(?m:^)\s*- [^\n]*?\(([\w\-]+)\) (?:encountered an error|has failed to load)"
);
pattern!(
    CAUGHT,
    r"Caught exception from [^\n(]*\((\S+?)\)|Failed to create mod instance\. ModID: (\S+?),"
);
pattern!(
    INJECTION,
    r"in ([\w.\-]+\.json):\S+(?: from mod (\S+))? failed injection check"
);
pattern!(
    SKIPPED,
    r"conflict\. Skipping (\S+?):\S+(?: from mod (\S+?))?->.*?already \w+ by (\S+?):\S+(?: from mod (\S+?))?->"
);
pattern!(
    APPLY,
    r"(?i)(?:Mixin apply(?: for mod (\S+))? failed|Error (?:applying|loading) mixin|mixin apply failed)[^\n]*?([\w.\-]+\.json)"
);
pattern!(
    DURING,
    r"Mixin \[([^\s:\]]+):\S+?(?: from mod (\S+?))?\] from phase [^\n]*?FAILED during"
);
pattern!(TRANSFORMATION, r"Mixin transformation of (\S+) failed");
pattern!(
    APPLIED_TO,
    r"Mixin apply(?: for mod (\S+))? failed ([^\s:]+):\S+(?: from mod \S+)? -> ([^\s:]+):"
);
pattern!(SUSPECTS, r"Suspected Mods?:([^\n]*(?:\n\t{1,2}\S[^\n]*)*)");
pattern!(LISTED_ID, r"\(([a-z0-9_\-]+)\)");
pattern!(MESSAGE, r"Exception message: ([^\n]+)");
pattern!(HANDLER, r"[$][a-z]{3}[0-9]{3}[$]");
pattern!(
    OFFLINE_NOISE,
    r"Failed to verify authentication|Couldn.t connect to realms|Failed to fetch"
);

impl Reader<'_> {
    /// An error that the loader or the game wrote down.
    fn error(&mut self, log: &str, report: &str) {
        let errors = match log.rfind("Minecraft has crashed!") {
            Some(start) => prefix(&log[start..], 20_000).to_owned(),
            None => suffix(&errors(log), 60_000).to_owned(),
        };
        let is_report = !report.is_empty();
        // Forge goes on after it gave a mod up. What fails later only follows from that.
        let first = (!is_report).then(|| first_failed(log)).flatten();
        let mut part = if is_report { report } else { &errors };
        for end in ["-- System Details --", "-- Last reload --"] {
            part = part.split(end).next().unwrap_or_default();
        }
        self.named(part, log);

        let mut found = traces(
            part.split("A detailed walkthrough")
                .next()
                .unwrap_or_default(),
        );
        let is_loading =
            part.contains("Mod Loading has failed") || part.contains("Mod loading has failed");
        if found.is_empty() || is_loading {
            found = traces(
                part.rsplit("A detailed walkthrough")
                    .next()
                    .unwrap_or_default(),
            );
        }
        found.retain(|trace| !trace.frames.is_empty());
        if !is_report {
            // Without a report the log also holds errors that the game survived.
            found.retain(|trace| !OFFLINE_NOISE.is_match(&trace.head));
        }
        // A failure while the report was written says nothing about the crash.
        found.retain(|trace| {
            !trace.frames.iter().take(3).any(|frame| {
                frame.class.contains("CrashReport") || frame.class.contains("SystemReport")
            })
        });
        let is_cause = |trace: &&Trace| trace.head.starts_with("Caused by");
        let first = first.map(|entry| traces(&entry)).unwrap_or_default();
        let cause = first.iter().rfind(is_cause).or(first.last());
        let cause = cause.or(found.iter().rfind(is_cause)).or(found.last());
        for trace in cause.into_iter().chain(&found) {
            for frame in &trace.frames {
                self.add(self.owner(frame), How::Running, &frame.line);
            }
        }
        for m in SUSPECTS.captures_iter(report) {
            for id in LISTED_ID.captures_iter(&m[1]) {
                let line = m[0].lines().next().unwrap_or_default();
                self.add(self.pack.by_id(&id[1]), How::Listed, line);
            }
        }

        self.out.kind = if part.contains("OutOfMemoryError") {
            Some(Kind::Memory)
        } else if part.contains("UnsupportedClassVersionError") {
            Some(Kind::OldJava)
        } else if part.trim().is_empty() && self.out.points.is_empty() {
            None
        } else {
            Some(Kind::Error)
        };
        let head = cause.map_or_else(
            || part.trim().lines().next().unwrap_or_default(),
            |trace| &trace.head,
        );
        let mut head = head.trim().trim_start_matches("Caused by: ").to_owned();
        if prefix(part, 900).to_lowercase().contains("loading")
            && let Some(m) = MESSAGE.captures(part)
        {
            head = m[1].to_owned();
        }
        let top = cause.and_then(|trace| {
            let is_plain = |frame: &&Frame| {
                !["java.", "jdk.", "sun."]
                    .iter()
                    .any(|start| frame.class.starts_with(start))
            };
            let frame = trace.frames.iter().find(is_plain)?;
            Some(format!("{}.{}", frame.class, frame.method))
        });
        let top = top.unwrap_or_default();
        let firm = self.out.points.iter().find(|point| point.how.is_firm());
        let firm = firm.map_or(String::new(), |point| {
            format!(" in {}", self.pack.mods[point.who].id())
        });
        self.out.signature = format!(
            "{} at {}{firm}",
            prefix(head.split(['(', ':']).next().unwrap_or_default(), 90),
            HANDLER.replace_all(&top, "$"),
        );
        self.out.headline = prefix(&head, MAX_LINE).to_owned();
    }

    /// Nobody is named, so where the game was says the most.
    fn last(&mut self, calls: &str) {
        let traces = traces(calls);
        for frame in traces.iter().flat_map(|trace| &trace.frames) {
            self.add(self.owner(frame), How::Running, &frame.line);
        }
        if let Some(point) = self.out.points.first() {
            self.out.headline = point.line.clone();
            self.out.signature = point.line.clone();
        }
    }

    fn named(&mut self, part: &str, log: &str) {
        for m in PROVIDED
            .captures_iter(part)
            .chain(LOADING.captures_iter(part))
        {
            self.add(self.pack.by_id(&m[1]), How::Loader, &m[0]);
        }
        for m in FAILED.captures_iter(log).chain(CAUGHT.captures_iter(part)) {
            let id = m.get(1).or(m.get(2)).map_or("", |id| id.as_str());
            self.add(self.pack.by_id(id), How::Loader, &m[0]);
        }
        for m in INJECTION.captures_iter(part) {
            self.add(self.mixer(m.get(2), &m[1]), How::Mixin, &m[0]);
            for c in SKIPPED.captures_iter(log).filter(|c| c[1] == m[1]) {
                let rival = self.mixer(c.get(4), &c[3]);
                let both = self.mixer(c.get(2), &c[1]).zip(rival);
                self.out.rivals = self.out.rivals.or(both.filter(|(one, other)| one != other));
            }
        }
        for m in APPLY.captures_iter(part) {
            self.add(self.mixer(m.get(1), &m[2]), How::Mixin, &m[0]);
        }
        for m in DURING.captures_iter(part) {
            self.add(self.mixer(m.get(2), &m[1]), How::Mixin, &m[0]);
        }
        // Some reports only name the class. The log says whose change was going into it.
        for class in TRANSFORMATION.captures_iter(part) {
            for m in APPLIED_TO.captures_iter(log) {
                if m[3] == class[1] {
                    self.add(self.mixer(m.get(1), &m[2]), How::Mixin, &m[0]);
                }
            }
        }
    }
}

/// The first `max` bytes, without cutting a letter.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn suffix(text: &str, max: usize) -> &str {
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

impl Reading {
    /// The mods it names, the clearest first.
    pub(super) fn named(&self) -> Vec<&Point> {
        let mut points: Vec<_> = self.points.iter().collect();
        points.sort_by_key(|point| point.how);
        let mut seen = Vec::new();
        points.retain(|point| !seen.contains(&point.who) && (seen.push(point.who), true).1);
        points
    }

    /// Mods that lack another one without saying so, as (the mod, what it needs).
    /// `there` are the mods of the whole pack that this start had.
    pub(super) fn undeclared(&self, pack: &Pack, there: &[usize]) -> Vec<(Option<usize>, usize)> {
        let classes = self.absent.iter().filter_map(|(class, who)| {
            let carrier = pack.owner(class)?;
            Some((who.map(|who| there[who]), carrier))
        });
        let needs = self
            .needs
            .iter()
            .filter_map(|need| Some((pack.by_id(&need.who), pack.by_id(&need.what)?)));
        classes.chain(needs).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faults::pack::tests::jar;

    fn pack(mods: &[(&str, &str, &str)]) -> Pack {
        let jars = mods.iter().map(|(id, config, package)| {
            let meta = format!(r#"{{"id":"{id}","mixins":["{config}"]}}"#);
            let class = format!("{}/Main.class", package.replace('.', "/"));
            let jar = jar(&[("fabric.mod.json", meta.as_bytes()), (&class, b"")]);
            (format!("{id}.jar"), jar)
        });
        Pack::read("fabric", jars)
    }

    fn first(log: &str, report: &str, pack: &Pack) -> Option<(String, How)> {
        let left = Left {
            log: log.into(),
            report: report.into(),
            ..Left::default()
        };
        let reading = read(&left, pack);
        let point = reading.named().first().map(|point| (point.who, point.how));
        point.map(|(who, how)| (pack.mods[who].id().to_owned(), how))
    }

    #[test]
    fn a_failed_change_names_its_mod_and_not_the_code_around_it() {
        let pack = pack(&[
            ("moonlight", "moonlight-common.mixins.json", "net.moonlight"),
            ("other", "other.mixins.json", "net.other"),
        ]);
        let report = "---- Minecraft Crash Report ----\n\
            Description: Initializing game\n\n\
            java.lang.RuntimeException: Mixin transformation of net.minecraft.Poi failed\n\
            \tat knot//net.other.Main.start(Main.java:3)\n\
            Caused by: org.spongepowered.asm.mixin.injection.throwables.InjectionError: Critical \
            injection failure: Callback method makePoi in moonlight-common.mixins.json:PoiMixin \
            from mod moonlight failed injection check, (0/1) succeeded.\n\
            \tat org.spongepowered.asm.mixin.Info.postInject(Info.java:468)\n";
        assert_eq!(
            first("", report, &pack),
            Some(("moonlight".into(), How::Mixin))
        );
    }

    #[test]
    fn a_running_mod_is_only_a_lead() {
        let pack = pack(&[("culling", "c.mixins.json", "ca.culling")]);
        let report = "Description: Ticking\n\njava.lang.NullPointerException: no\n\
            \tat net.minecraft.class_1.method_2(class_1.java:3)\n\
            \tat ca.culling.Main.tick(Main.java:3)\n";
        assert_eq!(
            first("", report, &pack),
            Some(("culling".into(), How::Running))
        );
    }

    #[test]
    fn a_crash_in_the_graphics_driver_names_no_mod() {
        let pack = pack(&[("hud", "h.mixins.json", "net.hud")]);
        let crash = |file: &str, place: &str| {
            let report = format!(
                "# A fatal error has been detected by the Java Runtime Environment:\n#\n\
                 # Problematic frame:\n# C  [ntdll.dll+0x1b2]\n#\n\
                 Native frames: (J=compiled Java code, C=native code)\n\
                 C  [ntdll.dll+0x1b2]\nC  [{file}+0xcb53f1]\n\
                 j  org.lwjgl.system.JNI.callPV(IIJJ)V+0\n\
                 J 71 c2 org.lwjgl.opengl.GL11C.glDrawElements(IIIJ)V (9 bytes) @ 0x01\n\
                 j  net.minecraft.class_1.method_2()V+4\n\
                 j  net.hud.Main.draw()V+4\n\n\
                 Dynamic libraries:\n0x01 - 0x02 \tC:\\WINDOWS\\SYSTEM32\\ntdll.dll\n\
                 0x03 - 0x04 \t{place}\\{file}\n"
            );
            let left = Left {
                report,
                ..Left::default()
            };
            read(&left, &pack)
        };
        let driver = crash("nvoglv64.dll", "C:\\WINDOWS\\System32\\DriverStore\\nv.inf");
        let outside = Outside {
            file: "nvoglv64.dll".into(),
            is_graphics: true,
        };
        assert_eq!(driver.outside, Some(outside));
        assert!(driver.named().is_empty());
        // One that a mod brought along says nothing against the driver.
        let own = crash("hud.dll", "C:\\Users\\Alex\\AppData\\Local\\Temp\\hud");
        assert_eq!((own.outside.clone(), own.named().len()), (None, 1));
        // Most of macOS doesn't draw.
        let system = "/System/Library/Frameworks/CoreFoundation.framework";
        let system = crash("CoreFoundation", system).outside.unwrap();
        assert!(!system.is_graphics);
    }

    #[test]
    fn what_a_loader_misses_is_read_from_every_wording() {
        let pack = pack(&[
            ("enchdesc", "e.mixins.json", "net.ench"),
            ("sodium", "s.mixins.json", "net.sodium"),
        ]);
        let of = |log: &str| {
            let left = Left {
                log: log.into(),
                ..Left::default()
            };
            let reading = read(&left, &pack);
            assert_eq!(reading.kind, Some(Kind::Needs), "{log}");
            let need = reading.needs[0].clone();
            (need.who, need.what, need.range, need.present)
        };
        assert_eq!(
            of("[20:46:43] [main/ERROR]: Incompatible mods found!\n\
                \t - Mod 'Enchantment Descriptions' (enchdesc) 21.1.8 requires any version of \
                prickle, which is missing!\n"),
            ("enchdesc".into(), "prickle".into(), "*".into(), None)
        );
        assert_eq!(
            of("[20:46:43] [main/ERROR]: Incompatible mods found!\n\
                \t - Mod 'Sodium' (sodium) 0.8.15 requires version 1.8.0 or later of mod \
                'Reese' (reese), but only the wrong version is present: 1.7.2!\n"),
            (
                "sodium".into(),
                "reese".into(),
                "1.8.0 or later".into(),
                Some("1.7.2".into())
            )
        );
        assert_eq!(
            of("Missing or unsupported mandatory dependencies:\n\
                \tMod ID: 'base', Requested by: 'sodium', Expected range: '[2.0,)', Actual \
                version: '[MISSING]'\n"),
            ("sodium".into(), "base".into(), "[2.0,)".into(), None)
        );
    }

    #[test]
    fn a_missing_class_joins_the_mod_that_has_it() {
        let pack = pack(&[
            ("whimsy", "w.mixins.json", "net.whimsy"),
            ("biolith", "b.mixins.json", "com.biolith"),
        ]);
        let left = Left {
            report: "Description: Initializing\n\njava.lang.NoClassDefFoundError: \
                com/biolith/Api\n\tat net.whimsy.Main.init(Main.java:1)\n"
                .into(),
            ..Left::default()
        };
        assert_eq!(
            read(&left, &pack).undeclared(&pack, &[0, 1]),
            [(Some(0), 1)]
        );
    }

    #[test]
    fn the_last_calls_only_count_without_any_other_word() {
        let pack = pack(&[
            ("a", "a.mixins.json", "net.a"),
            ("b", "b.mixins.json", "net.b"),
        ]);
        let mut left = Left {
            last: "main\n\tat java.base/java.lang.System.exit(System.java:1)\n\
                \tat knot//net.a.Main.init(Main.java:3)\n"
                .into(),
            ..Left::default()
        };
        assert_eq!(read(&left, &pack).named()[0].who, 0);
        left.report =
            "Description: Ticking\n\njava.lang.Error: no\n\tat net.b.Main.b(B.java:1)\n".into();
        assert_eq!(read(&left, &pack).named()[0].who, 1);
    }

    #[test]
    fn a_stuck_game_fails_in_the_same_way_wherever_it_waits() {
        let pack = pack(&[
            ("a", "a.mixins.json", "net.a"),
            ("b", "b.mixins.json", "net.b"),
        ]);
        let of = |log: &str, last: &str, stage| {
            let left = Left {
                log: log.into(),
                last: last.into(),
                stuck: Some(stage),
                ..Left::default()
            };
            let reading = read(&left, &pack);
            let named: Vec<_> = reading.named().iter().map(|point| point.who).collect();
            (reading.signature, named)
        };
        let waits = "main\n\tat net.a.Queue.poll(Queue.java:22)\n";
        let survived =
            "[10:19:09] [main/ERROR]: java.lang.Error: no\n\tat net.minecraft.Some.b(B.java:1)\n";
        let of_b = "[10:19:09] [main/ERROR]: java.lang.Error: no\n\tat net.b.Main.b(B.java:1)\n";
        let (with, named) = of("", waits, Stage::Created);
        assert_eq!(named, [0]);
        assert_eq!(of(survived, "", Stage::Created), (with.clone(), vec![]));
        assert_eq!(of(of_b, "", Stage::Created), (with.clone(), vec![1]));
        assert_eq!(of(of_b, waits, Stage::Created), (with.clone(), vec![0, 1]));
        assert_ne!(of("", waits, Stage::Loading).0, with);
        // The log says who it was.
        let refused = "[10:19:09] [main/ERROR]: Failed to create mod instance. ModID: b, class b\n\
            java.lang.Error: no\n\tat net.b.Main.b(B.java:1)\n";
        let (told, named) = of(refused, waits, Stage::Created);
        assert_eq!(named, [1]);
        assert_ne!(told, with);
    }

    #[test]
    fn what_fails_after_a_mod_was_given_up_changes_nothing() {
        let pack = pack(&[
            ("whimsy", "w.mixins.json", "net.whimsy"),
            ("other", "o.mixins.json", "net.other"),
        ]);
        let first = "[10:19:09] [sync-worker/ERROR] [ModContainer/LOADING]: Caught exception during \
            event RegisterEvent@6ba02a3 dispatch for modid whimsy\n\
            java.lang.IllegalStateException: Adding duplicate value\n\
            \tat net.minecraft.Registry.register(Registry.java:123)\n";
        let later = "[10:19:10] [Render thread/ERROR] [Other/]: No holder\n\
            java.lang.IllegalStateException: This registry can't create intrusive holders\n\
            \tat net.other.Main.make(Main.java:3)\n";
        let of = |log: String| {
            let left = Left {
                log,
                ..Left::default()
            };
            let reading = read(&left, &pack);
            (reading.signature.clone(), reading.named()[0].who)
        };
        assert_eq!(of(first.into()), of(format!("{first}{later}")));
        assert_eq!(of(first.into()).1, 0);
    }

    #[test]
    fn nothing_clear_names_nobody() {
        let pack = pack(&[("a", "a.mixins.json", "net.a")]);
        assert_eq!(
            first(
                "[20:46:43] [main/INFO]: Loading 3 mods:\n\t- a 1.0\n",
                "",
                &pack
            ),
            None
        );
    }
}
