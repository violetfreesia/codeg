use crate::db::error::DbError;
use crate::db::service::{app_metadata_service, folder_command_service};
#[cfg(feature = "tauri-runtime")]
use crate::db::AppDatabase;
use crate::models::FolderCommandInfo;
use sea_orm::DatabaseConnection;
use std::collections::HashSet;
use std::path::Path;
use tokio::sync::Mutex;

/// The `app_metadata` key under which a folder remembers which package.json
/// scripts were imported as its commands.
fn imported_scripts_key(folder_id: i32) -> String {
    format!("folder_command.imported_scripts.{folder_id}")
}

/// Serializes the package.json import, so two windows syncing one folder at
/// the same moment cannot both create the same script.
static SYNC_FOLDER_COMMANDS_LOCK: Mutex<()> = Mutex::const_new(());

pub(crate) fn load_package_scripts_as_commands(folder_path: &str) -> Vec<(String, String)> {
    let mut has_package_json = false;
    let mut has_pnpm_lock = false;
    let mut has_yarn_lock = false;
    let mut has_bun_lock = false;

    let entries = match std::fs::read_dir(folder_path) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    for entry in entries.flatten() {
        let Some(file_name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        match file_name.as_str() {
            "package.json" => has_package_json = true,
            "pnpm-lock.yaml" => has_pnpm_lock = true,
            "yarn.lock" => has_yarn_lock = true,
            "bun.lockb" | "bun.lock" => has_bun_lock = true,
            _ => {}
        }
    }

    if !has_package_json {
        return Vec::new();
    }

    let package_json_path = Path::new(folder_path).join("package.json");
    let package_json_content = match std::fs::read_to_string(package_json_path) {
        Ok(content) => content,
        Err(_) => return Vec::new(),
    };

    let package_json: serde_json::Value = match serde_json::from_str(&package_json_content) {
        Ok(value) => value,
        Err(_) => return Vec::new(),
    };

    let package_manager = if has_pnpm_lock {
        "pnpm"
    } else if has_yarn_lock {
        "yarn"
    } else if has_bun_lock {
        "bun"
    } else {
        "npm"
    };

    let mut commands = Vec::new();
    if let Some(scripts) = package_json.get("scripts").and_then(|s| s.as_object()) {
        for (script_name, script_value) in scripts {
            if script_name.trim().is_empty() || script_value.as_str().is_none() {
                continue;
            }
            commands.push((
                script_name.to_string(),
                format!("{package_manager} run {script_name}"),
            ));
        }
    }

    commands
}

/// Every command, `run_local` ones too: this app's own frontend is the only
/// caller here, and it knows that flag (unlike an older client of the HTTP
/// route, which `web::handlers::folder_commands` guards against).
#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn list_folder_commands(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
) -> Result<Vec<FolderCommandInfo>, DbError> {
    folder_command_service::list_by_folder(&db.conn, folder_id).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn create_folder_command(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    name: String,
    command: String,
    run_local: Option<bool>,
) -> Result<FolderCommandInfo, DbError> {
    folder_command_service::create(
        &db.conn,
        folder_id,
        &name,
        &command,
        run_local.unwrap_or(false),
    )
    .await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn update_folder_command(
    db: tauri::State<'_, AppDatabase>,
    id: i32,
    name: Option<String>,
    command: Option<String>,
    sort_order: Option<i32>,
    run_local: Option<bool>,
) -> Result<FolderCommandInfo, DbError> {
    folder_command_service::update(&db.conn, id, name, command, sort_order, run_local).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn delete_folder_command(
    db: tauri::State<'_, AppDatabase>,
    id: i32,
) -> Result<(), DbError> {
    folder_command_service::delete(&db.conn, id).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn reorder_folder_commands(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    ids: Vec<i32>,
) -> Result<(), DbError> {
    folder_command_service::reorder(&db.conn, folder_id, ids).await
}

#[cfg(feature = "tauri-runtime")]
#[cfg_attr(feature = "tauri-runtime", tauri::command)]
pub async fn bootstrap_folder_commands_from_package_json(
    db: tauri::State<'_, AppDatabase>,
    folder_id: i32,
    folder_path: String,
) -> Result<Vec<FolderCommandInfo>, DbError> {
    sync_folder_commands_from_package_json(&db.conn, folder_id, &folder_path).await
}

/// Import the folder's `package.json` scripts that are not commands yet, and
/// answer with every command the folder has afterwards.
///
/// This only ever adds. A command already there is left exactly as the user
/// left it (renamed, reworded, set to run on this computer), and a script
/// whose command was deleted is not brought back: [`imported_scripts_key`]
/// remembers what was imported, so a script the folder no longer shows is one
/// the user removed. What the ledger cannot tell apart is a script deleted
/// before it existed (a folder first imported by an older build) — the first
/// sync after the upgrade imports that one once.
pub(crate) async fn sync_folder_commands_from_package_json(
    conn: &DatabaseConnection,
    folder_id: i32,
    folder_path: &str,
) -> Result<Vec<FolderCommandInfo>, DbError> {
    let path = folder_path.to_string();
    let scripts = tokio::task::spawn_blocking(move || load_package_scripts_as_commands(&path))
        .await
        .map_err(|e| DbError::Migration(format!("bootstrap task failed: {e}")))?;

    // No package.json, no scripts, nothing readable: the folder's own commands
    // are the whole answer.
    if scripts.is_empty() {
        return folder_command_service::list_by_folder(conn, folder_id).await;
    }

    let _sync_guard = SYNC_FOLDER_COMMANDS_LOCK.lock().await;

    // Read both under the lock: a window that synced a moment ago may have
    // created the very script this one is about to.
    let latest = folder_command_service::list_by_folder(conn, folder_id).await?;
    let key = imported_scripts_key(folder_id);
    let mut imported = match app_metadata_service::get_value(conn, &key).await? {
        Some(raw) => serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default(),
        None => Vec::new(),
    };

    let present: HashSet<&str> = latest.iter().map(|c| c.name.as_str()).collect();
    let mut known: HashSet<String> = imported.iter().cloned().collect();
    let mut ledger_changed = false;
    let mut to_create: Vec<(String, String)> = Vec::new();
    for (name, command) in scripts {
        if present.contains(name.as_str()) {
            // Shown already — remember it as imported, so that deleting it
            // later reads as deliberate rather than as "never imported".
            if known.insert(name.clone()) {
                imported.push(name);
                ledger_changed = true;
            }
        } else if known.insert(name.clone()) {
            // Neither a command nor ever imported: a script added since the
            // folder's commands were first read.
            to_create.push((name.clone(), command));
            imported.push(name);
            ledger_changed = true;
        }
    }

    if !to_create.is_empty() {
        folder_command_service::create_many(conn, folder_id, &to_create).await?;
    }
    if ledger_changed {
        let raw = serde_json::to_string(&imported)
            .map_err(|e| DbError::Migration(format!("imported scripts ledger: {e}")))?;
        app_metadata_service::upsert_value(conn, &key, &raw).await?;
    }

    folder_command_service::list_by_folder(conn, folder_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_helpers::{fresh_in_memory_db, seed_folder};

    fn write_scripts(dir: &Path, scripts: &[(&str, &str)]) {
        let map: serde_json::Map<String, serde_json::Value> = scripts
            .iter()
            .map(|(name, body)| ((*name).to_string(), serde_json::Value::from(*body)))
            .collect();
        let json = serde_json::json!({ "name": "fixture", "scripts": map });
        std::fs::write(
            dir.join("package.json"),
            serde_json::to_string_pretty(&json).expect("package.json"),
        )
        .expect("write package.json");
    }

    /// A folder on disk whose scripts import as `pnpm run …`.
    fn package_folder(scripts: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n")
            .expect("lockfile");
        write_scripts(dir.path(), scripts);
        dir
    }

    fn names(commands: &[FolderCommandInfo]) -> Vec<&str> {
        commands.iter().map(|c| c.name.as_str()).collect()
    }

    fn ids(commands: &[FolderCommandInfo]) -> Vec<i32> {
        commands.iter().map(|c| c.id).collect()
    }

    #[tokio::test]
    async fn imports_a_script_added_after_the_first_import() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev")]);
        let path = dir.path().to_str().expect("utf-8 path");

        let first = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("first sync");
        assert_eq!(names(&first), ["dev"]);
        assert_eq!(first[0].command, "pnpm run dev");

        // The project's package.json gains a script; nothing else changes.
        write_scripts(
            dir.path(),
            &[("dev", "next dev"), ("ext:types", "node gen.mjs")],
        );
        let second = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("second sync");
        assert_eq!(names(&second), ["dev", "ext:types"]);
        assert_eq!(second[1].command, "pnpm run ext:types");
        assert_eq!(second[0].id, first[0].id, "the old command is untouched");

        // A sync that finds nothing new creates nothing.
        let third = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("third sync");
        assert_eq!(ids(&third), ids(&second));
    }

    #[tokio::test]
    async fn does_not_bring_back_a_script_whose_command_was_deleted() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev"), ("test", "vitest run")]);
        let path = dir.path().to_str().expect("utf-8 path");

        let imported = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        let test = imported
            .iter()
            .find(|c| c.name == "test")
            .expect("the test command");
        folder_command_service::delete(&db.conn, test.id)
            .await
            .expect("delete");

        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync after delete");
        assert_eq!(names(&after), ["dev"]);
    }

    #[tokio::test]
    async fn leaves_a_command_the_user_changed_alone() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev")]);
        let path = dir.path().to_str().expect("utf-8 path");

        let imported = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        folder_command_service::update(
            &db.conn,
            imported[0].id,
            Some("dev (turbo)".to_string()),
            Some("pnpm dev --turbo".to_string()),
            None,
            Some(true),
        )
        .await
        .expect("update");

        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync after update");
        assert_eq!(names(&after), ["dev (turbo)"]);
        assert_eq!(after[0].command, "pnpm dev --turbo");
        assert!(after[0].run_local);
    }

    #[tokio::test]
    async fn a_folder_without_a_package_json_keeps_its_commands() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = tempfile::tempdir().expect("temp dir");
        folder_command_service::create(&db.conn, folder_id, "dev", "pnpm dev", false)
            .await
            .expect("create");

        let commands = sync_folder_commands_from_package_json(
            &db.conn,
            folder_id,
            dir.path().to_str().expect("utf-8 path"),
        )
        .await
        .expect("sync");
        assert_eq!(names(&commands), ["dev"]);
    }

    #[tokio::test]
    async fn remembers_which_scripts_it_imported() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev")]);
        let path = dir.path().to_str().expect("utf-8 path");
        sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");

        let raw = app_metadata_service::get_value(&db.conn, &imported_scripts_key(folder_id))
            .await
            .expect("ledger")
            .expect("a ledger");
        assert_eq!(raw, r#"["dev"]"#);
    }
}
