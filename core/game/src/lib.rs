//! Lives inside the running game and puts the engines where the game did the work itself.

#[cfg(feature = "check")]
mod check;
mod class;
mod jvm;
mod land;
mod names;
mod parts;
mod shape;

use class::Change;
use jni_sys::{JNIEnv, JavaVM, jclass, jint, jobject};
use jvm::{CLASS_FILE, CLASS_READY, Env, Tools};
use land::guests;
use land::sodium;
use names::Names;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the launcher told this library.
pub(crate) struct Game {
    pub tools: Tools,
    pub names: Names,
    /// Compares everything that an engine makes with the original.
    #[cfg(feature = "check")]
    pub checks: Option<Work>,
    /// Lets the faces of a layer come in any order, which some mods change.
    #[cfg(feature = "check")]
    pub any_order: bool,
    /// Measures the original.
    #[cfg(feature = "check")]
    pub own: bool,
    classes: HashMap<String, Taken>,
    /// The mod that changed what an engine stands for.
    guests: [OnceLock<String>; 3],
    /// Where the classes of Sodium are, if it builds the land.
    pub sodium: OnceLock<&'static str>,
    /// How many of the classes are still to come.
    left: AtomicUsize,
}

#[derive(Default)]
struct Taken {
    changes: Vec<Change>,
    natives: Vec<Native>,
    /// The methods that only the game may have written, and what the engine does there.
    stands: Option<(Work, Methods)>,
}

/// What an engine does instead of the game.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Work {
    /// Builds what the player sees of a section.
    Land,
    /// Knows where the light lies. If a mod keeps it in its own way, the land asks for it.
    Light,
    /// Makes the shape of new land.
    Shape,
}

/// The methods of one class of the game by their names and kinds.
pub(crate) type Methods = Vec<(String, String)>;

/// A class, what changes in it and the code for that.
pub(crate) type Changed = (Cow<'static, str>, Change, Option<Native>);

impl Game {
    /// The mod that does this work in its own way.
    pub fn guest(&self, work: Work) -> Option<&String> {
        self.guests[work as usize].get()
    }
}

pub(crate) struct Native {
    pub name: String,
    pub kind: String,
    pub code: *mut c_void,
}
// Addresses of functions of this library.
unsafe impl Send for Native {}
unsafe impl Sync for Native {}

static GAME: OnceLock<Game> = OnceLock::new();

pub(crate) fn game() -> &'static Game {
    GAME.get().expect("the library was started by the machine")
}

pub(crate) fn say(text: &str) {
    println!("AXIAL {text}");
}

/// The machine calls this before it loads anything. The options are a file with the names of the
/// game.
///
/// # Safety
/// Only the machine calls it, with what its specification says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Agent_OnLoad(
    vm: *mut JavaVM,
    options: *const c_char,
    _: *mut c_void,
) -> jint {
    if options.is_null() {
        return 0;
    }
    // SAFETY: the options end with a zero.
    let options = unsafe { CStr::from_ptr(options) }.to_string_lossy();
    let mut options = options.split(',');
    let table = options
        .next()
        .and_then(|file| std::fs::read_to_string(file).ok());
    let (Some(table), Some(tools)) = (table, Tools::new(vm)) else {
        // Without names the game keeps its own code.
        say("no names");
        return 0;
    };
    let names = Names::read(&table);
    #[cfg(feature = "check")]
    let options: Vec<&str> = options.collect();
    let mut classes: HashMap<String, Taken> = HashMap::new();
    for (class, change, native) in land::changes(&names)
        .into_iter()
        .chain(shape::changes(&names))
    {
        // A class of a mod has its own name.
        let called = names.class(&class);
        let Some(called) = called.or_else(|| class.contains('/').then(|| class.into_owned()))
        else {
            continue;
        };
        let taken = classes.entry(called).or_default();
        taken.changes.push(change);
        taken.natives.extend(native);
    }
    if !classes.is_empty() {
        for (class, work, methods) in guests::stands(&names) {
            classes.entry(class).or_default().stands = Some((work, methods));
        }
    }
    #[cfg(feature = "check")]
    let frames = options
        .iter()
        .find_map(|option| option.strip_prefix("frames="));
    #[cfg(feature = "check")]
    if let Some(path) = frames {
        check::watch_frames(path, &names, &mut classes);
    }
    let left = classes.len()
        - sodium::HOMES
            .map(|home| of_sodium(&classes, home))
            .iter()
            .sum::<usize>();
    let game = Game {
        tools,
        names,
        #[cfg(feature = "check")]
        checks: match options {
            _ if options.contains(&"check") => Some(Work::Land),
            _ if options.contains(&"check-shape") => Some(Work::Shape),
            _ => None,
        },
        #[cfg(feature = "check")]
        any_order: options.contains(&"any-order"),
        #[cfg(feature = "check")]
        own: options.contains(&"own"),
        classes,
        guests: Default::default(),
        sodium: OnceLock::new(),
        left: AtomicUsize::new(left),
    };
    if GAME.set(game).is_ok() && !game_is_empty() && tools.watch(on_class_file, on_class_ready) {
        tools.tell(CLASS_FILE, true);
        tools.tell(CLASS_READY, true);
    }
    0
}

/// How many of them belong to the Sodium that has its classes here.
fn of_sodium(classes: &HashMap<String, Taken>, home: &str) -> usize {
    classes.keys().filter(|name| name.starts_with(home)).count()
}

fn game_is_empty() -> bool {
    game().classes.is_empty()
}

unsafe extern "system" fn on_class_file(
    _: *mut c_void,
    _: *mut JNIEnv,
    _: jclass,
    _: jobject,
    name: *const c_char,
    _: jobject,
    length: jint,
    bytes: *const u8,
    new_length: *mut jint,
    new_bytes: *mut *mut u8,
) {
    if name.is_null() {
        return;
    }
    // SAFETY: the machine gives a name that ends with a zero and as many bytes as it says.
    let (name, bytes) = unsafe {
        (
            CStr::from_ptr(name).to_str().unwrap_or_default(),
            std::slice::from_raw_parts(bytes, length as usize),
        )
    };
    let game = game();
    let home = sodium::HOMES
        .into_iter()
        .find(|home| name.starts_with(home));
    if let Some(home) = home
        && game.sodium.set(home).is_ok()
    {
        // Its classes come too.
        let more = of_sodium(&game.classes, home);
        game.left.fetch_add(more, Ordering::Relaxed);
    }
    let Some(taken) = game.classes.get(name) else {
        return;
    };
    if let Some((work, methods)) = &taken.stands
        && game.guest(*work).is_none()
    {
        let known = guests::known(&game.names);
        let guests = class::guests(bytes, methods, &known);
        if let Some(guest) = guests.and_then(|guests| guests.into_iter().next()) {
            say(&format!(
                "{work:?} is left to the game: {guest} changes {name}"
            ));
            let _ = game.guests[*work as usize].set(guest);
        }
    }
    if taken.changes.is_empty() {
        return;
    }
    let Some(changed) = class::change(bytes, &taken.changes) else {
        say(&format!("{name} doesn't fit"));
        return;
    };
    if let Some(memory) = game.tools.bytes(&changed) {
        // SAFETY: both places are there for the answer, and the machine frees the memory.
        unsafe {
            *new_length = changed.len() as jint;
            *new_bytes = memory;
        }
    }
}

unsafe extern "system" fn on_class_ready(
    _: *mut c_void,
    env: *mut JNIEnv,
    _: jobject,
    class: jclass,
) {
    let game = game();
    let Some(signature) = game.tools.signature(class) else {
        return;
    };
    let name = signature.trim_start_matches('L').trim_end_matches(';');
    let Some(taken) = game.classes.get(name) else {
        return;
    };
    let env = Env(env);
    for native in &taken.natives {
        if let Err(why) = env.register(class, &native.name, &native.kind, native.code) {
            say(&format!("{name}: {}", why.0));
        }
    }
    if game.left.fetch_sub(1, Ordering::Relaxed) == 1 {
        // Nothing else is to be changed, so classes load as fast as ever.
        game.tools.tell(CLASS_FILE, false);
        game.tools.tell(CLASS_READY, false);
    }
}
