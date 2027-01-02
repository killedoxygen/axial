//! Classes, methods and fields of the running game by the names that the engine knows.

use crate::class::stand_in;
use crate::game;
use crate::jvm::{Done, Env, Failed, Field, Kept, Method, failed};
use crate::names::{Member, Names, form};
use jni_sys::{jclass, jobject, jvalue};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{BuildHasherDefault, Hasher};
use std::ptr::null_mut;
use std::sync::RwLock;

/// What one thread looked up before, by the address of its name in this library.
#[derive(Default)]
struct Parts {
    there: Table<bool>,
    classes: Table<Class>,
    methods: Table<Method>,
    fields: Table<Field>,
}

/// A class of the game, which stays as long as the game does.
#[derive(Clone, Copy)]
struct Class(jclass);

/// A name and a second thing that tells apart what has the same name.
type Key = (usize, usize);
type Table<T> = RefCell<HashMap<Key, T, BuildHasherDefault<Mix>>>;

/// Addresses differ enough, so that one multiplication is all they need.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&byte| self.write_usize(byte.into()));
    }
    fn write_usize(&mut self, part: usize) {
        self.0 = (self.0.rotate_left(5) ^ part as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

thread_local! {
    static PARTS: Parts = Parts::default();
}

/// What is known by this name, or what `find` says about it.
#[inline]
fn known<T: Copy>(
    table: fn(&Parts) -> &Table<T>,
    name: &'static str,
    more: usize,
    find: impl FnOnce() -> Done<T>,
) -> Done<T> {
    let key = (name.as_ptr() as usize, name.len() | more << 16);
    if let Some(found) = PARTS.with(|parts| table(parts).borrow().get(&key).copied()) {
        return Ok(found);
    }
    let found = find()?;
    PARTS.with(|parts| table(parts).borrow_mut().insert(key, found));
    Ok(found)
}

/// The game while one of its threads waits for us.
#[derive(Clone, Copy)]
pub struct Now {
    pub env: Env,
    pub names: &'static Names,
}

impl Now {
    pub fn new(env: Env) -> Self {
        Self {
            env,
            names: &game().names,
        }
    }

    /// Whether it is one of the games before 1.14.
    pub fn old(self) -> bool {
        self.has("RenderGlobal")
    }

    /// Whether the game has this class or member.
    pub fn has(self, name: &'static str) -> bool {
        known(|parts| &parts.there, name, 0, || Ok(self.names.has(name))).unwrap_or(false)
    }

    /// Whether the game has a method of this name that takes so many things.
    pub fn takes(self, name: &'static str, count: usize) -> bool {
        let find = || Ok(self.names.method_of(name, count).is_some());
        known(|parts| &parts.there, name, count + 1, find).unwrap_or(false)
    }

    pub fn class(self, name: &'static str) -> Done<jclass> {
        let class = known(
            |parts| &parts.classes,
            name,
            0,
            || {
                let called = self.names.class(name);
                // What the table doesn't have is no part of the game and has its own name.
                let called = called.map_or_else(|| crate::land::sodium::called(name), Cow::Owned);
                let class = self.env.class(&called)?;
                Ok(Class(self.env.keep(class).0))
            },
        );
        class.map(|class| class.0)
    }

    /// Whether an object is of a class that this game may not have.
    pub fn is(self, object: jobject, class: &'static str) -> Done<bool> {
        Ok(self.has(class) && self.env.is(object, self.class(class)?))
    }

    /// Whether an object is of exactly this class.
    pub fn exactly(self, object: jobject, class: &'static str) -> Done<bool> {
        if object.is_null() || !self.has(class) {
            return Ok(false);
        }
        let own = self.env.class_of(object);
        let same = self.env.same(own, self.class(class)?);
        self.env.drop(own);
        Ok(same)
    }

    /// A method by its class, its name and how much it takes. Where two are alike, their types
    /// stand behind the name.
    pub fn method(self, name: &'static str, takes: usize) -> Done<Method> {
        known(
            |parts| &parts.methods,
            name,
            takes,
            || {
                let (plain, types) = match name.split_once('(') {
                    Some((plain, types)) => (plain, Some(types.trim_end_matches(')'))),
                    None => (name, None),
                };
                let found: Option<&Member> = match types {
                    Some(types) => {
                        let types: Vec<&str> = types.split(',').filter(|t| !t.is_empty()).collect();
                        self.names.method(plain, &types)
                    }
                    None => self.names.method_of(plain, takes),
                };
                let missing = || Failed(format!("no {name} with {takes}"));
                let class = self.class(owner(plain))?;
                let (name_there, form) = match found {
                    Some(found) => (found.name.clone(), found.form()),
                    // A class of a mod says itself which methods it has.
                    None if plain.contains('/') => {
                        let own = plain.rsplit('.').next().unwrap_or(plain);
                        let first = types.map(|types| format!("/{types};"));
                        let fits = |called: &str, form: &str| {
                            let first = first.as_ref().is_none_or(|first| form.contains(first));
                            called == own && first && many(form) == takes
                        };
                        game().tools.method(class, &fits).ok_or_else(missing)?
                    }
                    None => return Err(missing()),
                };
                let method = self.env.method(class, &name_there, &form);
                method.map_err(|why| Failed(format!("{name}: {}", why.0)))
            },
        )
    }

    pub fn field(self, name: &'static str) -> Done<Field> {
        known(
            |parts| &parts.fields,
            name,
            0,
            || {
                let class = self.class(owner(name))?;
                let called = match self.names.field(name) {
                    Some(member) => &member.name,
                    None if name.contains('/') => name.rsplit('.').next().unwrap_or(name),
                    None => return failed(format!("no {name}")),
                };
                game().tools.field(self.env, class, called)
            },
        )
    }

    /// The object that an inner one belongs to, whose field has no name of its own.
    pub fn outer(self, inner: jobject, name: &'static str, class: &'static str) -> Done<jobject> {
        let field = known(
            |parts| &parts.fields,
            name,
            1,
            || {
                let own = self.class(name)?;
                let kind = self.names.class(class).unwrap_or_default();
                game().tools.field_of(self.env, own, &form(&kind))
            },
        )?;
        self.env.get(inner, field)
    }

    /// Makes an object with the constructor that takes these things, in the names of the table.
    pub fn make(self, class: &'static str, takes: &'static str, args: &[jvalue]) -> Done<jobject> {
        let owner = self.class(class)?;
        let how = known(
            |parts| &parts.methods,
            class,
            args.len(),
            || {
                let kinds = takes.split(',').filter(|t| !t.is_empty());
                let kinds = kinds.map(|kind| form(&self.names.class(kind).unwrap_or(kind.into())));
                let kinds = kinds.collect::<String>();
                self.env.method(owner, "<init>", &format!("({kinds})V"))
            },
        )?;
        self.env.create(owner, how, args)
    }

    /// An object that stands for a land and hands the questions to our own code: their names, how
    /// much they take and who answers. Any object of the game tells where its classes come from.
    pub fn stand_in(
        self,
        name: &str,
        land: &'static str,
        questions: &[(&'static str, usize, *mut c_void)],
        near: jobject,
    ) -> Done<Kept> {
        let missing = |name| Failed(format!("no {name}"));
        let land = self.names.class(land).ok_or_else(|| missing(land))?;
        let mut methods = Vec::new();
        for &(name, takes, code) in questions {
            let method = self
                .names
                .method_of(name, takes)
                .ok_or_else(|| missing(name))?;
            methods.push((method.name.as_str(), method.form(), code));
        }
        let own = self.env.class_of(near);
        let loader = self.object(own, "java/lang/Class.getClassLoader", &[])?;
        // A second catalog finds the class already there.
        let class = match self.env.class(name) {
            Ok(class) => class,
            Err(_) => {
                let methods: Vec<[&str; 2]> = methods.iter().map(|m| [m.0, &*m.1]).collect();
                self.env
                    .define(name, loader, &stand_in(name, &land, &methods))?
            }
        };
        for (name, kind, code) in &methods {
            self.env.register(class, name, kind, *code)?;
        }
        Ok(self.env.keep(self.env.blank(class)?))
    }

    pub fn object(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<jobject> {
        let found = self.env.object(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn flag(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<bool> {
        let found = self.env.flag(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn int(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<i32> {
        let found = self.env.int(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn long(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<i64> {
        let found = self.env.long(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn float(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<f32> {
        let found = self.env.float(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn double(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done<f64> {
        let found = self.env.double(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }
    pub fn run(self, on: jobject, name: &'static str, args: &[jvalue]) -> Done {
        let found = self.env.run(on, self.method(name, args.len())?, args);
        found.map_err(|why| Failed(format!("{name}: {}", why.0)))
    }

    pub fn get(self, on: jobject, name: &'static str) -> Done<jobject> {
        self.env.get(on, self.field(name)?)
    }
    pub fn get_int(self, on: jobject, name: &'static str) -> Done<i32> {
        self.env.get_int(on, self.field(name)?)
    }
    pub fn get_float(self, on: jobject, name: &'static str) -> Done<f32> {
        self.env.get_float(on, self.field(name)?)
    }
    #[cfg(feature = "check")]
    pub fn get_short(self, on: jobject, name: &'static str) -> Done<i16> {
        self.env.get_short(on, self.field(name)?)
    }
    pub fn get_long(self, on: jobject, name: &'static str) -> Done<i64> {
        self.env.get_long(on, self.field(name)?)
    }
    pub fn get_double(self, on: jobject, name: &'static str) -> Done<f64> {
        self.env.get_double(on, self.field(name)?)
    }
    pub fn get_flag(self, on: jobject, name: &'static str) -> Done<bool> {
        self.env.get_flag(on, self.field(name)?)
    }
    pub fn set(self, on: jobject, name: &'static str, to: jobject) -> Done {
        self.env.set(on, self.field(name)?, to)
    }
    pub fn set_int(self, on: jobject, name: &'static str, to: i32) -> Done {
        self.env.set_int(on, self.field(name)?, to)
    }

    pub fn set_short(self, on: jobject, name: &'static str, to: i16) -> Done {
        self.env.set_short(on, self.field(name)?, to)
    }

    pub fn set_flag(self, on: jobject, name: &'static str, to: bool) -> Done {
        self.env.set_flag(on, self.field(name)?, to)
    }

    /// Whether the class of this object has its own version of a method.
    pub fn rewrites(self, object: jobject, name: &'static str, takes: usize) -> Done<bool> {
        let first = game().tools.owner(self.method(name, takes)?.id);
        let own = self.writer(object, name, takes)?;
        let same = self.env.same(first, own);
        self.env.drop(first);
        self.env.drop(own);
        Ok(!same)
    }

    /// Whether a mod wrote the version of a method that the class of this object has.
    pub fn by_mod(self, object: jobject, name: &'static str, takes: usize) -> Done<bool> {
        let class = self.writer(object, name, takes)?;
        let text = self.env.name(class)?;
        self.env.drop(class);
        let text = text.split(' ').next_back().unwrap_or("");
        let games = [
            "net.minecraft.",
            "net.minecraftforge.",
            "net.neoforged.",
            "net.fabricmc.fabric.",
        ];
        // The plain game has short names that are in no package.
        Ok(text.contains('.') && !games.iter().any(|game| text.starts_with(game)))
    }

    /// The class that wrote the version of a method that this object has.
    fn writer(self, object: jobject, name: &'static str, takes: usize) -> Done<jobject> {
        let plain = name.split('(').next().unwrap_or(name);
        let member = self.names.method_of(plain, takes);
        let member = member.ok_or_else(|| Failed(format!("no {name}")))?;
        let class = self.env.class_of(object);
        let own = self.env.method(class, &member.name, &member.form())?;
        self.env.drop(class);
        Ok(game().tools.owner(own.id))
    }

    /// The objects of a list.
    pub fn list(self, list: jobject) -> Done<Vec<jobject>> {
        let array = self.object(list, "java/util/Collection.toArray", &[])?;
        let items = self.items(array)?;
        self.env.drop(array);
        Ok(items)
    }

    pub fn items(self, array: jobject) -> Done<Vec<jobject>> {
        let items = (0..self.env.length(array)?).map(|i| self.env.item(array, i));
        items.collect()
    }
}

/// How many things a method takes, by its form.
fn many(form: &str) -> usize {
    let takes = form.split(['(', ')']).nth(1).unwrap_or("").bytes();
    let (mut count, mut class) = (0, false);
    for byte in takes {
        match byte {
            b';' => class = false,
            _ if class => {}
            b'[' => {}
            _ => {
                class = byte == b'L';
                count += 1;
            }
        }
    }
    count
}

/// The class of a member.
fn owner(member: &'static str) -> &'static str {
    member.rsplit_once('.').map_or(member, |(class, _)| class)
}

/// The fields of our numbers, by their place in the table.
pub const STATE: &str = "BlockState.axial$number";
pub const BIOME: &str = "Biome.axial$number";

/// The methods of Java itself that are needed, which no game calls otherwise.
pub const JAVA: &[(&str, &str, &str, &str)] = &[
    ("java/util/Collection", "toArray", "", "java.lang.Object[]"),
    ("java/util/Collection", "size", "", "int"),
    ("java/util/Collection", "clear", "", "void"),
    ("java/nio/Buffer", "remaining", "", "int"),
    ("java/util/Collection", "add", "java.lang.Object", "boolean"),
    (
        "java/util/Collection",
        "addAll",
        "java.util.Collection",
        "boolean",
    ),
    (
        "java/util/Collection",
        "removeAll",
        "java.util.Collection",
        "boolean",
    ),
    (
        "java/util/concurrent/locks/ReentrantLock",
        "lock",
        "",
        "void",
    ),
    (
        "java/util/concurrent/locks/ReentrantLock",
        "unlock",
        "",
        "void",
    ),
    (
        "com/google/common/base/Predicate",
        "apply",
        "java.lang.Object",
        "boolean",
    ),
    ("java/util/List", "get", "int", "java.lang.Object"),
    (
        "java/util/Map",
        "put",
        "java.lang.Object,java.lang.Object",
        "java.lang.Object",
    ),
    ("java/util/Map", "entrySet", "", "java.util.Set"),
    ("java/util/Map$Entry", "getKey", "", "java.lang.Object"),
    ("java/util/Map$Entry", "getValue", "", "java.lang.Object"),
    (
        "java/util/function/Predicate",
        "test",
        "java.lang.Object",
        "boolean",
    ),
    ("java/lang/Enum", "ordinal", "", "int"),
    ("java/util/Iterator", "hasNext", "", "boolean"),
    ("java/util/Iterator", "next", "", "java.lang.Object"),
    (
        "it/unimi/dsi/fastutil/objects/ObjectListIterator",
        "back",
        "int",
        "int",
    ),
    (
        "it/unimi/dsi/fastutil/doubles/DoubleList",
        "getDouble",
        "int",
        "double",
    ),
    (
        "it/unimi/dsi/fastutil/shorts/ShortCollection",
        "toShortArray",
        "",
        "short[]",
    ),
    ("java/util/function/Supplier", "get", "", "java.lang.Object"),
    (
        "java/lang/System",
        "identityHashCode",
        "java.lang.Object",
        "int",
    ),
    ("java/lang/Integer", "intValue", "", "int"),
    (
        "java/lang/Class",
        "getClassLoader",
        "",
        "java.lang.ClassLoader",
    ),
    (
        "org/apache/commons/lang3/tuple/Pair",
        "getLeft",
        "",
        "java.lang.Object",
    ),
    (
        "org/apache/commons/lang3/tuple/Pair",
        "getRight",
        "",
        "java.lang.Object",
    ),
    (
        "it/unimi/dsi/fastutil/longs/Long2IntOpenHashMap",
        "get",
        "long",
        "int",
    ),
    (
        "it/unimi/dsi/fastutil/ints/Int2ReferenceMap",
        "get",
        "int",
        "java.lang.Object",
    ),
    (
        "java/util/Map",
        "get",
        "java.lang.Object",
        "java.lang.Object",
    ),
    ("org/joml/Vector3fc", "x", "", "float"),
    ("org/joml/Vector3fc", "y", "", "float"),
    ("org/joml/Vector3fc", "z", "", "float"),
];

pub fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|held| held.into_inner())
}
pub fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|held| held.into_inner())
}

pub const NONE: jobject = null_mut();
