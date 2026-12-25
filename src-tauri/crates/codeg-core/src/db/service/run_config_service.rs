use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait,
    ActiveValue::{NotSet, Set},
    ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, IntoActiveModel,
    QueryFilter, QueryOrder, Statement,
};

use crate::db::entities::{folder, folder_command, run_config_settings};
use crate::db::error::DbError;
use crate::models::{
    RunConfigBeforeLaunch, RunConfigCompound, RunConfigEnvVar, RunConfigInput,
    RunConfigPackageScript, RunConfigPackageScripts, RunConfigurationInfo,
};

const VALID_KINDS: [&str; 3] = ["shell", "npm", "compound"];
const VALID_PACKAGE_MANAGERS: [&str; 5] = ["auto", "pnpm", "npm", "yarn", "bun"];

#[derive(Clone)]
struct SettingsValues {
    kind: String,
    args: String,
    working_dir: String,
    env: Vec<RunConfigEnvVar>,
    allow_parallel: bool,
    open_tool_window: bool,
    package_manager: Option<String>,
    package_json: Option<String>,
    before_launch: Vec<RunConfigBeforeLaunch>,
    compound: RunConfigCompound,
    temporary: bool,
}

impl Default for SettingsValues {
    fn default() -> Self {
        Self {
            kind: "shell".to_string(),
            args: String::new(),
            working_dir: String::new(),
            env: Vec::new(),
            allow_parallel: false,
            open_tool_window: true,
            package_manager: None,
            package_json: None,
            before_launch: Vec::new(),
            compound: RunConfigCompound::default(),
            temporary: false,
        }
    }
}

fn parse_env(raw: &str) -> Vec<RunConfigEnvVar> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn parse_before_launch(raw: &str) -> Vec<RunConfigBeforeLaunch> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn parse_compound(raw: &str) -> RunConfigCompound {
    if raw.trim().is_empty() {
        return RunConfigCompound::default();
    }
    serde_json::from_str(raw).unwrap_or_default()
}

fn normalize_opt(value: Option<String>) -> Option<String> {
    value.and_then(|v| {
        let trimmed = v.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

impl SettingsValues {
    fn from_model(m: &run_config_settings::Model) -> Self {
        Self {
            kind: m.kind.clone(),
            args: m.args.clone(),
            working_dir: m.working_dir.clone(),
            env: parse_env(&m.env_json),
            allow_parallel: m.allow_parallel,
            open_tool_window: m.open_tool_window,
            package_manager: m.package_manager.clone(),
            package_json: m.package_json.clone(),
            before_launch: parse_before_launch(&m.before_launch_json),
            compound: parse_compound(&m.compound_json),
            temporary: m.temporary,
        }
    }

    fn apply(&mut self, input: &RunConfigInput) {
        if let Some(v) = &input.kind {
            self.kind = v.clone();
        }
        if let Some(v) = &input.args {
            self.args = v.clone();
        }
        if let Some(v) = &input.working_dir {
            self.working_dir = v.clone();
        }
        if let Some(v) = &input.env {
            self.env = v.clone();
        }
        if let Some(v) = input.allow_parallel {
            self.allow_parallel = v;
        }
        if let Some(v) = input.open_tool_window {
            self.open_tool_window = v;
        }
        if let Some(v) = &input.package_manager {
            self.package_manager = normalize_opt(Some(v.clone()));
        }
        if let Some(v) = &input.package_json {
            self.package_json = normalize_opt(Some(v.clone()));
        }
        if let Some(v) = &input.before_launch {
            self.before_launch = v.clone();
        }
        if let Some(v) = &input.compound {
            self.compound = v.clone();
        }
        if let Some(v) = input.temporary {
            self.temporary = v;
        }
    }

    fn validate(&self, name: &str, command: &str) -> Result<(), DbError> {
        if name.trim().is_empty() {
            return Err(DbError::Validation(
                "run configuration name cannot be empty".to_string(),
            ));
        }
        if !VALID_KINDS.contains(&self.kind.as_str()) {
            return Err(DbError::Validation(format!(
                "unknown run configuration kind: {}",
                self.kind
            )));
        }
        if self.kind != "compound" && command.trim().is_empty() {
            return Err(DbError::Validation(
                "run configuration command cannot be empty".to_string(),
            ));
        }
        if let Some(pm) = &self.package_manager {
            if !VALID_PACKAGE_MANAGERS.contains(&pm.as_str()) {
                return Err(DbError::Validation(format!(
                    "unknown package manager: {pm}"
                )));
            }
        }
        for row in &self.env {
            if !is_valid_env_key(&row.key) {
                return Err(DbError::Validation(format!(
                    "invalid environment variable name: {}",
                    row.key
                )));
            }
        }
        Ok(())
    }

    fn env_json(&self) -> Result<String, DbError> {
        serde_json::to_string(&self.env)
            .map_err(|e| DbError::Validation(format!("env json: {e}")))
    }

    fn before_launch_json(&self) -> Result<String, DbError> {
        serde_json::to_string(&self.before_launch)
            .map_err(|e| DbError::Validation(format!("before launch json: {e}")))
    }

    fn compound_json(&self) -> Result<String, DbError> {
        serde_json::to_string(&self.compound)
            .map_err(|e| DbError::Validation(format!("compound json: {e}")))
    }

    fn to_active(&self, command_id: i32) -> Result<run_config_settings::ActiveModel, DbError> {
        Ok(run_config_settings::ActiveModel {
            command_id: Set(command_id),
            kind: Set(self.kind.clone()),
            args: Set(self.args.clone()),
            working_dir: Set(self.working_dir.clone()),
            env_json: Set(self.env_json()?),
            allow_parallel: Set(self.allow_parallel),
            open_tool_window: Set(self.open_tool_window),
            package_manager: Set(self.package_manager.clone()),
            package_json: Set(self.package_json.clone()),
            before_launch_json: Set(self.before_launch_json()?),
            compound_json: Set(self.compound_json()?),
            temporary: Set(self.temporary),
        })
    }

    fn to_info(&self, command: &folder_command::Model) -> RunConfigurationInfo {
        RunConfigurationInfo {
            id: command.id,
            folder_id: command.folder_id,
            name: command.name.clone(),
            command: command.command.clone(),
            sort_order: command.sort_order,
            run_local: command.run_local,
            kind: self.kind.clone(),
            args: self.args.clone(),
            working_dir: self.working_dir.clone(),
            env: self.env.clone(),
            allow_parallel: self.allow_parallel,
            open_tool_window: self.open_tool_window,
            package_manager: self.package_manager.clone(),
            package_json: self.package_json.clone(),
            before_launch: self.before_launch.clone(),
            compound: self.compound.clone(),
            temporary: self.temporary,
            created_at: command.created_at,
            updated_at: command.updated_at,
        }
    }
}

pub fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn info_from_parts(
    command: folder_command::Model,
    settings: Option<run_config_settings::Model>,
) -> RunConfigurationInfo {
    let values = settings
        .as_ref()
        .map(SettingsValues::from_model)
        .unwrap_or_default();
    values.to_info(&command)
}

#[codeg_macros::boxed_async]
pub async fn list_by_folder(
    conn: &DatabaseConnection,
    folder_id: i32,
) -> Result<Vec<RunConfigurationInfo>, DbError> {
    let commands = folder_command::Entity::find()
        .filter(folder_command::Column::FolderId.eq(folder_id))
        .order_by_asc(folder_command::Column::SortOrder)
        .order_by_asc(folder_command::Column::Id)
        .all(conn)
        .await?;
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i32> = commands.iter().map(|c| c.id).collect();
    let settings = run_config_settings::Entity::find()
        .filter(run_config_settings::Column::CommandId.is_in(ids))
        .all(conn)
        .await?;
    let mut by_id: HashMap<i32, run_config_settings::Model> = settings
        .into_iter()
        .map(|s| (s.command_id, s))
        .collect();
    Ok(commands
        .into_iter()
        .map(|c| {
            let s = by_id.remove(&c.id);
            info_from_parts(c, s)
        })
        .collect())
}

async fn get_info(conn: &DatabaseConnection, id: i32) -> Result<RunConfigurationInfo, DbError> {
    let command = folder_command::Entity::find_by_id(id)
        .one(conn)
        .await?
        .ok_or_else(|| DbError::NotFound(format!("FolderCommand {id}")))?;
    let settings = run_config_settings::Entity::find_by_id(id)
        .one(conn)
        .await?;
    Ok(info_from_parts(command, settings))
}

#[codeg_macros::boxed_async]
pub async fn create(
    conn: &DatabaseConnection,
    folder_id: i32,
    input: RunConfigInput,
) -> Result<RunConfigurationInfo, DbError> {
    let mut values = SettingsValues::default();
    values.apply(&input);
    let name = input.name.clone().unwrap_or_default();
    let command = input.command.clone().unwrap_or_default();
    values.validate(&name, &command)?;

    let now = Utc::now();
    let max_order = folder_command::Entity::find()
        .filter(folder_command::Column::FolderId.eq(folder_id))
        .order_by_desc(folder_command::Column::SortOrder)
        .one(conn)
        .await?
        .map(|m| m.sort_order)
        .unwrap_or(-1);

    let active = folder_command::ActiveModel {
        id: NotSet,
        folder_id: Set(folder_id),
        name: Set(name),
        command: Set(command),
        sort_order: Set(max_order + 1),
        run_local: Set(input.run_local.unwrap_or(false)),
        created_at: Set(now),
        updated_at: Set(now),
    };
    let saved = active.insert(conn).await?;
    if let Err(err) = values.to_active(saved.id)?.insert(conn).await {
        let _ = folder_command::Entity::delete_by_id(saved.id)
            .exec(conn)
            .await;
        return Err(err.into());
    }
    get_info(conn, saved.id).await
}

#[codeg_macros::boxed_async]
pub async fn update(
    conn: &DatabaseConnection,
    id: i32,
    input: RunConfigInput,
) -> Result<RunConfigurationInfo, DbError> {
    let row = folder_command::Entity::find_by_id(id)
        .one(conn)
        .await?
        .ok_or_else(|| DbError::NotFound(format!("FolderCommand {id}")))?;
    let existing_settings = run_config_settings::Entity::find_by_id(id)
        .one(conn)
        .await?;
    let mut values = existing_settings
        .as_ref()
        .map(SettingsValues::from_model)
        .unwrap_or_default();
    values.apply(&input);

    let name = input.name.clone().unwrap_or_else(|| row.name.clone());
    let command = input
        .command
        .clone()
        .unwrap_or_else(|| row.command.clone());
    values.validate(&name, &command)?;

    let mut active = row.into_active_model();
    active.name = Set(name);
    active.command = Set(command);
    if let Some(order) = input.sort_order {
        active.sort_order = Set(order);
    }
    if let Some(run_local) = input.run_local {
        active.run_local = Set(run_local);
    }
    active.updated_at = Set(Utc::now());
    active.update(conn).await?;

    match existing_settings {
        Some(existing) => {
            let mut model = existing.into_active_model();
            model.kind = Set(values.kind.clone());
            model.args = Set(values.args.clone());
            model.working_dir = Set(values.working_dir.clone());
            model.env_json = Set(values.env_json()?);
            model.allow_parallel = Set(values.allow_parallel);
            model.open_tool_window = Set(values.open_tool_window);
            model.package_manager = Set(values.package_manager.clone());
            model.package_json = Set(values.package_json.clone());
            model.before_launch_json = Set(values.before_launch_json()?);
            model.compound_json = Set(values.compound_json()?);
            model.temporary = Set(values.temporary);
            model.update(conn).await?;
        }
        None => {
            values.to_active(id)?.insert(conn).await?;
        }
    }
    get_info(conn, id).await
}

#[codeg_macros::boxed_async]
pub async fn delete(conn: &DatabaseConnection, id: i32) -> Result<(), DbError> {
    run_config_settings::Entity::delete_by_id(id)
        .exec(conn)
        .await?;
    folder_command::Entity::delete_by_id(id).exec(conn).await?;
    Ok(())
}

#[codeg_macros::boxed_async]
pub async fn reorder(
    conn: &DatabaseConnection,
    folder_id: i32,
    ids: Vec<i32>,
) -> Result<(), DbError> {
    if ids.is_empty() {
        return Ok(());
    }
    let now = Utc::now();
    let now_str = now.format("%Y-%m-%d %H:%M:%S %:z").to_string();
    let case_expr = ids
        .iter()
        .enumerate()
        .map(|(idx, id)| format!("WHEN {} THEN {}", id, idx))
        .collect::<Vec<_>>()
        .join(" ");
    let id_list = ids
        .iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE folder_command SET sort_order = CASE id {case_expr} END, updated_at = '{now_str}' WHERE folder_id = {folder_id} AND id IN ({id_list})"
    );
    conn.execute_raw(Statement::from_string(DbBackend::Sqlite, sql))
        .await?;
    Ok(())
}

fn detect_package_manager(dirs: &[&Path]) -> &'static str {
    let mut has_yarn = false;
    let mut has_bun = false;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                continue;
            };
            match name.as_str() {
                "pnpm-lock.yaml" => return "pnpm",
                "yarn.lock" => has_yarn = true,
                "bun.lockb" | "bun.lock" => has_bun = true,
                _ => {}
            }
        }
    }
    if has_yarn {
        "yarn"
    } else if has_bun {
        "bun"
    } else {
        "npm"
    }
}

fn read_package_scripts_sync(
    folder_path: &str,
    package_json: Option<&str>,
) -> Result<RunConfigPackageScripts, DbError> {
    let folder_dir = Path::new(folder_path);
    let package_path: PathBuf = match package_json.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
        Some(p) => folder_dir.join(p),
        None => folder_dir.join("package.json"),
    };
    let content = std::fs::read_to_string(&package_path).map_err(|e| {
        DbError::Validation(format!("cannot read {}: {e}", package_path.display()))
    })?;
    let json: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| DbError::Validation(format!("invalid package.json: {e}")))?;
    let package_dir = package_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| folder_dir.to_path_buf());
    let package_manager = detect_package_manager(&[package_dir.as_path(), folder_dir]).to_string();
    let mut scripts: Vec<RunConfigPackageScript> = json
        .get("scripts")
        .and_then(|s| s.as_object())
        .map(|map| {
            map.iter()
                .filter(|(name, value)| !name.trim().is_empty() && value.is_string())
                .map(|(name, _)| RunConfigPackageScript {
                    name: name.clone(),
                    command: format!("{package_manager} run {name}"),
                })
                .collect()
        })
        .unwrap_or_default();
    scripts.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(RunConfigPackageScripts {
        package_manager,
        scripts,
    })
}

#[codeg_macros::boxed_async]
pub async fn package_scripts(
    conn: &DatabaseConnection,
    folder_id: i32,
    package_json: Option<String>,
) -> Result<RunConfigPackageScripts, DbError> {
    let folder = folder::Entity::find_by_id(folder_id)
        .one(conn)
        .await?
        .ok_or_else(|| DbError::NotFound(format!("Folder {folder_id}")))?;
    let folder_path = folder.path.clone();
    tokio::task::spawn_blocking(move || {
        read_package_scripts_sync(&folder_path, package_json.as_deref())
    })
    .await
    .map_err(|e| DbError::Migration(format!("package scripts task failed: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::service::folder_command_service;
    use crate::db::test_helpers::{fresh_in_memory_db, seed_folder};

    fn input(name: &str, command: &str) -> RunConfigInput {
        RunConfigInput {
            name: Some(name.to_string()),
            command: Some(command.to_string()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn legacy_folder_commands_list_as_shell_configs_with_defaults() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        folder_command_service::create(&db.conn, folder_id, "dev", "pnpm dev", false)
            .await
            .unwrap();
        let list = list_by_folder(&db.conn, folder_id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, "shell");
        assert_eq!(list[0].args, "");
        assert!(list[0].open_tool_window);
        assert!(!list[0].temporary);
        assert!(list[0].compound.configs.is_empty());
    }

    #[tokio::test]
    async fn create_update_and_delete_round_trip() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let created = create(
            &db.conn,
            folder_id,
            RunConfigInput {
                name: Some("web".into()),
                command: Some("dev".into()),
                kind: Some("npm".into()),
                args: Some("-- --port 3000".into()),
                working_dir: Some("$PROJECT_DIR$/web".into()),
                env: Some(vec![RunConfigEnvVar {
                    key: "API_URL".into(),
                    value: "http://localhost:8080".into(),
                }]),
                allow_parallel: Some(true),
                open_tool_window: Some(false),
                package_manager: Some("pnpm".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(created.kind, "npm");
        assert_eq!(created.env.len(), 1);
        assert!(created.allow_parallel);
        assert!(!created.open_tool_window);

        let updated = update(
            &db.conn,
            created.id,
            RunConfigInput {
                name: Some("web2".into()),
                args: Some("--port 4000".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(updated.name, "web2");
        assert_eq!(updated.command, "dev");
        assert_eq!(updated.args, "--port 4000");
        assert_eq!(updated.env[0].key, "API_URL");

        delete(&db.conn, created.id).await.unwrap();
        let list = list_by_folder(&db.conn, folder_id).await.unwrap();
        assert!(list.is_empty());
        assert!(run_config_settings::Entity::find_by_id(created.id)
            .one(&db.conn)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn validation_rejects_bad_input() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let bad_kind = create(
            &db.conn,
            folder_id,
            RunConfigInput {
                kind: Some("docker".into()),
                ..input("x", "echo x")
            },
        )
        .await;
        assert!(matches!(bad_kind, Err(DbError::Validation(_))));
        let bad_env = create(
            &db.conn,
            folder_id,
            RunConfigInput {
                env: Some(vec![RunConfigEnvVar {
                    key: "1BAD".into(),
                    value: "x".into(),
                }]),
                ..input("x", "echo x")
            },
        )
        .await;
        assert!(matches!(bad_env, Err(DbError::Validation(_))));
        let empty_command = create(&db.conn, folder_id, input("x", "  ")).await;
        assert!(matches!(empty_command, Err(DbError::Validation(_))));
        let compound = create(
            &db.conn,
            folder_id,
            RunConfigInput {
                kind: Some("compound".into()),
                compound: Some(RunConfigCompound {
                    configs: vec![1],
                    parallel: false,
                }),
                ..input("all", "")
            },
        )
        .await
        .unwrap();
        assert_eq!(compound.kind, "compound");
    }

    #[tokio::test]
    async fn package_scripts_reads_scripts_and_detects_pnpm() {
        let db = fresh_in_memory_db().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"x","scripts":{"dev":"next dev","build":"next build"}}"#,
        )
        .unwrap();
        let folder_id = seed_folder(&db, dir.path().to_str().unwrap()).await;
        let scripts = package_scripts(&db.conn, folder_id, None).await.unwrap();
        assert_eq!(scripts.package_manager, "pnpm");
        assert_eq!(scripts.scripts.len(), 2);
        assert_eq!(scripts.scripts[0].name, "build");
        assert_eq!(scripts.scripts[0].command, "pnpm run build");
    }
}
