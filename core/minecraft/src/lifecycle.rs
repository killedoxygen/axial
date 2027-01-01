use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleChannel {
    Stable,
    Preview,
    Experimental,
    Legacy,
    #[default]
    Unknown,
}
