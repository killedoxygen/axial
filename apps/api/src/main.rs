#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "axial_api=info".into()),
        )
        .init();
    let origin = std::env::var("AXIAL_WEB_ORIGIN").ok();
    let services = match axial_api::start_browser(origin.as_deref()).await {
        Ok(services) => services,
        Err(error) => {
            tracing::error!(%error, "Axial could not start");
            std::process::exit(1);
        }
    };
    // The secret capability is available only through native IPC or an exact
    // admitted browser origin; it must never enter logs or command output.
    tracing::info!(base_url = %services.server.bootstrap().base_url, "replacement local API listening");
    let asked = tokio::select! {
        () = services.server.wait() => false,
        signal = tokio::signal::ctrl_c() => signal.is_ok(),
    };
    if !asked {
        services.telemetry.report_startup_failure();
    }
    if services.server.shutdown().await.is_err() {
        tracing::warn!("Closing before all work has ended");
    }
    std::process::exit(i32::from(!asked));
}
