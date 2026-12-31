use crate::db::error::DbError;
use crate::db::service::{app_metadata_service, folder_command_service};
#[cfg(feature = "tauri-runtime")]
use crate::db::AppDatabase;
use crate::models::FolderCommandInfo;
use sea_orm::DatabaseConnection;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use tokio::sync::Mutex;

/// The `app_metadata` key under which a folder remembers which package.json
/// scripts were imported as its commands.
fn imported_scripts_key(folder_id: i32) -> String {
    format!("folder_command.imported_scripts.{folder_id}")
}

/// What a folder's ledger remembers about one package.json script.
#[derive(Clone)]
enum Imported {
    /// Imported as exactly this command text: a command that still reads the
    /// same is the import's own, and goes when the script does.
    Ours(String),
    /// Imported by a build that remembered only the name. Still the import's
    /// own while the command reads `{package manager} run {name}`.
    OursByName,
    /// The user's: never imported again, never removed.
    HandsOff,
}

/// The ledger under `raw`, in either shape it has had: `{ "dev": "pnpm run
/// dev", "old": null }`, or the names-only `["dev", "old"]` the first version
/// of the import wrote.
fn read_ledger(raw: Option<String>) -> BTreeMap<String, Imported> {
    let mut ledger = BTreeMap::new();
    let Some(raw) = raw else { return ledger };
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(serde_json::Value::Object(entries)) => {
            for (name, value) in entries {
                let entry = match value {
                    serde_json::Value::String(text) => Imported::Ours(text),
                    _ => Imported::HandsOff,
                };
                ledger.insert(name, entry);
            }
        }
        Ok(serde_json::Value::Array(names)) => {
            for name in names {
                if let Some(name) = name.as_str() {
                    ledger.insert(name.to_string(), Imported::OursByName);
                }
            }
        }
        _ => {}
    }
    ledger
}

fn write_ledger(ledger: &BTreeMap<String, Imported>) -> Result<String, DbError> {
    let mut entries = serde_json::Map::new();
    for (name, entry) in ledger {
        let value = match entry {
            Imported::Ours(text) => serde_json::Value::String(text.clone()),
            // Neither names a text; a name-only entry is only ever read back
            // from the shape it was written in.
            Imported::OursByName | Imported::HandsOff => serde_json::Value::Null,
        };
        entries.insert(name.clone(), value);
    }
    serde_json::to_string(&serde_json::Value::Object(entries))
        .map_err(|e| DbError::Migration(format!("imported scripts ledger: {e}")))
}

/// Serializes the package.json import, so two windows syncing one folder at
/// the same moment cannot both create the same script.
static SYNC_FOLDER_COMMANDS_LOCK: Mutex<()> = Mutex::const_new(());

/// The package manager a folder's lockfile names, and its `package.json` —
/// `None` when the folder has no readable one.
fn read_package(folder_path: &str) -> Option<(&'static str, serde_json::Value)> {
    let mut has_package_json = false;
    let mut has_pnpm_lock = false;
    let mut has_yarn_lock = false;
    let mut has_bun_lock = false;

    let entries = std::fs::read_dir(folder_path).ok()?;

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
        return None;
    }

    let package_json_path = Path::new(folder_path).join("package.json");
    let package_json_content = std::fs::read_to_string(package_json_path).ok()?;
    let package_json: serde_json::Value = serde_json::from_str(&package_json_content).ok()?;

    let package_manager = if has_pnpm_lock {
        "pnpm"
    } else if has_yarn_lock {
        "yarn"
    } else if has_bun_lock {
        "bun"
    } else {
        "npm"
    };

    Some((package_manager, package_json))
}

/// Every script of the folder's `package.json`, as the command that runs it,
/// with the package manager those commands name. `None` when the folder has no
/// readable `package.json` — which is not the same as one without scripts.
fn load_package_scripts(folder_path: &str) -> Option<(&'static str, Vec<(String, String)>)> {
    let (package_manager, package_json) = read_package(folder_path)?;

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

    Some((package_manager, commands))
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

/// Make the folder's commands follow its `package.json` scripts, and answer
/// with every command the folder has afterwards.
///
/// The import only ever touches what it imported itself. A script added since
/// the folder's commands were last read becomes a command; a script that is
/// gone takes its command with it — unless the user has changed that command
/// (its text, or where it runs), which makes it theirs and leaves it alone. A
/// command the user deleted is not brought back while its script is still
/// there. What the ledger cannot tell apart is a command deleted before the
/// ledger existed (a folder first imported by an older build): the first sync
/// after the upgrade imports that one once.
pub(crate) async fn sync_folder_commands_from_package_json(
    conn: &DatabaseConnection,
    folder_id: i32,
    folder_path: &str,
) -> Result<Vec<FolderCommandInfo>, DbError> {
    let path = folder_path.to_string();
    let package = tokio::task::spawn_blocking(move || load_package_scripts(&path))
        .await
        .map_err(|e| DbError::Migration(format!("bootstrap task failed: {e}")))?;

    // No package.json, or none that reads: the folder's own commands are the
    // whole answer.
    let Some((package_manager, scripts)) = package else {
        return folder_command_service::list_by_folder(conn, folder_id).await;
    };

    let _sync_guard = SYNC_FOLDER_COMMANDS_LOCK.lock().await;

    // Read both under the lock: a window that synced a moment ago may have
    // created the very script this one is about to.
    let latest = folder_command_service::list_by_folder(conn, folder_id).await?;
    let key = imported_scripts_key(folder_id);
    let mut ledger = read_ledger(app_metadata_service::get_value(conn, &key).await?);
    let mut ledger_changed = false;

    // A script that is gone takes the command it was imported as with it.
    let script_names: HashSet<&str> = scripts.iter().map(|(name, _)| name.as_str()).collect();
    for (name, entry) in ledger.clone() {
        if script_names.contains(name.as_str()) {
            continue;
        }
        let imported_as = match &entry {
            Imported::Ours(text) => Some(text.clone()),
            Imported::OursByName => Some(format!("{package_manager} run {name}")),
            Imported::HandsOff => None,
        };
        if let Some(text) = imported_as {
            for command in latest
                .iter()
                .filter(|c| c.name == name && c.command == text && !c.run_local)
            {
                folder_command_service::delete(conn, command.id).await?;
            }
        }
        // The script is gone, so nothing is left for the ledger to protect: a
        // command that stayed is the user's from here on.
        ledger.remove(&name);
        ledger_changed = true;
    }

    // Every script the folder still has.
    let mut to_create: Vec<(String, String)> = Vec::new();
    for (name, command) in &scripts {
        let existing = latest.iter().find(|c| c.name == *name);
        match ledger.get(name.as_str()) {
            Some(Imported::Ours(_)) => {
                if existing.is_none() {
                    // Imported once, and the user removed it: it stays removed.
                    ledger.insert(name.clone(), Imported::HandsOff);
                    ledger_changed = true;
                }
            }
            Some(Imported::OursByName) => match existing {
                // It learns the text it was imported as, so that a later check
                // needs no package manager.
                Some(existing) if existing.command == *command && !existing.run_local => {
                    ledger.insert(name.clone(), Imported::Ours(command.clone()));
                    ledger_changed = true;
                }
                Some(_) => {}
                None => {
                    ledger.insert(name.clone(), Imported::HandsOff);
                    ledger_changed = true;
                }
            },
            Some(Imported::HandsOff) => {
                // A command that reads exactly like the import is ours after
                // all.
                if let Some(existing) = existing {
                    if existing.command == *command && !existing.run_local {
                        ledger.insert(name.clone(), Imported::Ours(command.clone()));
                        ledger_changed = true;
                    }
                }
            }
            None => match existing {
                // A command nobody recorded: ours if it still reads like the
                // import, the user's otherwise.
                Some(existing) => {
                    let entry = if existing.command == *command && !existing.run_local {
                        Imported::Ours(command.clone())
                    } else {
                        Imported::HandsOff
                    };
                    ledger.insert(name.clone(), entry);
                    ledger_changed = true;
                }
                None => {
                    to_create.push((name.clone(), command.clone()));
                    ledger.insert(name.clone(), Imported::Ours(command.clone()));
                    ledger_changed = true;
                }
            },
        }
    }

    if !to_create.is_empty() {
        folder_command_service::create_many(conn, folder_id, &to_create).await?;
    }
    if ledger_changed {
        let raw = write_ledger(&ledger)?;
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
        assert_eq!(raw, r#"{"dev":"pnpm run dev"}"#);
    }

    #[tokio::test]
    async fn removes_the_command_of_a_script_that_is_gone() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev"), ("test", "vitest run")]);
        let path = dir.path().to_str().expect("utf-8 path");
        let imported = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        assert_eq!(names(&imported), ["dev", "test"]);

        // The project drops a script.
        write_scripts(dir.path(), &[("dev", "next dev")]);
        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync after the script is gone");
        assert_eq!(names(&after), ["dev"]);
        assert_eq!(after[0].id, imported[0].id);

        // …and brings it back: a script again, a command again.
        write_scripts(
            dir.path(),
            &[("dev", "next dev"), ("test", "vitest run")],
        );
        let again = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync after it came back");
        assert_eq!(names(&again), ["dev", "test"]);
        assert_eq!(again[1].command, "pnpm run test");
    }

    #[tokio::test]
    async fn a_package_json_without_scripts_removes_what_it_imported() {
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev"), ("test", "vitest run")]);
        let path = dir.path().to_str().expect("utf-8 path");
        sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");

        write_scripts(dir.path(), &[]);
        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        assert!(after.is_empty());
    }

    #[tokio::test]
    async fn keeps_a_command_the_user_changed_when_its_script_is_gone() {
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
        let dev = imported
            .iter()
            .find(|c| c.name == "dev")
            .expect("the dev command");
        // Reworded, and set to run on this computer: both make it the user's.
        folder_command_service::update(
            &db.conn,
            test.id,
            None,
            Some("vitest --watch".to_string()),
            None,
            None,
        )
        .await
        .expect("reword");
        folder_command_service::update(&db.conn, dev.id, None, None, None, Some(true))
            .await
            .expect("run on this computer");

        write_scripts(dir.path(), &[]);
        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        assert_eq!(names(&after), ["dev", "test"]);
        assert_eq!(after[1].command, "vitest --watch");
        assert!(after[0].run_local);
    }

    #[tokio::test]
    async fn recognises_the_commands_of_a_ledger_that_kept_names_only() {
        // The first version of the import remembered names, not texts: a
        // command that still reads like the import is still its own.
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev"), ("test", "vitest run")]);
        let path = dir.path().to_str().expect("utf-8 path");
        folder_command_service::create(&db.conn, folder_id, "dev", "pnpm run dev", false)
            .await
            .expect("create");
        folder_command_service::create(&db.conn, folder_id, "test", "vitest --watch", false)
            .await
            .expect("create");
        app_metadata_service::upsert_value(
            &db.conn,
            &imported_scripts_key(folder_id),
            r#"["dev","test"]"#,
        )
        .await
        .expect("ledger");

        write_scripts(dir.path(), &[]);
        let after = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        // `dev` reads like the import and goes with its script; `test` was
        // reworded, so it stays.
        assert_eq!(names(&after), ["test"]);
        assert_eq!(after[0].command, "vitest --watch");
    }

    #[tokio::test]
    async fn leaves_a_command_nobody_recorded_alone() {
        // A command for a script that was already gone when the ledger was
        // first written could just as well be the user's own: it stays.
        let db = fresh_in_memory_db().await;
        let folder_id = seed_folder(&db, "/repo").await;
        let dir = package_folder(&[("dev", "next dev")]);
        let path = dir.path().to_str().expect("utf-8 path");
        folder_command_service::create(&db.conn, folder_id, "old", "npm run old", false)
            .await
            .expect("create");

        let commands = sync_folder_commands_from_package_json(&db.conn, folder_id, path)
            .await
            .expect("sync");
        assert_eq!(names(&commands), ["old", "dev"]);
    }
}
