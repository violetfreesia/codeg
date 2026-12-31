#[cfg(feature = "tauri-runtime")]
use std::collections::HashMap;

#[cfg(feature = "tauri-runtime")]
use crate::app_error::AppCommandError;
#[cfg(feature = "tauri-runtime")]
use crate::db::AppDatabase;
#[cfg(feature = "tauri-runtime")]
use crate::db::error::DbError;
#[cfg(feature = "tauri-runtime")]
use crate::db::service::run_config_service;
#[cfg(feature = "tauri-runtime")]
use crate::models::{RunConfigInput, RunConfigPackageScripts, RunConfigurationInfo};

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_list(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
) -> Result<Vec<RunConfigurationInfo>, DbError> {
    run_config_service::list_by_folder(&db.conn, folder_id).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_create(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    input: RunConfigInput,
) -> Result<RunConfigurationInfo, DbError> {
    run_config_service::create(&db.conn, folder_id, input).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_update(
    db: tauri::State<'_, AppDatabase>,
    id: i32,
    input: RunConfigInput,
) -> Result<RunConfigurationInfo, DbError> {
    run_config_service::update(&db.conn, id, input).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_delete(
    db: tauri::State<'_, AppDatabase>,
    id: i32,
) -> Result<(), DbError> {
    run_config_service::delete(&db.conn, id).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_reorder(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    ids: Vec<i32>,
) -> Result<(), DbError> {
    run_config_service::reorder(&db.conn, folder_id, ids).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_configs_package_scripts(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    package_json: Option<String>,
) -> Result<RunConfigPackageScripts, DbError> {
    run_config_service::package_scripts(&db.conn, folder_id, package_json).await
}

/// Run a configuration on this computer, detached, through the local shell
/// transport. Not routed in the web server (same boundary as
/// `run_local_command`).
#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn run_config_run_local(
    command: String,
    folder_path: Option<String>,
    remote_host: Option<String>,
    working_dir: Option<String>,
    env: Option<HashMap<String, String>>,
) -> Result<(), AppCommandError> {
    crate::commands::local_command::run_local_command_with_env(
        command,
        folder_path,
        remote_host,
        working_dir,
        env,
    )
    .await
}
