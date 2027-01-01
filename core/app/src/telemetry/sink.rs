use super::event::QueuedEvent;
use serde_json::json;
use std::{borrow::Cow, time::Duration};
use url::{Host, Url};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
pub const DEFAULT_COLLECTOR: &str = "https://eu.i.posthog.com";

/// A short label without anything that could identify somebody.
pub struct TelemetryEnvironment(Cow<'static, str>);

impl TelemetryEnvironment {
    pub const DEVELOPMENT: Self = Self(Cow::Borrowed("dev"));
    pub const PRODUCTION: Self = Self(Cow::Borrowed("production"));
    pub const TEST: Self = Self(Cow::Borrowed("test"));

    pub fn from_label(raw: &str) -> Option<Self> {
        let label = raw.trim().to_ascii_lowercase();
        let is_valid = (1..=32).contains(&label.len())
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        is_valid.then_some(Self(label.into()))
    }
}

/// Holds the key, so it has no Debug.
pub struct CollectorConfig {
    key: String,
    endpoint: Url,
    environment: TelemetryEnvironment,
    client: reqwest::Client,
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("invalid telemetry collector configuration")]
pub struct CollectorConfigurationError;

impl CollectorConfig {
    pub fn new(
        key: &str,
        host: &str,
        environment: TelemetryEnvironment,
    ) -> Result<Self, CollectorConfigurationError> {
        let key = key.trim();
        if !(8..=128).contains(&key.len())
            || !key.starts_with("phc_")
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(CollectorConfigurationError);
        }
        if host.len() > 2048 {
            return Err(CollectorConfigurationError);
        }
        let mut endpoint = Url::parse(host.trim()).map_err(|_| CollectorConfigurationError)?;
        let loopback = match endpoint.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            None => return Err(CollectorConfigurationError),
        };
        if !(endpoint.scheme() == "https" || endpoint.scheme() == "http" && loopback)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(CollectorConfigurationError);
        }
        endpoint.set_path(&format!("{}/batch/", endpoint.path().trim_end_matches('/')));
        let client = axial_minecraft::fetch::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| CollectorConfigurationError)?;
        Ok(Self {
            key: key.to_owned(),
            endpoint,
            environment,
            client,
        })
    }

    pub fn posthog(
        key: &str,
        environment: TelemetryEnvironment,
    ) -> Result<Self, CollectorConfigurationError> {
        Self::new(key, DEFAULT_COLLECTOR, environment)
    }

    pub(super) async fn send(&self, identity: &str, events: Vec<QueuedEvent>) -> bool {
        let body = json!({
            "api_key": self.key,
            "batch": events.into_iter().map(|event| event.batch_item(identity, &self.environment.0)).collect::<Vec<_>>(),
        });
        // Never log the answer, the error, the key or the address. A failure must
        // not send an event itself.
        self.client
            .post(self.endpoint.clone())
            .json(&body)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }
}
