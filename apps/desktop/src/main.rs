// Release builds are GUI applications; a console subsystem opens an empty terminal window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod bootstrap;
mod lifecycle;
mod native_content;
mod native_files;
mod native_import;
mod native_skin;
mod presence;
#[cfg(debug_assertions)]
mod reset;
mod startup;
#[cfg(target_os = "macos")]
mod termination;
mod update;
mod window;

use bootstrap::DesktopBootstrap;
use lifecycle::DesktopLifecycle;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};

const CLOSE_BLOCKED_EVENT: &str = "axial:desktop:close-blocked";
const API_STOPPED_EVENT: &str = "axial:desktop:api-stopped";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    {
        use std::env::{var, var_os};
        let backends = var("GDK_BACKEND").unwrap_or_default();
        let wayland = matches!(backends.split(',').next(), Some("" | "*" | "wayland"))
            && (var_os("WAYLAND_DISPLAY").is_some() || var_os("WAYLAND_SOCKET").is_some());
        // WebKit 324551 needs GL before Wayland's first paint. Forcing it on X11 can blank the window.
        if wayland && var_os("GDK_GL").is_none() {
            // SAFETY: application threads and the native runtime have not started.
            unsafe { std::env::set_var("GDK_GL", "always") };
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()?;
    let result = runtime.block_on(run());
    // Dropping it would wait for blocking work, however long that takes.
    runtime.shutdown_background();
    result
}

fn app_context() -> tauri::Context<tauri::Wry> {
    // Track the inline configuration read by the context macro.
    let _ = option_env!("TAURI_CONFIG");
    // The macro embeds platform symbols, so keep a single expansion.
    tauri::generate_context!()
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    tauri::async_runtime::set(tokio::runtime::Handle::current());
    let mut context = app_context();
    if context.config().identifier != axial_app::public::APPLICATION_ID {
        return Err(std::io::Error::other(
            "The desktop app must use its configured application identity.",
        )
        .into());
    }
    let dev_origin = context
        .config()
        .build
        .dev_url
        .as_ref()
        .map(|url| url.origin().ascii_serialization());
    let mut window_configs = context
        .config()
        .app
        .windows
        .iter()
        .filter(|config| config.label == window::MAIN_WINDOW);
    let window_config = window_configs
        .next()
        .cloned()
        .ok_or_else(|| std::io::Error::other("The main desktop window is missing."))?;
    if window_configs.next().is_some()
        || window_config.create
        || context.config().app.windows.len() != 1
    {
        return Err(std::io::Error::other(
            "The main desktop window must have one manually created configuration.",
        )
        .into());
    }

    let services = match axial_api::start_desktop(dev_origin.as_deref()).await {
        Ok(services) => services,
        Err(error) => {
            let message = startup::report(context, error).await;
            return Err(std::io::Error::other(message).into());
        }
    };
    let presence = match presence::Presence::start(
        &services.settings,
        services.instances.clone(),
        services.sessions.clone(),
    ) {
        Ok(presence) => presence,
        Err(error) => {
            tracing::error!(%error, "Could not start desktop presence; settling application services");
            services.telemetry.report_startup_failure();
            let _ = tokio::time::timeout(lifecycle::PATIENCE, services.server.shutdown()).await;
            let message = startup::report(context, error.into()).await;
            if !services.server.is_shutdown_settled() {
                std::process::exit(1);
            }
            return Err(std::io::Error::other(message).into());
        }
    };
    let skin_files = native_skin::NativeSkinFiles::new(
        services.library.clone(),
        services.tasks.clone(),
        services.skins.library.clone(),
    );
    let content_files =
        native_content::NativeContentFiles::new(services.library.clone(), services.tasks.clone());
    let lifecycle = DesktopLifecycle::new(&services, presence, skin_files.clone());
    #[cfg(debug_assertions)]
    let reset = reset::NativeReset::new(services.library.clone());
    let transport = services.server.bootstrap();
    if let Err(error) = bootstrap::confine_content_policy(context.config_mut(), &transport.base_url)
    {
        tracing::error!(%error, "Desktop transport policy failed; settling application services");
        services.telemetry.report_startup_failure();
        shut_down(&lifecycle).await;
        return Err(error.into());
    }
    let bootstrap = match DesktopBootstrap::new(transport, dev_origin.as_deref()) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            tracing::error!(%error, "Desktop bootstrap failed; settling application services");
            services.telemetry.report_startup_failure();
            shut_down(&lifecycle).await;
            return Err(std::io::Error::other(error).into());
        }
    };
    let webview_directory = services.profile_root.join("webview");
    if let Err(error) = tokio::fs::create_dir_all(&webview_directory).await {
        tracing::error!(%error, "Could not prepare desktop storage; settling application services");
        services.telemetry.report_startup_failure();
        shut_down(&lifecycle).await;
        return Err(error.into());
    }

    let setup_bootstrap = bootstrap.clone();
    let setup_server = services.server.clone();
    let setup_lifecycle = lifecycle.clone();
    let setup_updates = services.updates.clone();
    let setup_tasks = services.tasks.clone();
    let setup_telemetry = services.telemetry.clone();
    let event_lifecycle = lifecycle.clone();
    let event_bootstrap = bootstrap.clone();
    let event_skin_files = skin_files.clone();
    let event_content_files = content_files.clone();
    let api_observer = std::sync::Arc::new(std::sync::Mutex::new(None));
    let setup_api_observer = api_observer.clone();
    let builder = tauri::Builder::default()
        .manage(auth::NativeSignIn::new(
            services.auth.clone(),
            services.profile_root.join("oauth-webview"),
        ))
        .manage(bootstrap)
        .manage(lifecycle.clone())
        .manage(skin_files)
        .manage(content_files)
        .manage(services.import.clone())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            auth::microsoft_sign_in,
            native_skin::pick_skin_file,
            native_skin::consume_skin_drop,
            native_skin::export_saved_skin_png,
            native_content::pick_content_files,
            native_content::take_content_file,
            native_import::choose_import_folder,
            bootstrap::api_transport_bootstrap,
            window::desktop_chrome,
            window::window_minimize,
            window::window_toggle_maximize,
            window::window_is_maximized,
            window::window_start_dragging,
            window::window_set_resize_background,
            lifecycle::window_close,
            lifecycle::app_restart,
            lifecycle::pending_interface_preferences,
            lifecycle::complete_interface_preferences,
            #[cfg(debug_assertions)]
            reset::app_reset,
        ]);
    #[cfg(debug_assertions)]
    let builder = builder.manage(reset.clone());
    let app = builder
        .on_window_event(move |window, event| {
            if window.label() != crate::window::MAIN_WINDOW || event_lifecycle.exit_allowed() {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                request_close(window.app_handle().clone(), event_lifecycle.clone());
            } else if let WindowEvent::DragDrop(event) = event {
                if window
                    .app_handle()
                    .get_webview_window(crate::window::MAIN_WINDOW)
                    .is_some_and(|webview| {
                        crate::window::require_main_window(&webview, &event_bootstrap).is_ok()
                    })
                {
                    native_files::handle_drag(&event_skin_files, window, event);
                    native_files::handle_drag(&event_content_files, window, event);
                }
            }
        })
        .setup(move |app| {
            #[cfg(debug_assertions)]
            if app
                .add_capability(
                    tauri::ipc::CapabilityBuilder::new("development-reset")
                        .window(window::MAIN_WINDOW)
                        .permission("allow-app-reset"),
                )
                .is_err()
            {
                setup_telemetry.report_startup_failure();
                lifecycle::report_window_startup_failure(app.handle().clone(), setup_lifecycle);
                return Ok(());
            }
            update::configure(
                app.handle(),
                setup_updates,
                setup_tasks,
                setup_lifecycle.clone(),
            );
            if window::build_main_window(
                app.handle(),
                &window_config,
                webview_directory,
                setup_bootstrap,
            )
            .is_err()
            {
                // Tauri panics if setup returns Err. Preserve application work
                // in this event loop while native error UI reports the failure.
                setup_telemetry.report_startup_failure();
                lifecycle::report_window_startup_failure(app.handle().clone(), setup_lifecycle);
                return Ok(());
            }
            let handle = app.handle().clone();
            let mut preferences = setup_lifecycle.interface_preferences_events();
            let observer = tokio::spawn(async move {
                let waiting = setup_server.wait();
                tokio::pin!(waiting);
                loop {
                    let event = preferences.borrow_and_update().clone();
                    if let Some(event) = event {
                        if handle
                            .emit_to(window::MAIN_WINDOW, lifecycle::PREFERENCES_EVENT, &event)
                            .is_err()
                        {
                            setup_lifecycle.interface_preferences_delivery_failed(&event);
                        }
                    }
                    tokio::select! {
                        result = &mut waiting => {
                            if result.is_err() {
                                tracing::error!("The embedded API stopped unexpectedly.");
                            }
                            break;
                        }
                        changed = preferences.changed() => {
                            if changed.is_err() { break; }
                        }
                    }
                }
                let _ = handle.emit_to(
                    window::MAIN_WINDOW,
                    API_STOPPED_EVENT,
                    serde_json::json!({}),
                );
            });
            *lock(&setup_api_observer) = Some(observer);
            Ok(())
        })
        .build(context);
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(%error, "Could not build the desktop shell; settling application services");
            services.telemetry.report_startup_failure();
            shut_down(&lifecycle).await;
            return Err(error.into());
        }
    };
    #[cfg(target_os = "macos")]
    let termination = match termination::install(app.handle()) {
        Ok(guard) => guard,
        Err(error) => {
            services.telemetry.report_startup_failure();
            shut_down(&lifecycle).await;
            return Err(error.into());
        }
    };
    let restart_environment = app.env();
    let exit_lifecycle = lifecycle.clone();
    let exit_code = app.run_return(move |app, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !exit_lifecycle.exit_allowed() {
                api.prevent_exit();
                request_close(app.clone(), exit_lifecycle.clone());
                return;
            }
            #[cfg(target_os = "macos")]
            termination::answer(true);
        }
    });
    #[cfg(target_os = "macos")]
    drop(termination);
    if exit_code != 0 {
        services.telemetry.report_startup_failure();
    }
    let settled = lifecycle.shutdown_after_event_loop().await;
    let restart_after_exit = lifecycle.restart_after_exit();
    if !settled {
        if restart_after_exit {
            tauri::process::restart(&restart_environment);
        }
        std::process::exit(exit_code);
    }
    let observer = lock(&api_observer).take();
    if let Some(observer) = observer {
        let _ = observer.await;
    }
    if let Err(error) = lifecycle.release_services_after_exit() {
        tracing::warn!(%error, "Native services end with the process");
    }
    // Managed native facades may outlive the event loop. Their shared service
    // references are now released; drop main's remaining owners before reset.
    drop(lifecycle);
    drop(services);
    #[cfg(debug_assertions)]
    if reset.clear_if_accepted().await {
        tauri::process::restart(&restart_environment);
    }
    if exit_code != 0 {
        return Err(std::io::Error::other(
            "The desktop shell could not start. Application work has settled.",
        )
        .into());
    }
    if restart_after_exit {
        tauri::process::restart(&restart_environment);
    }
    Ok(())
}

/// Ends the process here if work did not end in time; its owners must not be dropped.
async fn shut_down(lifecycle: &DesktopLifecycle) {
    if !lifecycle.shutdown_after_event_loop().await {
        std::process::exit(1);
    }
}

/// Poisoning never discards retained ownership; the guarded state stays authoritative.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn request_close(app: tauri::AppHandle, lifecycle: DesktopLifecycle) {
    tokio::spawn(async move {
        if let Err(error) = lifecycle::request_window_close(app.clone(), lifecycle).await {
            let _ = app.emit_to(
                window::MAIN_WINDOW,
                CLOSE_BLOCKED_EVENT,
                serde_json::json!({ "error": error }),
            );
            #[cfg(target_os = "macos")]
            let _ = app.run_on_main_thread(|| termination::answer(false));
        }
    });
}
