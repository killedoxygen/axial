//! Requests to play by their key. A client that lost the reply asks with the
//! same key again and learns what became of that one attempt.

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct LaunchRequest {
    pub instance_id: InstanceId,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_play: Option<crate::launch::QuickPlay>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub max_memory_mb: Option<i32>,
    #[serde(default)]
    pub min_memory_mb: Option<i32>,
    #[serde(default)]
    pub client_started_at_ms: Option<i64>,
    #[serde(default)]
    pub intent_key: Option<String>,
}

impl LaunchRequest {
    pub fn validate(&self) -> Result<(), LaunchError> {
        if let Some(target) = &self.quick_play {
            if self.version_id.as_ref().is_none_or(String::is_empty) {
                return Err(LaunchError::InvalidRequest);
            }
            target.arguments()?;
        }
        if let Some(key) = &self.intent_key {
            validate_intent_key(key)?;
        }
        if let Some(name) = &self.username {
            if !name.trim().is_empty() {
                crate::settings::validate_username(name.trim())
                    .map_err(|_| LaunchError::InvalidUsername)?;
            }
        }
        for memory in [self.max_memory_mb, self.min_memory_mb]
            .into_iter()
            .flatten()
        {
            if !(0..=1024 * 1024).contains(&memory) {
                return Err(LaunchError::InvalidMemory);
            }
        }
        if self.client_started_at_ms.is_some_and(|value| value < 0) {
            return Err(LaunchError::InvalidRequest);
        }
        Ok(())
    }

    pub(super) fn same_effect(&self, other: &Self) -> bool {
        self.instance_id == other.instance_id
            && self.version_id == other.version_id
            && self.quick_play == other.quick_play
            && self.username == other.username
            && self.max_memory_mb == other.max_memory_mb
            && self.min_memory_mb == other.min_memory_mb
    }
}

pub(super) fn validate_intent_key(key: &str) -> Result<(), LaunchError> {
    let id = uuid::Uuid::parse_str(key).map_err(|_| LaunchError::InvalidIntent)?;
    if id.is_nil() || id.to_string() != key {
        return Err(LaunchError::InvalidIntent);
    }
    Ok(())
}

/// An accepted session is its latest observation.
#[derive(Clone, Debug, Serialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LaunchIntentView {
    Preparing,
    Accepted { session: SessionSnapshot },
    Rejected { error: String, code: LaunchError },
}

impl From<LaunchError> for LaunchIntentView {
    fn from(code: LaunchError) -> Self {
        Self::Rejected {
            error: code.to_string(),
            code,
        }
    }
}

struct Attempt {
    request: LaunchRequest,
    status: watch::Receiver<LaunchIntentView>,
}

#[derive(Clone, Default)]
pub(super) struct LaunchIntents {
    attempts: Arc<Mutex<BTreeMap<String, Attempt>>>,
}

/// The right to answer an attempt. Whatever drops it without one has failed.
pub(super) struct Intent(watch::Sender<LaunchIntentView>);

impl Intent {
    pub(super) fn settle(self, result: Result<SessionSnapshot, LaunchError>) {
        self.0.send_replace(match result {
            Ok(session) => LaunchIntentView::Accepted { session },
            Err(error) => error.into(),
        });
    }
}

impl Drop for Intent {
    fn drop(&mut self) {
        self.0.send_if_modified(|status| {
            let is_open = matches!(status, LaunchIntentView::Preparing);
            if is_open {
                *status = LaunchError::PreparationFailed.into();
            }
            is_open
        });
    }
}

impl LaunchIntents {
    /// The attempt of this key, and the right to answer it if it is new.
    pub(super) fn reserve(
        &self,
        request: &LaunchRequest,
    ) -> Result<(watch::Receiver<LaunchIntentView>, Option<Intent>), LaunchError> {
        request.validate()?;
        let key = request
            .intent_key
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut attempts = self.lock();
        if let Some(attempt) = attempts.get(&key) {
            if !request.same_effect(&attempt.request) {
                return Err(LaunchError::IntentConflict);
            }
            return Ok((attempt.status.clone(), None));
        }
        let (intent, status) = watch::channel(LaunchIntentView::Preparing);
        let attempt = Attempt {
            request: request.clone(),
            status: status.clone(),
        };
        attempts.insert(key, attempt);
        Ok((status, Some(Intent(intent))))
    }

    pub(super) fn get(&self, key: &str) -> Result<Option<LaunchIntentView>, LaunchError> {
        validate_intent_key(key)?;
        let attempts = self.lock();
        Ok(attempts
            .get(key)
            .map(|attempt| attempt.status.borrow().clone()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Attempt>> {
        self.attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}
