//! Pluggable access trait for the `run_config` MCP tool.
//!
//! Kept as a trait in `codeg-acp` (like [`crate::acp::session_info::SessionInfoAccess`])
//! so `DelegationListener` can dispatch `BrokerMessage::RunConfig` without
//! depending on Tauri/web host state; the desktop app and `codeg-server`
//! install the real `DbRunConfigToolAccess` backed by `run_config_service`,
//! `TerminalManager`, and `RunConfigRuntime`.

use std::path::Path;

use async_trait::async_trait;
use serde_json::{json, Value};

#[async_trait]
pub trait RunConfigToolAccess: Send + Sync {
    async fn handle(
        &self,
        parent_connection_id: &str,
        conversation_id: Option<i32>,
        working_dir: &Path,
        input: Value,
    ) -> Value;
}

/// Fallback impl used in unit tests and listeners without a wired runtime.
#[derive(Debug, Default)]
pub struct NoopRunConfigTools;

#[async_trait]
impl RunConfigToolAccess for NoopRunConfigTools {
    async fn handle(
        &self,
        _parent_connection_id: &str,
        _conversation_id: Option<i32>,
        _working_dir: &Path,
        _input: Value,
    ) -> Value {
        json!({
            "ok": false,
            "error": "Run configuration tools are not available in this runtime."
        })
    }
}
