use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigEnvVar {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigBeforeLaunch {
    pub kind: String,
    pub config_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigCompound {
    pub configs: Vec<i32>,
    pub parallel: bool,
}

impl Default for RunConfigCompound {
    fn default() -> Self {
        Self {
            configs: Vec::new(),
            parallel: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigurationInfo {
    pub id: i32,
    pub folder_id: i32,
    pub name: String,
    pub command: String,
    pub sort_order: i32,
    pub run_local: bool,
    pub kind: String,
    pub args: String,
    pub working_dir: String,
    pub env: Vec<RunConfigEnvVar>,
    pub allow_parallel: bool,
    pub open_tool_window: bool,
    pub package_manager: Option<String>,
    pub package_json: Option<String>,
    pub before_launch: Vec<RunConfigBeforeLaunch>,
    pub compound: RunConfigCompound,
    pub temporary: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Fields accepted when creating or updating a run configuration. Every field
/// is optional so an older caller (or a partial update) keeps the defaults /
/// current values.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigInput {
    pub name: Option<String>,
    pub command: Option<String>,
    pub run_local: Option<bool>,
    pub sort_order: Option<i32>,
    pub kind: Option<String>,
    pub args: Option<String>,
    pub working_dir: Option<String>,
    pub env: Option<Vec<RunConfigEnvVar>>,
    pub allow_parallel: Option<bool>,
    pub open_tool_window: Option<bool>,
    pub package_manager: Option<String>,
    pub package_json: Option<String>,
    pub before_launch: Option<Vec<RunConfigBeforeLaunch>>,
    pub compound: Option<RunConfigCompound>,
    pub temporary: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigPackageScript {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConfigPackageScripts {
    pub package_manager: String,
    pub scripts: Vec<RunConfigPackageScript>,
}
