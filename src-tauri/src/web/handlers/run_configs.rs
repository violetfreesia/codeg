use std::sync::Arc;

use axum::{extract::Extension, Json};
use serde::Deserialize;

use crate::app_error::AppCommandError;
use crate::app_state::AppState;
use crate::db::service::run_config_service;
use crate::models::{
    RunConfigInput, RunConfigPackageScripts, RunConfigurationInfo,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRunConfigsParams {
    pub folder_id: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRunConfigParams {
    pub folder_id: i32,
    pub input: RunConfigInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRunConfigParams {
    pub id: i32,
    pub input: RunConfigInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRunConfigParams {
    pub id: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReorderRunConfigsParams {
    pub folder_id: i32,
    pub ids: Vec<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageScriptsParams {
    pub folder_id: i32,
    pub package_json: Option<String>,
}

pub async fn run_configs_list(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<ListRunConfigsParams>,
) -> Result<Json<Vec<RunConfigurationInfo>>, AppCommandError> {
    let list = run_config_service::list_by_folder(&state.db.conn, params.folder_id)
        .await
        .map_err(AppCommandError::from)?;
    Ok(Json(list))
}

pub async fn run_configs_create(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<CreateRunConfigParams>,
) -> Result<Json<RunConfigurationInfo>, AppCommandError> {
    let created = run_config_service::create(&state.db.conn, params.folder_id, params.input)
        .await
        .map_err(AppCommandError::from)?;
    Ok(Json(created))
}

pub async fn run_configs_update(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<UpdateRunConfigParams>,
) -> Result<Json<RunConfigurationInfo>, AppCommandError> {
    let updated = run_config_service::update(&state.db.conn, params.id, params.input)
        .await
        .map_err(AppCommandError::from)?;
    Ok(Json(updated))
}

pub async fn run_configs_delete(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<DeleteRunConfigParams>,
) -> Result<Json<()>, AppCommandError> {
    run_config_service::delete(&state.db.conn, params.id)
        .await
        .map_err(AppCommandError::from)?;
    Ok(Json(()))
}

pub async fn run_configs_reorder(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<ReorderRunConfigsParams>,
) -> Result<Json<()>, AppCommandError> {
    run_config_service::reorder(&state.db.conn, params.folder_id, params.ids)
        .await
        .map_err(AppCommandError::from)?;
    Ok(Json(()))
}

pub async fn run_configs_package_scripts(
    Extension(state): Extension<Arc<AppState>>,
    Json(params): Json<PackageScriptsParams>,
) -> Result<Json<RunConfigPackageScripts>, AppCommandError> {
    let scripts = run_config_service::package_scripts(
        &state.db.conn,
        params.folder_id,
        params.package_json,
    )
    .await
    .map_err(AppCommandError::from)?;
    Ok(Json(scripts))
}
