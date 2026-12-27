use axial_app::launch::session::SessionManager;
use block2::RcBlock;
use objc2::{MainThreadMarker, runtime::NSObjectProtocol, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
    NSWorkspaceApplicationKey, NSWorkspaceDidLaunchApplicationNotification,
};
use objc2_foundation::NSNotification;
use std::ptr::NonNull;

/// Since macOS 14 a program can't come to the front by itself while another one is there, so a
/// game would open behind Axial. macOS refuses this too once the player has gone elsewhere.
/// A hidden preparation run has no session, and a game taken back does not start here.
pub fn bring_games_to_front(sessions: SessionManager) {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let axial = NSApplication::sharedApplication(main_thread);
    if !axial.respondsToSelector(sel!(yieldActivationToApplication:)) {
        return;
    }
    let started = RcBlock::new(move |notice: NonNull<NSNotification>| {
        // SAFETY: the notice lives as long as this call, and the key is AppKit's own.
        let app = unsafe {
            let about = notice.as_ref().userInfo();
            about.and_then(|about| about.objectForKey(NSWorkspaceApplicationKey))
        };
        let Some(Ok(game)) = app.map(|app| app.downcast::<NSRunningApplication>()) else {
            return;
        };
        let pid = u32::try_from(game.processIdentifier()).ok();
        let playing = sessions.snapshots();
        if pid.is_some() && playing.iter().any(|session| session.pid == pid) {
            axial.yieldActivationToApplication(&game);
            game.activateFromApplication_options(
                &NSRunningApplication::currentApplication(),
                NSApplicationActivationOptions::empty(),
            );
        }
    });
    // SAFETY: AppKit posts this on the main thread, where the block was made. The centre keeps it.
    unsafe {
        NSWorkspace::sharedWorkspace()
            .notificationCenter()
            .addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidLaunchApplicationNotification),
                None,
                None,
                &started,
            );
    }
}
