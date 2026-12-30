//! Host-backed implementation of the `run_config` MCP tool
//! ([`RunConfigToolAccess`]).
//!
//! Operates strictly within the caller's project folder (resolved from the
//! active conversation's `folder_id`, falling back to matching the launch's
//! `working_dir` against known folders).
//!
//! Bidirectional UI sync:
//! - CRUD actions (`create`, `update`, `delete`) persist via
//!   [`run_config_service`] and broadcast `run-configs://changed`.
//! - Execution actions (`start`, `stop`, `restart`, `logs`) run through the
//!   shared [`TerminalManager`] and broadcast `run-configs://session-started` /
//!   `run-configs://session-stopped` so the desktop/web Run Widget and bottom
//!   Terminal Panel attach seamlessly to agent-launched terminals — and agents
//!   likewise see, read logs from, stop, and restart UI-launched terminals.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::acp::run_config_tools::RunConfigToolAccess;
use crate::commands::terminal::{merge_extra_env, prepare_credential_env};
use crate::db::service::{conversation_service, folder_service, run_config_service};
use crate::db::AppDatabase;
use crate::models::{
    RunConfigBeforeLaunch, RunConfigCompound, RunConfigEnvVar, RunConfigInput,
    RunConfigurationInfo,
};
use crate::terminal::manager::{SpawnOptions, TerminalManager};
use crate::terminal::types::RunConfigSessionRecord;
use crate::web::event_bridge::{emit_event, EventEmitter};

pub const RUN_CONFIGS_CHANGED_EVENT: &str = "run-configs://changed";
pub const RUN_CONFIG_SESSION_STARTED_EVENT: &str = "run-configs://session-started";
pub const RUN_CONFIG_SESSION_STOPPED_EVENT: &str = "run-configs://session-stopped";

const DEFAULT_TAIL_LINES: usize = 120;
const MAX_TAIL_LINES: usize = 500;
const MAX_LOG_BYTES: usize = 16 * 1024;
const BEFORE_LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(120);

pub struct DbRunConfigToolAccess {
    db: Arc<AppDatabase>,
    terminal_manager: TerminalManager,
    emitter: EventEmitter,
    data_dir: PathBuf,
    owner_window_label: String,
}

impl DbRunConfigToolAccess {
    pub fn new(
        db: Arc<AppDatabase>,
        terminal_manager: TerminalManager,
        emitter: EventEmitter,
        data_dir: PathBuf,
        owner_window_label: impl Into<String>,
    ) -> Self {
        Self {
            db,
            terminal_manager,
            emitter,
            data_dir,
            owner_window_label: owner_window_label.into(),
        }
    }

    async fn resolve_folder(
        &self,
        conversation_id: Option<i32>,
        working_dir: &Path,
    ) -> Result<(i32, String), String> {
        if let Some(conv_id) = conversation_id {
            if let Ok(conv) = conversation_service::get_by_id(&self.db.conn, conv_id).await {
                if let Ok(Some(folder)) =
                    folder_service::get_folder_by_id(&self.db.conn, conv.folder_id).await
                {
                    return Ok((folder.id, folder.path));
                }
            }
        }
        // Fallback: match the launch's working_dir against registered project
        // folders (exact match first, then longest ancestor prefix).
        let wd = std::fs::canonicalize(working_dir).unwrap_or_else(|_| working_dir.to_path_buf());
        let folders = folder_service::list_all_folder_details(&self.db.conn)
            .await
            .map_err(|e| format!("Failed to resolve project folder: {e}"))?;
        let mut best: Option<(usize, i32, String)> = None;
        for f in folders {
            let fp = PathBuf::from(&f.path);
            let canonical_fp = std::fs::canonicalize(&fp).unwrap_or(fp);
            if wd == canonical_fp {
                return Ok((f.id, f.path));
            }
            if wd.starts_with(&canonical_fp) {
                let len = canonical_fp.as_os_str().len();
                if best.as_ref().is_none_or(|(best_len, _, _)| len > *best_len) {
                    best = Some((len, f.id, f.path));
                }
            }
        }
        best.map(|(_, id, path)| (id, path)).ok_or_else(|| {
            "Could not resolve a Codeg project folder for this session.".to_string()
        })
    }

    fn emit_changed(&self, folder_id: i32) {
        emit_event(
            &self.emitter,
            RUN_CONFIGS_CHANGED_EVENT,
            json!({ "folderId": folder_id }),
        );
    }

    fn emit_session_started(&self, record: &RunConfigSessionRecord, open_tool_window: bool) {
        emit_event(
            &self.emitter,
            RUN_CONFIG_SESSION_STARTED_EVENT,
            json!({
                "terminalId": record.terminal_id,
                "configId": record.config_id,
                "folderId": record.folder_id,
                "rootConfigId": record.root_config_id,
                "parentCompoundId": record.parent_compound_id,
                "name": record.name,
                "kind": record.kind,
                "workingDir": record.working_dir,
                "openToolWindow": open_tool_window,
                "startedAt": record.started_at,
            }),
        );
    }

    fn emit_session_stopped(&self, folder_id: i32, config_id: i32, terminal_ids: &[String]) {
        emit_event(
            &self.emitter,
            RUN_CONFIG_SESSION_STOPPED_EVENT,
            json!({
                "folderId": folder_id,
                "configId": config_id,
                "terminalIds": terminal_ids,
            }),
        );
    }

    fn live_terminals_for(&self, folder_id: i32, config_id: i32) -> Vec<RunConfigSessionRecord> {
        self.terminal_manager
            .run_sessions_for_config(folder_id, config_id)
            .into_iter()
            .filter(|rec| self.terminal_manager.snapshot(&rec.terminal_id).alive)
            .collect()
    }

    async fn handle_list(&self, folder_id: i32, folder_path: &str) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let items: Vec<Value> = configs
            .into_iter()
            .map(|cfg| {
                let sessions = self
                    .terminal_manager
                    .run_sessions_for_config(folder_id, cfg.id);
                let mut active_terminals = Vec::new();
                let mut last_exit_code: Option<u32> = None;
                for s in &sessions {
                    let snap = self.terminal_manager.snapshot(&s.terminal_id);
                    if snap.alive {
                        active_terminals.push(s.terminal_id.clone());
                    } else if last_exit_code.is_none() && snap.exists {
                        last_exit_code = snap.exit_code;
                    }
                }
                let running = !active_terminals.is_empty();
                let mut val = serde_json::to_value(&cfg).unwrap_or_else(|_| json!({}));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("running".into(), json!(running));
                    obj.insert("activeTerminals".into(), json!(active_terminals));
                    if let Some(code) = last_exit_code {
                        obj.insert("lastExitCode".into(), json!(code));
                    }
                }
                val
            })
            .collect();
        json!({
            "ok": true,
            "folderId": folder_id,
            "folderPath": folder_path,
            "configs": items,
        })
    }

    async fn handle_create(&self, folder_id: i32, input_val: &Value) -> Value {
        let input = match parse_run_config_input(input_val) {
            Ok(i) => i,
            Err(msg) => return err_json(msg),
        };
        match run_config_service::create(&self.db.conn, folder_id, input).await {
            Ok(created) => {
                self.emit_changed(folder_id);
                json!({ "ok": true, "config": created })
            }
            Err(e) => err_json(format!("Failed to create run config: {e}")),
        }
    }

    async fn handle_update(&self, folder_id: i32, input_val: &Value) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let target = match find_target_config(&configs, input_val) {
            Ok(cfg) => cfg,
            Err(msg) => return err_json(msg),
        };
        let input = match parse_run_config_input(input_val) {
            Ok(i) => i,
            Err(msg) => return err_json(msg),
        };
        match run_config_service::update(&self.db.conn, target.id, input).await {
            Ok(updated) => {
                self.emit_changed(folder_id);
                json!({ "ok": true, "config": updated })
            }
            Err(e) => err_json(format!("Failed to update run config: {e}")),
        }
    }

    async fn handle_delete(&self, folder_id: i32, input_val: &Value) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let target = match find_target_config(&configs, input_val) {
            Ok(cfg) => cfg,
            Err(msg) => return err_json(msg),
        };
        let stop_running = input_val
            .get("stop_running")
            .or_else(|| input_val.get("stopRunning"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let stopped_terminals = if stop_running {
            self.stop_config_sessions(folder_id, target.id)
        } else {
            Vec::new()
        };
        match run_config_service::delete(&self.db.conn, target.id).await {
            Ok(()) => {
                self.emit_changed(folder_id);
                json!({
                    "ok": true,
                    "deletedId": target.id,
                    "name": target.name,
                    "stoppedTerminals": stopped_terminals,
                })
            }
            Err(e) => err_json(format!("Failed to delete run config: {e}")),
        }
    }

    fn stop_config_sessions(&self, folder_id: i32, config_id: i32) -> Vec<String> {
        let live = self.live_terminals_for(folder_id, config_id);
        let mut stopped = Vec::new();
        for rec in live {
            if self.terminal_manager.stop(&rec.terminal_id).is_ok() {
                stopped.push(rec.terminal_id);
            }
        }
        if !stopped.is_empty() {
            self.emit_session_stopped(folder_id, config_id, &stopped);
        }
        stopped
    }

    async fn launch_single(
        &self,
        folder_id: i32,
        folder_path: &str,
        cfg: &RunConfigurationInfo,
        root_config_id: i32,
        parent_compound_id: Option<i32>,
    ) -> Result<(String, bool), String> {
        if !cfg.allow_parallel {
            let live = self.live_terminals_for(folder_id, cfg.id);
            if let Some(existing) = live.first() {
                return Ok((existing.terminal_id.clone(), true));
            }
        }

        let detected_pm = if cfg.kind == "npm" {
            let pm = cfg.package_manager.as_deref().unwrap_or("").trim();
            if pm.is_empty() || pm == "auto" {
                run_config_service::package_scripts(
                    &self.db.conn,
                    folder_id,
                    cfg.package_json.clone(),
                )
                .await
                .ok()
                .map(|s| s.package_manager)
            } else {
                None
            }
        } else {
            None
        };

        let project_name = project_name_from_dir(folder_path);
        let raw_cmd = resolve_command(cfg, detected_pm.as_deref());
        let command = expand_macros(&raw_cmd, folder_path, &project_name);
        if command.trim().is_empty() {
            return Err(format!(
                "Run config '{}' (id={}) has an empty command.",
                cfg.name, cfg.id
            ));
        }
        let working_dir = resolve_working_dir(&cfg.working_dir, folder_path, &project_name);
        let user_env = resolve_env(&cfg.env, folder_path, &project_name);
        let extra_env = merge_extra_env(
            prepare_credential_env(&self.data_dir),
            if user_env.is_empty() {
                None
            } else {
                Some(user_env)
            },
        );

        let terminal_id = uuid::Uuid::new_v4().to_string();
        let spawned_id = self
            .terminal_manager
            .spawn_with_id(
                SpawnOptions {
                    terminal_id,
                    working_dir: working_dir.clone(),
                    owner_window_label: self.owner_window_label.clone(),
                    shell: None,
                    initial_command: Some(command),
                    extra_env,
                    temp_files: vec![],
                },
                self.emitter.clone(),
            )
            .map_err(|e| format!("Failed to spawn terminal for '{}': {e}", cfg.name))?;

        let record = RunConfigSessionRecord {
            terminal_id: spawned_id.clone(),
            config_id: cfg.id,
            folder_id,
            root_config_id,
            parent_compound_id,
            name: cfg.name.clone(),
            kind: cfg.kind.clone(),
            working_dir,
            started_at: chrono::Utc::now().timestamp_millis(),
        };
        self.terminal_manager.register_run_session(record.clone());
        self.emit_session_started(&record, cfg.open_tool_window);
        Ok((spawned_id, false))
    }

    async fn wait_for_exit(&self, terminal_id: &str, timeout: Duration) -> Result<Option<u32>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let snap = self.terminal_manager.snapshot(terminal_id);
            if !snap.alive {
                return Ok(snap.exit_code);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Timed out waiting for terminal '{terminal_id}' to finish."
                ));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn run_with_before_launch(
        &self,
        folder_id: i32,
        folder_path: &str,
        cfg: &RunConfigurationInfo,
        all: &[RunConfigurationInfo],
        root_config_id: i32,
        parent_compound_id: Option<i32>,
    ) -> Result<(String, bool), String> {
        let before = plan_before_launch(cfg, all);
        for pre in before {
            let (pre_tid, _) = self
                .launch_single(
                    folder_id,
                    folder_path,
                    pre,
                    root_config_id,
                    parent_compound_id,
                )
                .await?;
            let exit_code = self.wait_for_exit(&pre_tid, BEFORE_LAUNCH_TIMEOUT).await?;
            if exit_code != Some(0) {
                return Err(format!(
                    "Before-launch config '{}' exited with code {:?}.",
                    pre.name, exit_code
                ));
            }
        }
        self.launch_single(
            folder_id,
            folder_path,
            cfg,
            root_config_id,
            parent_compound_id,
        )
        .await
    }

    async fn start_config(
        &self,
        folder_id: i32,
        folder_path: &str,
        target: &RunConfigurationInfo,
        all: &[RunConfigurationInfo],
    ) -> Result<(Vec<Value>, bool), String> {
        if target.kind == "compound" {
            let (members, parallel) = plan_compound(target, all);
            if members.is_empty() {
                return Err(format!(
                    "Compound run config '{}' has no valid child configurations.",
                    target.name
                ));
            }
            let mut started = Vec::new();
            let mut any_reused = false;
            if parallel {
                for member in members {
                    let (tid, reused) = self
                        .run_with_before_launch(
                            folder_id,
                            folder_path,
                            member,
                            all,
                            target.id,
                            Some(target.id),
                        )
                        .await?;
                    any_reused |= reused;
                    started.push(json!({
                        "configId": member.id,
                        "name": member.name,
                        "terminalId": tid,
                        "alreadyRunning": reused,
                    }));
                }
            } else {
                for (idx, member) in members.iter().enumerate() {
                    let (tid, reused) = self
                        .run_with_before_launch(
                            folder_id,
                            folder_path,
                            member,
                            all,
                            target.id,
                            Some(target.id),
                        )
                        .await?;
                    any_reused |= reused;
                    started.push(json!({
                        "configId": member.id,
                        "name": member.name,
                        "terminalId": tid,
                        "alreadyRunning": reused,
                    }));
                    // Wait between sequential members (skip waiting on last so
                    // long-running final servers return immediately).
                    if idx + 1 < members.len() && !reused {
                        let exit_code =
                            self.wait_for_exit(&tid, BEFORE_LAUNCH_TIMEOUT).await?;
                        if exit_code != Some(0) {
                            return Err(format!(
                                "Compound step '{}' exited with code {:?}.",
                                member.name, exit_code
                            ));
                        }
                    }
                }
            }
            return Ok((started, any_reused));
        }

        let (tid, reused) = self
            .run_with_before_launch(folder_id, folder_path, target, all, target.id, None)
            .await?;
        Ok((
            vec![json!({
                "configId": target.id,
                "name": target.name,
                "terminalId": tid,
                "alreadyRunning": reused,
            })],
            reused,
        ))
    }

    async fn handle_start(&self, folder_id: i32, folder_path: &str, input_val: &Value) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let target = match find_target_config(&configs, input_val) {
            Ok(cfg) => cfg,
            Err(msg) => return err_json(msg),
        };
        match self
            .start_config(folder_id, folder_path, target, &configs)
            .await
        {
            Ok((started, already_running)) => json!({
                "ok": true,
                "configId": target.id,
                "name": target.name,
                "alreadyRunning": already_running,
                "startedTerminals": started,
            }),
            Err(msg) => err_json(msg),
        }
    }

    async fn handle_stop(&self, folder_id: i32, input_val: &Value) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let target = match find_target_config(&configs, input_val) {
            Ok(cfg) => cfg,
            Err(msg) => return err_json(msg),
        };
        let stopped = self.stop_config_sessions(folder_id, target.id);
        json!({
            "ok": true,
            "configId": target.id,
            "name": target.name,
            "stoppedTerminals": stopped,
        })
    }

    async fn handle_restart(
        &self,
        folder_id: i32,
        folder_path: &str,
        input_val: &Value,
    ) -> Value {
        let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await {
            Ok(list) => list,
            Err(e) => return err_json(format!("Failed to list run configs: {e}")),
        };
        let target = match find_target_config(&configs, input_val) {
            Ok(cfg) => cfg,
            Err(msg) => return err_json(msg),
        };
        let stopped = self.stop_config_sessions(folder_id, target.id);
        match self
            .start_config(folder_id, folder_path, target, &configs)
            .await
        {
            Ok((started, _)) => json!({
                "ok": true,
                "configId": target.id,
                "name": target.name,
                "stoppedTerminals": stopped,
                "startedTerminals": started,
            }),
            Err(msg) => err_json(msg),
        }
    }

    async fn handle_logs(&self, folder_id: i32, input_val: &Value) -> Value {
        let tail_lines = input_val
            .get("tail_lines")
            .or_else(|| input_val.get("tailLines"))
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_TAIL_LINES))
            .unwrap_or(DEFAULT_TAIL_LINES);

        let explicit_tid = input_val
            .get("terminal_id")
            .or_else(|| input_val.get("terminalId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (config_id, config_name, terminal_id) = if let Some(tid) = explicit_tid {
            // Verify the requested terminal belongs to this folder's run configs.
            let found = self
                .terminal_manager
                .run_sessions_for_folder(folder_id)
                .into_iter()
                .find(|rec| rec.terminal_id == tid);
            let Some(rec) = found else {
                return err_json(format!(
                    "No run-config terminal '{tid}' found in this project."
                ));
            };
            (rec.config_id, rec.name, rec.terminal_id)
        } else {
            let configs = match run_config_service::list_by_folder(&self.db.conn, folder_id).await
            {
                Ok(list) => list,
                Err(e) => return err_json(format!("Failed to list run configs: {e}")),
            };
            let target = match find_target_config(&configs, input_val) {
                Ok(cfg) => cfg,
                Err(msg) => return err_json(msg),
            };
            let sessions = self
                .terminal_manager
                .run_sessions_for_config(folder_id, target.id);
            let picked = sessions
                .iter()
                .find(|s| self.terminal_manager.snapshot(&s.terminal_id).alive)
                .or_else(|| sessions.first());
            let Some(rec) = picked else {
                return json!({
                    "ok": true,
                    "configId": target.id,
                    "name": target.name,
                    "alive": false,
                    "exists": false,
                    "output": "",
                    "note": "No terminal session recorded yet for this run configuration."
                });
            };
            (target.id, target.name.clone(), rec.terminal_id.clone())
        };

        let snap = self.terminal_manager.snapshot(&terminal_id);
        let cleaned = strip_ansi(&snap.data);
        let (output, truncated) = tail_text(&cleaned, tail_lines, MAX_LOG_BYTES);
        json!({
            "ok": true,
            "configId": config_id,
            "name": config_name,
            "terminalId": terminal_id,
            "exists": snap.exists,
            "alive": snap.alive,
            "exitCode": snap.exit_code,
            "output": output,
            "truncated": truncated,
        })
    }
}

#[async_trait]
impl RunConfigToolAccess for DbRunConfigToolAccess {
    async fn handle(
        &self,
        _parent_connection_id: &str,
        conversation_id: Option<i32>,
        working_dir: &Path,
        input: Value,
    ) -> Value {
        let Some(action) = input
            .get("action")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return err_json(
                "Missing required string `action` (list | create | update | delete | start | stop | restart | logs).",
            );
        };
        let (folder_id, folder_path) = match self.resolve_folder(conversation_id, working_dir).await
        {
            Ok(pair) => pair,
            Err(msg) => return err_json(msg),
        };
        match action {
            "list" => self.handle_list(folder_id, &folder_path).await,
            "create" => self.handle_create(folder_id, &input).await,
            "update" => self.handle_update(folder_id, &input).await,
            "delete" => self.handle_delete(folder_id, &input).await,
            "start" => self.handle_start(folder_id, &folder_path, &input).await,
            "stop" => self.handle_stop(folder_id, &input).await,
            "restart" => self.handle_restart(folder_id, &folder_path, &input).await,
            "logs" => self.handle_logs(folder_id, &input).await,
            other => err_json(format!(
                "Unknown run_config action '{other}'. Expected one of: list, create, update, delete, start, stop, restart, logs."
            )),
        }
    }
}

fn err_json(msg: impl Into<String>) -> Value {
    json!({ "ok": false, "error": msg.into() })
}

fn find_target_config<'a>(
    configs: &'a [RunConfigurationInfo],
    input: &Value,
) -> Result<&'a RunConfigurationInfo, String> {
    if let Some(id) = input
        .get("id")
        .or_else(|| input.get("config_id"))
        .or_else(|| input.get("configId"))
        .and_then(Value::as_i64)
    {
        return configs
            .iter()
            .find(|c| c.id == id as i32)
            .ok_or_else(|| format!("Run configuration with id {id} not found in this project."));
    }
    if let Some(name) = input
        .get("target_name")
        .or_else(|| input.get("targetName"))
        .or_else(|| input.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(exact) = configs.iter().find(|c| c.name == name) {
            return Ok(exact);
        }
        let lower = name.to_ascii_lowercase();
        let ci: Vec<&RunConfigurationInfo> = configs
            .iter()
            .filter(|c| c.name.to_ascii_lowercase() == lower)
            .collect();
        return match ci.as_slice() {
            [only] => Ok(*only),
            [] => Err(format!(
                "Run configuration named '{name}' not found in this project."
            )),
            _ => Err(format!(
                "Multiple run configurations match '{name}'; specify `id`."
            )),
        };
    }
    Err("Specify `id` or `name` to identify the target run configuration.".to_string())
}

fn opt_str(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

fn opt_bool(v: &Value, keys: &[&str]) -> Option<bool> {
    for k in keys {
        if let Some(b) = v.get(*k).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

fn parse_env_value(val: &Value) -> Result<Vec<RunConfigEnvVar>, String> {
    if let Some(arr) = val.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let key = item
                .get("key")
                .and_then(Value::as_str)
                .ok_or("Each env array entry must have a string `key`.")?;
            let value = item
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            out.push(RunConfigEnvVar {
                key: key.to_string(),
                value: value.to_string(),
            });
        }
        return Ok(out);
    }
    if let Some(map) = val.as_object() {
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort();
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let value = match &map[k] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            out.push(RunConfigEnvVar {
                key: k.clone(),
                value,
            });
        }
        return Ok(out);
    }
    Err("`env` must be an object ({KEY: VALUE}) or array ([{key, value}]).".to_string())
}

fn parse_run_config_input(v: &Value) -> Result<RunConfigInput, String> {
    let env = match v.get("env") {
        Some(ev) if !ev.is_null() => Some(parse_env_value(ev)?),
        _ => None,
    };
    let before_launch = match v.get("before_launch").or_else(|| v.get("beforeLaunch")) {
        Some(bl) if !bl.is_null() => Some(
            serde_json::from_value::<Vec<RunConfigBeforeLaunch>>(bl.clone())
                .map_err(|e| format!("Invalid `before_launch`: {e}"))?,
        ),
        _ => None,
    };
    let compound = match v.get("compound") {
        Some(c) if !c.is_null() => Some(
            serde_json::from_value::<RunConfigCompound>(c.clone())
                .map_err(|e| format!("Invalid `compound`: {e}"))?,
        ),
        _ => None,
    };
    let sort_order = v
        .get("sort_order")
        .or_else(|| v.get("sortOrder"))
        .and_then(Value::as_i64)
        .map(|n| n as i32);

    Ok(RunConfigInput {
        name: opt_str(v, &["name"]),
        command: opt_str(v, &["command"]),
        run_local: opt_bool(v, &["run_local", "runLocal"]),
        sort_order,
        kind: opt_str(v, &["kind"]),
        args: opt_str(v, &["args"]),
        working_dir: opt_str(v, &["working_dir", "workingDir"]),
        env,
        allow_parallel: opt_bool(v, &["allow_parallel", "allowParallel"]),
        open_tool_window: opt_bool(v, &["open_tool_window", "openToolWindow"]),
        package_manager: opt_str(v, &["package_manager", "packageManager"]),
        package_json: opt_str(v, &["package_json", "packageJson"]),
        before_launch,
        compound,
        temporary: opt_bool(v, &["temporary"]),
    })
}

fn project_name_from_dir(project_dir: &str) -> String {
    let trimmed = project_dir.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

/// Expand `$PROJECT_DIR$` / `$PROJECT_NAME$`, with `$$` escaping a literal `$`.
fn expand_macros(text: &str, project_dir: &str, project_name: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    const SENTINEL: &str = "\u{0000}";
    text.replace("$$", SENTINEL)
        .replace("$PROJECT_DIR$", project_dir)
        .replace("$PROJECT_NAME$", project_name)
        .replace(SENTINEL, "$")
}

fn resolve_working_dir(raw: &str, project_dir: &str, project_name: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return project_dir.to_string();
    }
    let expanded = expand_macros(trimmed, project_dir, project_name);
    let expanded = expanded.trim();
    if expanded.is_empty() {
        return project_dir.to_string();
    }
    let is_windows_abs = expanded.len() >= 3
        && expanded.as_bytes()[0].is_ascii_alphabetic()
        && expanded.as_bytes()[1] == b':'
        && matches!(expanded.as_bytes()[2], b'/' | b'\\');
    if expanded.starts_with('/') || expanded.starts_with('~') || is_windows_abs {
        return expanded.to_string();
    }
    let base = project_dir.trim_end_matches(['/', '\\']);
    let rel = expanded.trim_start_matches("./");
    format!("{base}/{rel}")
}

fn is_env_key_valid(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn resolve_env(
    env: &[RunConfigEnvVar],
    project_dir: &str,
    project_name: &str,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for row in env {
        let key = row.key.trim();
        if !is_env_key_valid(key) {
            continue;
        }
        out.insert(
            key.to_string(),
            expand_macros(&row.value, project_dir, project_name),
        );
    }
    out
}

fn resolve_command(cfg: &RunConfigurationInfo, detected_pm: Option<&str>) -> String {
    let args = cfg.args.trim();
    match cfg.kind.as_str() {
        "compound" => String::new(),
        "npm" => {
            let script = cfg.command.trim();
            if script.is_empty() {
                return String::new();
            }
            let chosen = cfg.package_manager.as_deref().unwrap_or("").trim();
            let pm = if !chosen.is_empty() && chosen != "auto" {
                chosen
            } else {
                detected_pm.filter(|s| !s.trim().is_empty()).unwrap_or("npm")
            };
            if args.is_empty() {
                format!("{pm} run {script}")
            } else {
                format!("{pm} run {script} -- {args}")
            }
        }
        _ => {
            let base = cfg.command.trim();
            if base.is_empty() {
                return String::new();
            }
            if args.is_empty() {
                base.to_string()
            } else {
                format!("{base} {args}")
            }
        }
    }
}

fn plan_before_launch<'a>(
    cfg: &RunConfigurationInfo,
    all: &'a [RunConfigurationInfo],
) -> Vec<&'a RunConfigurationInfo> {
    let by_id: HashMap<i32, &'a RunConfigurationInfo> = all.iter().map(|c| (c.id, c)).collect();
    let mut visited = HashSet::new();
    visited.insert(cfg.id);
    let mut order = Vec::new();

    fn visit<'a>(
        items: &[RunConfigBeforeLaunch],
        by_id: &HashMap<i32, &'a RunConfigurationInfo>,
        visited: &mut HashSet<i32>,
        order: &mut Vec<&'a RunConfigurationInfo>,
    ) {
        for item in items {
            if item.kind != "runConfig" {
                continue;
            }
            if !visited.insert(item.config_id) {
                continue;
            }
            if let Some(target) = by_id.get(&item.config_id).copied() {
                if target.kind == "compound" {
                    continue;
                }
                visit(&target.before_launch, by_id, visited, order);
                order.push(target);
            }
        }
    }

    visit(&cfg.before_launch, &by_id, &mut visited, &mut order);
    order
}

fn plan_compound<'a>(
    cfg: &RunConfigurationInfo,
    all: &'a [RunConfigurationInfo],
) -> (Vec<&'a RunConfigurationInfo>, bool) {
    let by_id: HashMap<i32, &'a RunConfigurationInfo> = all.iter().map(|c| (c.id, c)).collect();
    let mut seen = HashSet::new();
    seen.insert(cfg.id);
    let mut items = Vec::new();
    for id in &cfg.compound.configs {
        if !seen.insert(*id) {
            continue;
        }
        if let Some(member) = by_id.get(id).copied() {
            if member.kind != "compound" {
                items.push(member);
            }
        }
    }
    (items, cfg.compound.parallel)
}

/// Strip ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...(\x07|\x1b\\)`) escape
/// sequences so terminal logs are readable plain text for LLMs.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

fn tail_text(text: &str, max_lines: usize, max_bytes: usize) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let line_truncated = lines.len() > max_lines;
    let slice = if line_truncated {
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..]
    };
    let joined = slice.join("\n");
    if joined.len() <= max_bytes {
        return (joined, line_truncated);
    }
    let mut start = joined.len() - max_bytes;
    while start < joined.len() && !joined.is_char_boundary(start) {
        start += 1;
    }
    (joined[start..].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::entities::folder;
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};

    #[test]
    fn macro_expansion_and_working_dir_match_frontend() {
        assert_eq!(
            expand_macros("$PROJECT_DIR$/api $$HOME $PROJECT_NAME$", "/repo/app", "app"),
            "/repo/app/api $HOME app"
        );
        assert_eq!(resolve_working_dir("", "/repo/app", "app"), "/repo/app");
        assert_eq!(
            resolve_working_dir("./packages/web", "/repo/app", "app"),
            "/repo/app/packages/web"
        );
        assert_eq!(resolve_working_dir("/tmp/work", "/repo/app", "app"), "/tmp/work");
        assert_eq!(resolve_working_dir("~/work", "/repo/app", "app"), "~/work");
    }

    #[test]
    fn strip_ansi_and_tail_keep_clean_utf8() {
        let raw = "\x1b[32mready\x1b[0m on :3000\r\n\x1b]0;title\x07line2\r\nline3";
        assert_eq!(strip_ansi(raw), "ready on :3000\nline2\nline3");
        let (out, trunc) = tail_text("a\nb\nc\nd", 2, 1024);
        assert_eq!(out, "c\nd");
        assert!(trunc);
    }

    #[test]
    fn env_parser_accepts_object_and_array() {
        let from_obj = parse_env_value(&json!({"PORT": "3000", "DEBUG": true})).unwrap();
        assert_eq!(from_obj.len(), 2);
        assert_eq!(from_obj[0].key, "DEBUG");
        assert_eq!(from_obj[0].value, "true");
        assert_eq!(from_obj[1].key, "PORT");
        assert_eq!(from_obj[1].value, "3000");

        let from_arr =
            parse_env_value(&json!([{"key": "NODE_ENV", "value": "dev"}])).unwrap();
        assert_eq!(from_arr.len(), 1);
        assert_eq!(from_arr[0].key, "NODE_ENV");
    }

    #[tokio::test]
    async fn crud_actions_are_scoped_to_session_folder() {
        let db = Arc::new(crate::db::test_helpers::fresh_in_memory_db().await);
        let dir = tempfile::tempdir().unwrap();
        let dir_path = dir.path().to_string_lossy().to_string();
        let now = chrono::Utc::now();
        let folder_row = folder::ActiveModel {
            name: Set("demo".into()),
            path: Set(dir_path.clone()),
            git_branch: Set(None),
            is_open: Set(true),
            last_opened_at: Set(now),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&db.conn)
        .await
        .unwrap();

        let access = DbRunConfigToolAccess::new(
            db,
            TerminalManager::new(),
            EventEmitter::Noop,
            dir.path().to_path_buf(),
            "test",
        );

        let created = access
            .handle(
                "conn-1",
                None,
                dir.path(),
                json!({
                    "action": "create",
                    "name": "Dev Server",
                    "command": "echo hi",
                    "env": {"PORT": "5173"}
                }),
            )
            .await;
        assert_eq!(created["ok"], true);
        let id = created["config"]["id"].as_i64().unwrap();
        assert_eq!(created["config"]["folderId"], folder_row.id);

        let listed = access
            .handle("conn-1", None, dir.path(), json!({"action": "list"}))
            .await;
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["configs"].as_array().unwrap().len(), 1);
        assert_eq!(listed["configs"][0]["running"], false);

        let updated = access
            .handle(
                "conn-1",
                None,
                dir.path(),
                json!({
                    "action": "update",
                    "name": "Dev Server",
                    "args": "--port 4000"
                }),
            )
            .await;
        assert_eq!(updated["ok"], true);
        assert_eq!(updated["config"]["args"], "--port 4000");

        let deleted = access
            .handle(
                "conn-1",
                None,
                dir.path(),
                json!({"action": "delete", "id": id}),
            )
            .await;
        assert_eq!(deleted["ok"], true);
        assert_eq!(deleted["deletedId"], id);

        let listed_after = access
            .handle("conn-1", None, dir.path(), json!({"action": "list"}))
            .await;
        assert_eq!(listed_after["configs"].as_array().unwrap().len(), 0);
    }
}
