//! The running virtual machine, seen from Rust.

use jni_sys::{
    JNI_OK, JNIEnv, JNINativeMethod, JavaVM, jboolean, jclass, jfieldID, jint, jmethodID, jobject,
    jvalue,
};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::null_mut;

/// Why the game has to do it itself.
#[derive(Clone, Debug)]
pub struct Failed(pub String);

pub type Done<T = ()> = Result<T, Failed>;

pub fn failed<T>(why: impl Into<String>) -> Done<T> {
    Err(Failed(why.into()))
}

/// The machine for one of its threads.
#[derive(Clone, Copy)]
pub struct Env(pub *mut JNIEnv);

/// A method with what a call needs to know about it.
#[derive(Clone, Copy, Debug)]
pub struct Method {
    pub id: jmethodID,
    /// The class of a static method.
    pub owner: jclass,
    pub gives: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub id: jfieldID,
    pub owner: jclass,
}

// Numbers that the machine gives out for as long as their class lives, and references that we keep.
unsafe impl Send for Method {}
unsafe impl Sync for Method {}
unsafe impl Send for Field {}
unsafe impl Sync for Field {}

/// An object that stays until it is given back.
#[derive(Debug)]
pub struct Kept(pub jobject);
unsafe impl Send for Kept {}
unsafe impl Sync for Kept {}

macro_rules! jni {
    ($env:expr, $version:ident . $name:ident ( $($arg:expr),* )) => {
        // SAFETY: the pointer came from the machine for this thread, and the arguments fit the
        // method or field that they go with.
        unsafe { ((**$env.0).$version.$name)($env.0, $($arg),*) }
    };
}

/// The arguments of a call.
#[macro_export]
macro_rules! args {
    ($($arg:expr),* $(,)?) => { &[$($crate::jvm::value($arg)),*] };
}

pub trait Value {
    fn value(self) -> jvalue;
}
impl Value for jobject {
    fn value(self) -> jvalue {
        jvalue { l: self }
    }
}
impl Value for i32 {
    fn value(self) -> jvalue {
        jvalue { i: self }
    }
}
impl Value for f64 {
    fn value(self) -> jvalue {
        jvalue { d: self }
    }
}
impl Value for i64 {
    fn value(self) -> jvalue {
        jvalue { j: self }
    }
}
impl Value for f32 {
    fn value(self) -> jvalue {
        jvalue { f: self }
    }
}
impl Value for bool {
    fn value(self) -> jvalue {
        jvalue { z: self }
    }
}
pub fn value(value: impl Value) -> jvalue {
    value.value()
}

impl Env {
    /// Takes an exception away from the game.
    pub fn check(self) -> Done {
        let thrown = jni!(self, v1_2.ExceptionCheck());
        if !thrown { Ok(()) } else { Err(self.thrown()) }
    }

    #[cold]
    fn thrown(self) -> Failed {
        let error = jni!(self, v1_2.ExceptionOccurred());
        jni!(self, v1_2.ExceptionClear());
        let text = || {
            let class = self.class("java/lang/Throwable")?;
            #[cfg(feature = "check")]
            {
                let print = self.method(class, "printStackTrace", "()V")?;
                self.run(error, print, &[])?;
            }
            let text = self.method(class, "toString", "()Ljava/lang/String;")?;
            self.text(self.object(error, text, &[])?)
        };
        Failed(text().unwrap_or_else(|_: Failed| "an exception without words".into()))
    }

    fn text(self, text: jobject) -> Done<String> {
        if text.is_null() {
            return Ok(String::new());
        }
        let bytes = jni!(self, v1_2.GetStringUTFChars(text, null_mut()));
        if bytes.is_null() {
            return failed("no memory for a text");
        }
        // SAFETY: the machine ends the text with a zero and keeps it until it is released.
        let found = unsafe { CStr::from_ptr(bytes) }
            .to_string_lossy()
            .into_owned();
        jni!(self, v1_2.ReleaseStringUTFChars(text, bytes));
        Ok(found)
    }

    /// What an object calls itself.
    pub fn name(self, object: jobject) -> Done<String> {
        if object.is_null() {
            return Ok("nothing".into());
        }
        let class = self.class("java/lang/Object")?;
        let text = self.method(class, "toString", "()Ljava/lang/String;")?;
        self.text(self.object(object, text, &[])?)
    }

    /// The class by the loader of the native method that is running.
    pub fn class(self, name: &str) -> Done<jclass> {
        let text = c(name)?;
        let class = jni!(self, v1_2.FindClass(text.as_ptr()));
        self.check()?;
        Ok(class)
    }

    /// Makes a class out of its bytes.
    pub fn define(self, name: &str, loader: jobject, bytes: &[u8]) -> Done<jclass> {
        let text = c(name)?;
        let size = bytes.len() as jint;
        let class = jni!(
            self,
            v1_2.DefineClass(text.as_ptr(), loader, bytes.as_ptr().cast(), size)
        );
        self.check()?;
        Ok(class)
    }

    /// An object whose constructor never ran.
    pub fn blank(self, class: jclass) -> Done<jobject> {
        let object = jni!(self, v1_2.AllocObject(class));
        self.check()?;
        Ok(object)
    }

    pub fn class_of(self, object: jobject) -> jclass {
        jni!(self, v1_2.GetObjectClass(object))
    }

    pub fn is(self, object: jobject, class: jclass) -> bool {
        !object.is_null() && jni!(self, v1_2.IsInstanceOf(object, class))
    }

    pub fn same(self, a: jobject, b: jobject) -> bool {
        jni!(self, v1_2.IsSameObject(a, b))
    }

    pub fn keep(self, object: jobject) -> Kept {
        Kept(jni!(self, v1_2.NewGlobalRef(object)))
    }

    /// Another name of the same object, which this thread may use until its frame ends.
    pub fn hold(self, object: jobject) -> jobject {
        jni!(self, v1_2.NewLocalRef(object))
    }

    pub fn give_back(self, kept: &Kept) {
        jni!(self, v1_2.DeleteGlobalRef(kept.0));
    }

    /// Like [`Env::keep`], but the game may throw the object away.
    pub fn watch(self, object: jobject) -> Kept {
        Kept(jni!(self, v1_2.NewWeakGlobalRef(object)))
    }

    pub fn unwatch(self, kept: &Kept) {
        jni!(self, v1_2.DeleteWeakGlobalRef(kept.0));
    }

    /// Forgets a reference before the running method returns.
    pub fn drop(self, object: jobject) {
        jni!(self, v1_2.DeleteLocalRef(object));
    }

    /// Everything that is found until the closing call is forgotten there.
    pub fn open(self, room: i32) -> Done {
        if jni!(self, v1_2.PushLocalFrame(room)) != JNI_OK {
            return Err(self.thrown());
        }
        Ok(())
    }

    /// Ends what [`Env::open`] began, except for one object.
    pub fn close(self, keeps: jobject) -> jobject {
        jni!(self, v1_2.PopLocalFrame(keeps))
    }

    /// Forgets everything that was found while this ran.
    pub fn within<T>(self, room: i32, run: impl FnOnce() -> Done<T>) -> Done<T> {
        self.open(room)?;
        let found = run();
        self.close(null_mut());
        found
    }

    pub fn method(self, owner: jclass, name: &str, kind: &str) -> Done<Method> {
        let (text, form) = (c(name)?, c(kind)?);
        let gives = kind.as_bytes()[kind.find(')').map_or(0, |at| at + 1)];
        let id = jni!(self, v1_2.GetMethodID(owner, text.as_ptr(), form.as_ptr()));
        if !id.is_null() {
            return Ok(Method {
                id,
                owner: null_mut(),
                gives,
            });
        }
        jni!(self, v1_2.ExceptionClear());
        let id = jni!(
            self,
            v1_2.GetStaticMethodID(owner, text.as_ptr(), form.as_ptr())
        );
        self.check()?;
        Ok(Method {
            id,
            owner: self.keep(owner).0,
            gives,
        })
    }

    pub fn object(self, on: jobject, m: Method, args: &[jvalue]) -> Done<jobject> {
        debug_assert!(matches!(m.gives, b'L' | b'['));
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallObjectMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticObjectMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    /// A call whose exception stays with the game.
    /// One that gives nothing gives back the object itself.
    pub fn pass(self, on: jobject, m: Method, args: &[jvalue]) -> jobject {
        if m.gives == b'V' {
            jni!(self, v1_2.CallVoidMethodA(on, m.id, args.as_ptr()));
            return on;
        }
        jni!(self, v1_2.CallObjectMethodA(on, m.id, args.as_ptr()))
    }

    pub fn flag(self, on: jobject, m: Method, args: &[jvalue]) -> Done<bool> {
        debug_assert_eq!(m.gives, b'Z');
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallBooleanMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticBooleanMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    pub fn int(self, on: jobject, m: Method, args: &[jvalue]) -> Done<i32> {
        debug_assert_eq!(m.gives, b'I');
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallIntMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticIntMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    pub fn long(self, on: jobject, m: Method, args: &[jvalue]) -> Done<i64> {
        debug_assert_eq!(m.gives, b'J');
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallLongMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticLongMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    pub fn float(self, on: jobject, m: Method, args: &[jvalue]) -> Done<f32> {
        debug_assert_eq!(m.gives, b'F');
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallFloatMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticFloatMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    pub fn double(self, on: jobject, m: Method, args: &[jvalue]) -> Done<f64> {
        debug_assert_eq!(m.gives, b'D');
        let found = if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallDoubleMethodA(on, m.id, args.as_ptr()))
        } else {
            jni!(
                self,
                v1_2.CallStaticDoubleMethodA(m.owner, m.id, args.as_ptr())
            )
        };
        self.check()?;
        Ok(found)
    }

    pub fn run(self, on: jobject, m: Method, args: &[jvalue]) -> Done {
        debug_assert_eq!(m.gives, b'V');
        if m.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.CallVoidMethodA(on, m.id, args.as_ptr()));
        } else {
            jni!(
                self,
                v1_2.CallStaticVoidMethodA(m.owner, m.id, args.as_ptr())
            );
        }
        self.check()
    }

    fn there(self, on: jobject) -> Done {
        if on.is_null() {
            return failed("nothing where an object should be");
        }
        Ok(())
    }

    pub fn create(self, class: jclass, how: Method, args: &[jvalue]) -> Done<jobject> {
        let made = jni!(self, v1_2.NewObjectA(class, how.id, args.as_ptr()));
        self.check()?;
        Ok(made)
    }

    pub fn get(self, on: jobject, f: Field) -> Done<jobject> {
        if !f.owner.is_null() {
            return Ok(jni!(self, v1_2.GetStaticObjectField(f.owner, f.id)));
        }
        self.there(on)?;
        Ok(jni!(self, v1_2.GetObjectField(on, f.id)))
    }

    pub fn get_int(self, on: jobject, f: Field) -> Done<i32> {
        if !f.owner.is_null() {
            return Ok(jni!(self, v1_2.GetStaticIntField(f.owner, f.id)));
        }
        self.there(on)?;
        Ok(jni!(self, v1_2.GetIntField(on, f.id)))
    }

    pub fn get_flag(self, on: jobject, f: Field) -> Done<bool> {
        if !f.owner.is_null() {
            return Ok(jni!(self, v1_2.GetStaticBooleanField(f.owner, f.id)));
        }
        self.there(on)?;
        Ok(jni!(self, v1_2.GetBooleanField(on, f.id)))
    }

    pub fn get_float(self, on: jobject, f: Field) -> Done<f32> {
        self.there(on)?;
        Ok(jni!(self, v1_2.GetFloatField(on, f.id)))
    }

    #[cfg(feature = "check")]
    pub fn get_short(self, on: jobject, f: Field) -> Done<i16> {
        self.there(on)?;
        Ok(jni!(self, v1_2.GetShortField(on, f.id)))
    }

    pub fn get_long(self, on: jobject, f: Field) -> Done<i64> {
        self.there(on)?;
        Ok(jni!(self, v1_2.GetLongField(on, f.id)))
    }
    pub fn get_double(self, on: jobject, f: Field) -> Done<f64> {
        self.there(on)?;
        Ok(jni!(self, v1_2.GetDoubleField(on, f.id)))
    }

    pub fn set(self, on: jobject, f: Field, to: jobject) -> Done {
        self.there(on)?;
        jni!(self, v1_2.SetObjectField(on, f.id, to));
        Ok(())
    }

    pub fn set_int(self, on: jobject, f: Field, to: i32) -> Done {
        if f.owner.is_null() {
            self.there(on)?;
            jni!(self, v1_2.SetIntField(on, f.id, to));
        } else {
            jni!(self, v1_2.SetStaticIntField(f.owner, f.id, to));
        }
        Ok(())
    }

    pub fn set_short(self, on: jobject, f: Field, to: i16) -> Done {
        self.there(on)?;
        jni!(self, v1_2.SetShortField(on, f.id, to));
        Ok(())
    }

    pub fn set_float(self, on: jobject, f: Field, to: f32) -> Done {
        self.there(on)?;
        jni!(self, v1_2.SetFloatField(on, f.id, to));
        Ok(())
    }

    pub fn set_long(self, on: jobject, f: Field, to: i64) -> Done {
        self.there(on)?;
        jni!(self, v1_2.SetLongField(on, f.id, to));
        Ok(())
    }

    pub fn set_flag(self, on: jobject, f: Field, to: bool) -> Done {
        self.there(on)?;
        jni!(self, v1_2.SetBooleanField(on, f.id, to as jboolean));
        Ok(())
    }

    pub fn length(self, array: jobject) -> Done<usize> {
        self.there(array)?;
        Ok(jni!(self, v1_2.GetArrayLength(array)) as usize)
    }

    pub fn item(self, array: jobject, at: usize) -> Done<jobject> {
        self.there(array)?;
        let found = jni!(self, v1_2.GetObjectArrayElement(array, at as jint));
        self.check()?;
        Ok(found)
    }

    pub fn put(self, array: jobject, at: usize, item: jobject) -> Done {
        self.there(array)?;
        jni!(self, v1_2.SetObjectArrayElement(array, at as jint, item));
        self.check()
    }

    /// Copies the beginning of an array.
    pub fn longs(self, array: jobject, to: &mut [i64]) -> Done {
        self.there(array)?;
        jni!(
            self,
            v1_2.GetLongArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr())
        );
        self.check()
    }

    pub fn new_longs(self, from: &[i64]) -> Done<jobject> {
        let array = jni!(self, v1_2.NewLongArray(from.len() as jint));
        self.check()?;
        jni!(
            self,
            v1_2.SetLongArrayRegion(array, 0, from.len() as jint, from.as_ptr())
        );
        Ok(array)
    }

    /// Writes over the beginning of an array.
    pub fn set_longs(self, array: jobject, from: &[i64]) -> Done {
        self.there(array)?;
        jni!(
            self,
            v1_2.SetLongArrayRegion(array, 0, from.len() as jint, from.as_ptr())
        );
        self.check()
    }

    pub fn new_shorts(self, from: &[i16]) -> Done<jobject> {
        let array = jni!(self, v1_2.NewShortArray(from.len() as jint));
        self.check()?;
        jni!(
            self,
            v1_2.SetShortArrayRegion(array, 0, from.len() as jint, from.as_ptr())
        );
        Ok(array)
    }

    #[cfg(feature = "check")]
    pub fn shorts(self, array: jobject) -> Done<Vec<i16>> {
        let mut to = vec![0; self.length(array)?];
        jni!(
            self,
            v1_2.GetShortArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr())
        );
        self.check()?;
        Ok(to)
    }

    pub fn floats(self, array: jobject) -> Done<Vec<f32>> {
        let mut to = vec![0.0; self.length(array)?];
        jni!(
            self,
            v1_2.GetFloatArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr())
        );
        self.check()?;
        Ok(to)
    }

    pub fn ints(self, array: jobject) -> Done<Vec<u32>> {
        let mut to = vec![0u32; self.length(array)?];
        jni!(
            self,
            v1_2.GetIntArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr().cast())
        );
        self.check()?;
        Ok(to)
    }

    pub fn bytes(self, array: jobject, to: &mut [u8]) -> Done {
        self.there(array)?;
        jni!(
            self,
            v1_2.GetByteArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr().cast())
        );
        self.check()
    }

    pub fn chars(self, array: jobject, to: &mut [u16]) -> Done {
        self.there(array)?;
        jni!(
            self,
            v1_2.GetCharArrayRegion(array, 0, to.len() as jint, to.as_mut_ptr())
        );
        self.check()
    }

    /// Where the memory of a buffer begins that lies outside the heap, and how long it is.
    pub fn memory(self, buffer: jobject) -> Done<(*mut u8, usize)> {
        self.there(buffer)?;
        let at = jni!(self, v1_4.GetDirectBufferAddress(buffer));
        let size = jni!(self, v1_4.GetDirectBufferCapacity(buffer));
        if at.is_null() || size < 0 {
            return failed("a buffer inside the heap");
        }
        Ok((at.cast(), size as usize))
    }

    pub fn register(self, class: jclass, name: &str, kind: &str, code: *mut c_void) -> Done {
        let (name, kind) = (c(name)?, c(kind)?);
        let method = JNINativeMethod {
            name: name.as_ptr().cast_mut(),
            signature: kind.as_ptr().cast_mut(),
            fnPtr: code,
        };
        jni!(self, v1_2.RegisterNatives(class, &raw const method, 1));
        self.check()
    }
}

fn c(text: &str) -> Done<CString> {
    CString::new(text).map_err(|_| Failed("a name with a zero in it".into()))
}

/// The part of the machine that shows classes before they are loaded.
#[derive(Clone, Copy)]
pub struct Tools(*mut *const [*const c_void; 156]);
unsafe impl Send for Tools {}
unsafe impl Sync for Tools {}

pub const CLASS_FILE: i32 = 54;
pub const CLASS_READY: i32 = 56;
/// How many events there are, from the one numbered fifty.
const EVENTS: usize = 35;

pub type OnClassFile = unsafe extern "system" fn(
    tools: *mut c_void,
    env: *mut JNIEnv,
    replaces: jclass,
    loader: jobject,
    name: *const c_char,
    domain: jobject,
    length: jint,
    bytes: *const u8,
    new_length: *mut jint,
    new_bytes: *mut *mut u8,
);
pub type OnClassReady =
    unsafe extern "system" fn(tools: *mut c_void, env: *mut JNIEnv, thread: jobject, class: jclass);

impl Tools {
    pub fn new(vm: *mut JavaVM) -> Option<Self> {
        const VERSION: jint = 0x3001_0000;
        let mut tools = null_mut();
        // SAFETY: the machine gave this pointer and writes the answer into the other.
        let found = unsafe { ((**vm).v1_2.GetEnv)(vm, &raw mut tools, VERSION) };
        (found == JNI_OK && !tools.is_null()).then(|| Self(tools.cast()))
    }

    /// A function of the table by its number in the specification, which counts from one.
    fn function(self, number: usize) -> *const c_void {
        // SAFETY: the table has more entries than any number used here.
        unsafe { (**self.0)[number - 1] }
    }

    pub fn watch(self, file: OnClassFile, ready: OnClassReady) -> bool {
        type Add = unsafe extern "system" fn(*mut c_void, *const u32) -> jint;
        type Calls = unsafe extern "system" fn(*mut c_void, *const *const c_void, jint) -> jint;
        let mut calls = [std::ptr::null::<c_void>(); EVENTS];
        calls[CLASS_FILE as usize - 50] = file as *const c_void;
        calls[CLASS_READY as usize - 50] = ready as *const c_void;
        // All class files, also those of the machine itself: bit 26.
        let wants = [1u32 << 26, 0, 0, 0];
        // SAFETY: both functions are called as the specification describes them.
        unsafe {
            let add: Add = std::mem::transmute(self.function(142));
            let set: Calls = std::mem::transmute(self.function(122));
            add(self.0.cast(), wants.as_ptr()) == 0
                && set(self.0.cast(), calls.as_ptr(), size_of_val(&calls) as jint) == 0
        }
    }

    pub fn tell(self, event: i32, on: bool) {
        type Mode = unsafe extern "C" fn(*mut c_void, jint, jint, jobject, ...) -> jint;
        // SAFETY: as the specification describes it; no thread means all of them.
        unsafe {
            let mode: Mode = std::mem::transmute(self.function(2));
            mode(self.0.cast(), i32::from(on), event, null_mut());
        }
    }

    /// Memory that the machine frees.
    pub fn bytes(self, from: &[u8]) -> Option<*mut u8> {
        type Allocate = unsafe extern "system" fn(*mut c_void, i64, *mut *mut u8) -> jint;
        let mut to = null_mut();
        // SAFETY: as the specification describes it; the new memory is as long as what goes there.
        unsafe {
            let allocate: Allocate = std::mem::transmute(self.function(46));
            if allocate(self.0.cast(), from.len() as i64, &raw mut to) != 0 {
                return None;
            }
            std::ptr::copy_nonoverlapping(from.as_ptr(), to, from.len());
        }
        Some(to)
    }

    /// The name of a class between `L` and `;`.
    pub fn signature(self, class: jclass) -> Option<String> {
        type Signature =
            unsafe extern "system" fn(*mut c_void, jclass, *mut *mut c_char, *mut c_void) -> jint;
        type Free = unsafe extern "system" fn(*mut c_void, *mut c_char) -> jint;
        let mut text = null_mut();
        // SAFETY: as the specification describes it.
        unsafe {
            let signature: Signature = std::mem::transmute(self.function(48));
            if signature(self.0.cast(), class, &raw mut text, null_mut()) != 0 {
                return None;
            }
            let found = CStr::from_ptr(text).to_str().ok().map(str::to_owned);
            let free: Free = std::mem::transmute(self.function(47));
            free(self.0.cast(), text);
            found
        }
    }

    /// A field by its name alone, which no game gives to two fields of one class.
    pub fn field(self, env: Env, class: jclass, name: &str) -> Done<Field> {
        self.find(env, class, &|called, _| called == name.as_bytes())
            .map_err(|why| Failed(format!("{} {name}", why.0)))
    }

    /// The first field of this type, as class files write it.
    pub fn field_of(self, env: Env, class: jclass, kind: &str) -> Done<Field> {
        self.find(env, class, &|_, of| of == kind.as_bytes())
            .map_err(|why| Failed(format!("{} of {kind}", why.0)))
    }

    fn find(self, env: Env, class: jclass, fits: &dyn Fn(&[u8], &[u8]) -> bool) -> Done<Field> {
        type Fields =
            unsafe extern "system" fn(*mut c_void, jclass, *mut jint, *mut *mut jfieldID) -> jint;
        type Name = unsafe extern "system" fn(
            *mut c_void,
            jclass,
            jfieldID,
            *mut *mut c_char,
            *mut *mut c_char,
            *mut *mut c_char,
        ) -> jint;
        type Modifiers =
            unsafe extern "system" fn(*mut c_void, jclass, jfieldID, *mut jint) -> jint;
        type Free = unsafe extern "system" fn(*mut c_void, *mut c_void) -> jint;
        const STATIC: jint = 8;
        let (mut count, mut all) = (0, null_mut());
        let mut found = None;
        // SAFETY: as the specification describes it; what the machine gave is freed once.
        unsafe {
            let fields: Fields = std::mem::transmute(self.function(53));
            let called: Name = std::mem::transmute(self.function(60));
            let modifiers: Modifiers = std::mem::transmute(self.function(62));
            let free: Free = std::mem::transmute(self.function(47));
            if fields(self.0.cast(), class, &raw mut count, &raw mut all) != 0 {
                return failed("no fields beside");
            }
            for &id in std::slice::from_raw_parts(all, count as usize) {
                let (mut text, mut kind) = (null_mut(), null_mut());
                let to = (&raw mut text, &raw mut kind);
                if called(self.0.cast(), class, id, to.0, to.1, null_mut()) != 0 {
                    continue;
                }
                let (name, of) = (CStr::from_ptr(text), CStr::from_ptr(kind));
                if found.is_none() && fits(name.to_bytes(), of.to_bytes()) {
                    let mut flags = 0;
                    modifiers(self.0.cast(), class, id, &raw mut flags);
                    let owner = if flags & STATIC != 0 {
                        env.keep(class).0
                    } else {
                        null_mut()
                    };
                    found = Some(Field { id, owner });
                }
                free(self.0.cast(), text.cast());
                free(self.0.cast(), kind.cast());
            }
            free(self.0.cast(), all.cast());
        }
        found.ok_or_else(|| Failed("no field".into()))
    }

    /// The name and the kind of the first method that fits.
    pub fn method(
        self,
        class: jclass,
        fits: &dyn Fn(&str, &str) -> bool,
    ) -> Option<(String, String)> {
        type Methods =
            unsafe extern "system" fn(*mut c_void, jclass, *mut jint, *mut *mut jmethodID) -> jint;
        type Name = unsafe extern "system" fn(
            *mut c_void,
            jmethodID,
            *mut *mut c_char,
            *mut *mut c_char,
            *mut *mut c_char,
        ) -> jint;
        type Free = unsafe extern "system" fn(*mut c_void, *mut c_void) -> jint;
        let (mut count, mut all) = (0, null_mut());
        let mut found = None;
        // SAFETY: as the specification describes it; what the machine gave is freed once.
        unsafe {
            let methods: Methods = std::mem::transmute(self.function(52));
            let called: Name = std::mem::transmute(self.function(64));
            let free: Free = std::mem::transmute(self.function(47));
            if methods(self.0.cast(), class, &raw mut count, &raw mut all) != 0 {
                return None;
            }
            for &id in std::slice::from_raw_parts(all, count as usize) {
                let (mut text, mut kind) = (null_mut(), null_mut());
                let to = (&raw mut text, &raw mut kind);
                if called(self.0.cast(), id, to.0, to.1, null_mut()) != 0 {
                    continue;
                }
                let name = CStr::from_ptr(text).to_string_lossy();
                let of = CStr::from_ptr(kind).to_string_lossy();
                if found.is_none() && fits(&name, &of) {
                    found = Some((name.into_owned(), of.into_owned()));
                }
                free(self.0.cast(), text.cast());
                free(self.0.cast(), kind.cast());
            }
            free(self.0.cast(), all.cast());
        }
        found
    }

    /// The class that wrote a method.
    pub fn owner(self, method: jmethodID) -> jclass {
        type Owner = unsafe extern "system" fn(*mut c_void, jmethodID, *mut jclass) -> jint;
        let mut class = null_mut();
        // SAFETY: as the specification describes it.
        unsafe {
            let owner: Owner = std::mem::transmute(self.function(65));
            owner(self.0.cast(), method, &raw mut class);
        }
        class
    }
}
