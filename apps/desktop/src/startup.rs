//! Says why Axial could not start. Closing it always works.
use axial_api::StartupError;
use tauri::{WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

pub async fn report(context: tauri::Context<tauri::Wry>, error: StartupError) -> String {
    let message = error.to_string();
    tracing::error!(error = %message, "Desktop startup failed");
    // What cannot be left in order now is up to the next start. It aborts the
    // process when it is dropped, so it stays until the end.
    tokio::task::spawn_blocking(move || {
        if let Err(retained) = error.try_preserve() {
            std::mem::forget(retained);
        }
    });
    let page = failure_page(&message);
    let dialog = message.clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol("axial-startup", move |_, _| {
            tauri::http::Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .header("Cache-Control", "no-store")
                .header("Content-Security-Policy", "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'")
                .body(page.clone().into_bytes())
                .expect("startup response uses constant valid headers")
        })
        .setup(move |app| {
            // This window has no native capability or domain connection.
            let window = WebviewWindowBuilder::new(app, "startup-error", WebviewUrl::CustomProtocol(
                tauri::Url::parse("axial-startup://localhost/").expect("fixed startup URL"),
            ))
                .title("Axial could not start")
                .inner_size(560.0, 300.0)
                .resizable(false)
                .center()
                .on_navigation(startup_navigation_allowed)
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .build();
            if window.is_err() {
                tracing::error!("Could not open the startup error window; using native error dialog");
                let handle = app.handle().clone();
                app.dialog()
                    .message(dialog)
                    .title("Axial could not start")
                    .kind(MessageDialogKind::Error)
                    .show(move |_| handle.exit(1));
            }
            Ok(())
        })
        .build(context);
    match app {
        Ok(app) => {
            app.run_return(|_, _| {});
        }
        Err(_) => tracing::error!("Could not open the startup error window"),
    }
    message
}

fn startup_navigation_allowed(url: &tauri::Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            (url.scheme(), url.host_str()),
            ("axial-startup", Some("localhost")) | ("http", Some("axial-startup.localhost"))
        )
}

fn failure_page(message: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>html{{color-scheme:light dark}}body{{font:14px/1.5 system-ui,sans-serif;margin:32px;background:Canvas;color:CanvasText}}h1{{font-size:22px;line-height:1.2;margin:0 0 16px}}p{{overflow-wrap:anywhere}}#status{{margin-top:24px}}</style><title>Axial could not start</title></head><body><h1>Axial could not start</h1><p>{}</p><p id="status" role="status">Close this window, then try opening Axial again.</p></body></html>"#,
        escape_html(message),
    )
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_error_surface_cannot_navigate_to_the_main_app_or_remote_content() {
        for raw in [
            "axial-startup://localhost/",
            "http://axial-startup.localhost/",
        ] {
            assert!(startup_navigation_allowed(&tauri::Url::parse(raw).unwrap()));
        }
        for raw in [
            "tauri://localhost/",
            "https://example.com/",
            "http://127.0.0.1:1234/",
            "axial-startup://user@localhost/",
            "axial-startup://localhost.evil/",
        ] {
            assert!(
                !startup_navigation_allowed(&tauri::Url::parse(raw).unwrap()),
                "{raw}"
            );
        }
    }
}
