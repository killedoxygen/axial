use objc2::{
    MainThreadMarker,
    runtime::{AnyObject, ClassBuilder, Sel},
    sel,
};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::{Rc, Weak},
};

thread_local! {
    static APPLICATION: RefCell<Weak<tauri::AppHandle>> = const { RefCell::new(Weak::new()) };
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

// Lives as long as the event loop. Afterwards Tauri's exit() ends the process
// at once.
pub struct Guard {
    _application: Rc<tauri::AppHandle>,
}

pub fn install(handle: &tauri::AppHandle) -> io::Result<Guard> {
    let invalid = || io::Error::other("The native termination guard could not be configured.");
    let main_thread = MainThreadMarker::new().ok_or_else(invalid)?;
    let application = NSApplication::sharedApplication(main_thread);
    let delegate = application.delegate().ok_or_else(invalid)?;
    let object: &AnyObject = (*delegate).as_ref();
    let previous = object.class();
    let selector = sel!(applicationShouldTerminate:);
    if previous.name() != c"TaoAppDelegateParent" || previous.instance_method(selector).is_some() {
        return Err(invalid());
    }
    let mut builder =
        ClassBuilder::new(c"AxialTerminationDelegate", previous).ok_or_else(invalid)?;
    // The signature of AppKit's delegate, which answers with an NSUInteger.
    unsafe {
        builder.add_method(selector, should_terminate as extern "C" fn(_, _, _) -> _);
    }
    let guarded = builder.register();
    if guarded.instance_size() != previous.instance_size() {
        return Err(invalid());
    }
    // Runs on the main thread before the event loop starts. The subclass adds
    // one method that Tao's delegate lacks and keeps the rest.
    let replaced = unsafe { AnyObject::set_class(object, guarded) };
    assert!(std::ptr::eq(replaced, previous));
    application.setDelegate(Some(&delegate));
    let retained = Rc::new(handle.clone());
    APPLICATION.with(|current| *current.borrow_mut() = Rc::downgrade(&retained));
    Ok(Guard {
        _application: retained,
    })
}

extern "C" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _: &NSApplication,
) -> NSApplicationTerminateReply {
    let application = APPLICATION.with(|current| current.borrow().upgrade());
    let Some(application) = application.filter(|_| !ASKED.replace(true)) else {
        return NSApplicationTerminateReply::TerminateCancel;
    };
    // The event loop closes Axial as it always does. AppKit runs it on until the
    // answer; "cancel" would also cancel the logout or restart that asks.
    application.exit(0);
    NSApplicationTerminateReply::TerminateLater
}

/// Tells the system that Axial quits, if it has asked. AppKit then ends the
/// process itself, so this needs a finished cleanup.
pub fn answer() {
    if ASKED.replace(false)
        && let Some(main_thread) = MainThreadMarker::new()
    {
        NSApplication::sharedApplication(main_thread).replyToApplicationShouldTerminate(true);
    }
}
