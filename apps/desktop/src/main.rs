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
mod starts;
mod startup;
#[cfg(target_os = "macos")]
mod termination;
mod update;
mod window;

use axial_api::{DesktopServices, NotStarted};
use bootstrap::DesktopBootstrap;
use lifecycle::{DesktopLifecycle, Ending};
use starts::Starts;
use tauri::{Manager, RunEvent, WindowEvent};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(unix)]
    allow_more_open_files();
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
    runtime.block_on(run())
}

/// An installation needs more than the 256 open files macOS gives an app opened from the Finder.
#[cfg(unix)]
fn allow_more_open_files() {
    use rustix::process::{Resource, getrlimit, setrlimit};

    let mut limit = getrlimit(Resource::Nofile);
    let wanted = limit.maximum.unwrap_or(u64::MAX).min(10_240);
    if limit.current.is_some_and(|current| current < wanted) {
        limit.current = Some(wanted);
        let _ = setrlimit(Resource::Nofile, limit);
    }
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

    let profile = match axial_api::desktop_profile() {
        Ok(profile) => profile,
        Err(error) => {
            startup::report(context, error);
            std::process::exit(1);
        }
    };
    let starts = Starts::count(&profile);
    if starts.need_repair() && update::supported_package() {
        update::repair(context);
    }
    let discord = presence::configured_client_id();
    let services =
        match axial_api::start_desktop(profile, dev_origin.as_deref(), discord.is_some()).await {
            Ok(services) => services,
            Err(NotStarted::Shown) => {
                starts.take_back();
                std::process::exit(0)
            }
            Err(NotStarted::Failed(error)) => {
                startup::report(context, error);
                std::process::exit(1);
            }
        };
    if let Some(client_id) = discord {
        presence::start(
            client_id,
            &services.settings,
            services.instances.clone(),
            services.sessions.clone(),
        );
    }
    let skin_files = native_skin::NativeSkinFiles::default();
    let content_files = native_content::NativeContentFiles::new(services.picked.clone());
    let lifecycle = DesktopLifecycle::new(&services);
    let transport = services.server.bootstrap();
    if let Err(error) = bootstrap::confine_content_policy(context.config_mut(), &transport.base_url)
    {
        return give_up(&services, &error).await;
    }
    let bootstrap = match DesktopBootstrap::new(transport, dev_origin.as_deref()) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            return give_up(&services, &error).await;
        }
    };
    let webview_directory = services.profile_root.join("webview");
    if let Err(error) = tokio::fs::create_dir_all(&webview_directory).await {
        return give_up(&services, &error).await;
    }

    let setup_bootstrap = bootstrap.clone();
    let setup_lifecycle = lifecycle.clone();
    let profile_root = services.profile_root.clone();
    let setup_updates = services.updates.clone();
    let setup_tasks = services.tasks.clone();
    let setup_telemetry = services.telemetry.clone();
    let setup_sessions = services.sessions.clone();
    let event_lifecycle = lifecycle.clone();
    let event_bootstrap = bootstrap.clone();
    let event_skin_files = skin_files.clone();
    let event_content_files = content_files.clone();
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
        .invoke_handler(tauri::generate_handler![
            auth::microsoft_sign_in,
            native_skin::pick_skin_file,
            native_skin::save_skin_png,
            native_content::pick_content_files,
            native_import::choose_import_folder,
            bootstrap::api_transport_bootstrap,
            window::desktop_chrome,
            window::open_link,
            window::window_minimize,
            window::window_toggle_maximize,
            window::window_is_maximized,
            window::window_start_dragging,
            lifecycle::window_close,
            lifecycle::app_restart,
            lifecycle::edits_saved,
            #[cfg(debug_assertions)]
            reset::app_reset,
        ]);
    #[cfg(debug_assertions)]
    let builder = builder.manage(reset::Request(
        services.profile_root.join(axial_app::profile::RESET),
    ));
    let app = builder
        .on_window_event(move |window, event| {
            if window.label() != crate::window::MAIN_WINDOW || event_lifecycle.may_exit() {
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
                setup_sessions.clone(),
                starts,
            );
            if window::build_main_window(
                app.handle(),
                &window_config,
                webview_directory,
                setup_bootstrap,
            )
            .is_err()
            {
                setup_telemetry.report_startup_failure();
                lifecycle::report_window_startup_failure(app.handle().clone(), setup_lifecycle);
                return Ok(());
            }
            window::answer_later_starts(app.handle().clone(), profile_root, setup_lifecycle);
            #[cfg(target_os = "macos")]
            window::bring_games_to_front(setup_sessions);
            Ok(())
        })
        .build(context);
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            return give_up(&services, &error).await;
        }
    };
    #[cfg(target_os = "macos")]
    let termination = match termination::install(app.handle()) {
        Ok(guard) => guard,
        Err(error) => return give_up(&services, &error).await,
    };
    let restart_environment = app.env();
    let exit_lifecycle = lifecycle.clone();
    let exit_code = app.run_return(move |app, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !exit_lifecycle.may_exit() {
                api.prevent_exit();
                request_close(app.clone(), exit_lifecycle.clone());
                return;
            }
            #[cfg(target_os = "macos")]
            termination::answer();
        }
    });
    #[cfg(target_os = "macos")]
    drop(termination);
    if exit_code != 0 {
        services.telemetry.report_startup_failure();
        lifecycle.stop_server().await;
    }
    if lifecycle.restarts() {
        tauri::process::restart(&restart_environment);
    }
    // Nothing is taken apart first: the next start copes with that anyway.
    std::process::exit(exit_code)
}

/// Axial has its services, but no window.
async fn give_up(
    services: &DesktopServices,
    error: &dyn std::fmt::Display,
) -> Result<(), Box<dyn std::error::Error>> {
    tracing::error!(%error, "Axial could not start");
    services.telemetry.report_startup_failure();
    let _ = services.server.shutdown().await;
    std::process::exit(1)
}

/// Poisoning never discards retained ownership; the guarded state stays authoritative.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn request_close(app: tauri::AppHandle, lifecycle: DesktopLifecycle) {
    tokio::spawn(async move { lifecycle.end(app, Ending::Close).await });
}
