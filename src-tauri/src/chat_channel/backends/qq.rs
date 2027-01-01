use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Deserializer, Serialize};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio_tungstenite::tungstenite;

use crate::chat_channel::error::ChatChannelError;
use crate::chat_channel::traits::ChatChannelBackend;
use crate::chat_channel::types::*;
use crate::db::service::chat_channel_service;

const QQ_TOKEN_URL: &str = "https://bots.qq.com/app/getAppAccessToken";
const QQ_API_BASE_URL: &str = "https://api.sgroup.qq.com";

/// Refresh access_token 300s before expiry (typical TTL is 7200s).
const TOKEN_REFRESH_MARGIN_SECS: u64 = 300;
/// Base intent for C2C direct messages and Group @ messages.
const QQ_INTENT_GROUP_AND_C2C: u64 = 1 << 25;
/// Optional intent for interactive button callbacks (`INTERACTION_CREATE`).
const QQ_INTENT_INTERACTION: u64 = 1 << 26;
/// Preferred intents; automatically falls back to `QQ_INTENT_GROUP_AND_C2C` on close code 4014.
const QQ_WS_INTENTS: u64 = QQ_INTENT_GROUP_AND_C2C | QQ_INTENT_INTERACTION;

/// Safe UTF-8 byte budget per outbound message (platform limit ~2000 bytes).
const QQ_MAX_MSG_BYTES: usize = 1800;
/// Single-message byte cap for QQ notification & interactive approval cards
/// (`Warning` / `Error` pushes and inline-keyboard cards). Keeps alerts within
/// one mobile screen and guarantees they never split into multiple QQ messages.
const QQ_MAX_NOTIFICATION_BYTES: usize = 750;
/// Passive `msg_id` validity window (official is 60 min; keep 55 min margin).
const PASSIVE_MSG_TTL: Duration = Duration::from_secs(55 * 60);
/// Max passive replies allowed per inbound `msg_id`.
const PASSIVE_MSG_MAX_REPLIES: u8 = 4;
/// Passive `event_id` (from INTERACTION_CREATE) validity window.
const PASSIVE_EVENT_TTL: Duration = Duration::from_secs(5 * 60);
/// Max passive replies per interaction `event_id`.
const PASSIVE_EVENT_MAX_REPLIES: u8 = 2;
/// Inbound message/interaction deduplication ring capacity.
const DEDUPE_CACHE_CAP: usize = 512;
/// Max wait for initial Gateway `READY` during `start()`.
const INITIAL_READY_TIMEOUT: Duration = Duration::from_secs(15);
/// WebSocket handshake timeout per attempt.
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Gateway opcodes used by QQ Bot WebSocket protocol.
const OP_DISPATCH: u64 = 0;
const OP_HEARTBEAT: u64 = 1;
const OP_IDENTIFY: u64 = 2;
const OP_RESUME: u64 = 6;
const OP_RECONNECT: u64 = 7;
const OP_INVALID_SESSION: u64 = 9;
const OP_HELLO: u64 = 10;
const OP_HEARTBEAT_ACK: u64 = 11;

static MSG_SEQ_COUNTER: AtomicU16 = AtomicU16::new(0);

/// Strictly non-zero sequence number in `1..=65536` without duplicate wrap at `1`.
fn next_msg_seq() -> u32 {
    u32::from(MSG_SEQ_COUNTER.fetch_add(1, Ordering::Relaxed)) + 1
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QqScope {
    C2c,
    Group,
}

impl QqScope {
    fn as_str(&self) -> &'static str {
        match self {
            QqScope::C2c => "c2c",
            QqScope::Group => "group",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "c2c" | "direct" | "dm" | "user" => Some(QqScope::C2c),
            "group" => Some(QqScope::Group),
            _ => None,
        }
    }

    fn message_path(&self, target_id: &str) -> String {
        match self {
            QqScope::C2c => format!("{QQ_API_BASE_URL}/v2/users/{target_id}/messages"),
            QqScope::Group => format!("{QQ_API_BASE_URL}/v2/groups/{target_id}/messages"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QqTarget {
    pub scope: QqScope,
    pub openid: String,
}

struct TokenCache {
    token: String,
    expires_at: Instant,
}

#[derive(Clone)]
struct TokenState {
    cache: Arc<RwLock<Option<TokenCache>>>,
    refresh_lock: Arc<Mutex<()>>,
}

impl TokenState {
    fn new() -> Self {
        Self {
            cache: Arc::new(RwLock::new(None)),
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }

    async fn invalidate(&self) {
        *self.cache.write().await = None;
    }
}

#[derive(Debug, Clone)]
enum PassiveAnchorKind {
    MsgId(String),
    EventId(String),
}

#[derive(Debug, Clone)]
struct PassiveAnchor {
    kind: PassiveAnchorKind,
    received_at: Instant,
    used_count: u8,
}

impl PassiveAnchor {
    fn is_usable(&self) -> bool {
        match self.kind {
            PassiveAnchorKind::MsgId(_) => {
                self.received_at.elapsed() < PASSIVE_MSG_TTL
                    && self.used_count < PASSIVE_MSG_MAX_REPLIES
            }
            PassiveAnchorKind::EventId(_) => {
                self.received_at.elapsed() < PASSIVE_EVENT_TTL
                    && self.used_count < PASSIVE_EVENT_MAX_REPLIES
            }
        }
    }
}

/// Tracks the most recent passive reply anchor per `(scope, openid)` target.
#[derive(Default)]
struct PassiveAnchorStore {
    anchors: HashMap<QqTarget, PassiveAnchor>,
}

impl PassiveAnchorStore {
    fn prune_expired(&mut self) {
        self.anchors.retain(|_, anchor| anchor.is_usable());
    }

    fn record_msg_id(&mut self, target: QqTarget, msg_id: String) {
        if msg_id.is_empty() {
            return;
        }
        self.prune_expired();
        self.anchors.insert(
            target,
            PassiveAnchor {
                kind: PassiveAnchorKind::MsgId(msg_id),
                received_at: Instant::now(),
                used_count: 0,
            },
        );
    }

    /// Record an interaction `event_id` unless the target already has a usable
    /// longer-lived `MsgId` anchor.
    fn record_event_id(&mut self, target: QqTarget, event_id: String) {
        if event_id.is_empty() {
            return;
        }
        self.prune_expired();
        if let Some(existing) = self.anchors.get(&target) {
            if matches!(existing.kind, PassiveAnchorKind::MsgId(_)) && existing.is_usable() {
                return;
            }
        }
        self.anchors.insert(
            target,
            PassiveAnchor {
                kind: PassiveAnchorKind::EventId(event_id),
                received_at: Instant::now(),
                used_count: 0,
            },
        );
    }

    /// Reserve one passive reply slot for `target`, returning `(msg_id, event_id)`.
    fn take_reply_anchor(&mut self, target: &QqTarget) -> (Option<String>, Option<String>) {
        let Some(anchor) = self.anchors.get_mut(target) else {
            return (None, None);
        };
        if !anchor.is_usable() {
            self.anchors.remove(target);
            return (None, None);
        }
        anchor.used_count = anchor.used_count.saturating_add(1);
        match &anchor.kind {
            PassiveAnchorKind::MsgId(id) => (Some(id.clone()), None),
            PassiveAnchorKind::EventId(id) => (None, Some(id.clone())),
        }
    }

    /// Clear anchor for `target` (e.g., when platform rejects it as expired/exhausted).
    fn invalidate(&mut self, target: &QqTarget) {
        self.anchors.remove(target);
    }
}

#[derive(Default)]
struct DedupeRing {
    queue: VecDeque<String>,
}

impl DedupeRing {
    /// Returns `true` if `id` is newly seen, `false` if duplicate.
    fn insert_if_new(&mut self, id: &str) -> bool {
        if id.is_empty() {
            return true;
        }
        if self.queue.iter().any(|existing| existing == id) {
            return false;
        }
        if self.queue.len() >= DEDUPE_CACHE_CAP {
            self.queue.pop_front();
        }
        self.queue.push_back(id.to_string());
        true
    }
}

struct SendAttemptError {
    err: ChatChannelError,
    /// True only when the platform rejected a request with a non-rate-limit 4xx
    /// client/API error, making a proactive retry without the passive anchor safe.
    anchor_possibly_invalid: bool,
}

// ── Wire structs ──

#[derive(Serialize)]
struct AccessTokenRequest<'a> {
    #[serde(rename = "appId")]
    app_id: &'a str,
    #[serde(rename = "clientSecret")]
    client_secret: &'a str,
}

#[derive(Deserialize)]
struct AccessTokenResponse {
    access_token: Option<String>,
    #[serde(default, deserialize_with = "deserialize_u64_or_string")]
    expires_in: u64,
    code: Option<i64>,
    message: Option<String>,
}

fn deserialize_u64_or_string<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrU64 {
        U64(u64),
        String(String),
    }

    match Option::<StringOrU64>::deserialize(deserializer)? {
        Some(StringOrU64::U64(v)) => Ok(v),
        Some(StringOrU64::String(s)) => Ok(s.trim().parse::<u64>().unwrap_or(7200)),
        None => Ok(7200),
    }
}

#[derive(Deserialize)]
struct GatewayUrlResponse {
    url: Option<String>,
    code: Option<i64>,
    message: Option<String>,
}

#[derive(Deserialize)]
struct WsPayload {
    op: u64,
    #[serde(default)]
    d: serde_json::Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

#[derive(Deserialize)]
struct SendMessageResponse {
    id: Option<String>,
    code: Option<i64>,
    message: Option<String>,
}

// ── Inline Keyboard wire structs ──

#[derive(Debug, Clone, Serialize)]
struct QqKeyboard {
    content: QqKeyboardContent,
}

#[derive(Debug, Clone, Serialize)]
struct QqKeyboardContent {
    rows: Vec<QqKeyboardRow>,
}

#[derive(Debug, Clone, Serialize)]
struct QqKeyboardRow {
    buttons: Vec<QqKeyboardButton>,
}

#[derive(Debug, Clone, Serialize)]
struct QqKeyboardButton {
    id: String,
    render_data: QqButtonRenderData,
    action: QqButtonAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct QqButtonRenderData {
    label: String,
    visited_label: String,
    style: u8,
}

#[derive(Debug, Clone, Serialize)]
struct QqButtonAction {
    #[serde(rename = "type")]
    action_type: u8,
    permission: QqButtonPermission,
    data: String,
    click_limit: u8,
}

#[derive(Debug, Clone, Serialize)]
struct QqButtonPermission {
    #[serde(rename = "type")]
    permission_type: u8,
}

pub struct QqBackend {
    channel_id: i32,
    app_id: String,
    app_secret: String,
    allowed_openids: Vec<String>,
    markdown_support: bool,
    db: Option<DatabaseConnection>,
    default_target: Arc<RwLock<Option<QqTarget>>>,
    reply_anchors: Arc<Mutex<PassiveAnchorStore>>,
    client: reqwest::Client,
    token_state: TokenState,
    status: Arc<Mutex<ChannelConnectionStatus>>,
    shutdown_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
}

impl QqBackend {
    pub fn new(
        channel_id: i32,
        config: QqConfig,
        app_secret: String,
        db: Option<DatabaseConnection>,
    ) -> Self {
        let initial_target = match (
            config.target_type.as_deref().and_then(QqScope::parse),
            config
                .target_openid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(scope), Some(openid)) => Some(QqTarget {
                scope,
                openid: openid.to_string(),
            }),
            (None, Some(openid)) => Some(QqTarget {
                scope: QqScope::C2c,
                openid: openid.to_string(),
            }),
            _ => None,
        };

        let allowed_openids = config
            .allowed_openids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();

        Self {
            channel_id,
            app_id: config.app_id.trim().to_string(),
            app_secret: app_secret.trim().to_string(),
            allowed_openids,
            markdown_support: config.markdown_support,
            db,
            default_target: Arc::new(RwLock::new(initial_target)),
            reply_anchors: Arc::new(Mutex::new(PassiveAnchorStore::default())),
            client,
            token_state: TokenState::new(),
            status: Arc::new(Mutex::new(ChannelConnectionStatus::Disconnected)),
            shutdown_tx: Mutex::new(None),
        }
    }

    async fn get_access_token(&self) -> Result<String, ChatChannelError> {
        fetch_access_token(&self.client, &self.app_id, &self.app_secret, &self.token_state).await
    }

    async fn resolve_target(
        &self,
        target: Option<&ChannelMessageTarget>,
    ) -> Result<QqTarget, ChatChannelError> {
        if let Some(t) = target {
            if let Some(chat_id) = t.chat_id.as_deref().filter(|s| !s.is_empty()) {
                let scope = match t.thread_kind.as_deref() {
                    Some(QQ_GROUP_THREAD_KIND) => QqScope::Group,
                    _ => QqScope::C2c,
                };
                return Ok(QqTarget {
                    scope,
                    openid: chat_id.to_string(),
                });
            }
        }

        if let Some(default) = self.default_target.read().await.clone() {
            return Ok(default);
        }

        Err(ChatChannelError::SendFailed(
            "No QQ target OpenID configured yet. Send a message to the bot first or set a target OpenID in channel settings."
                .to_string(),
        ))
    }

    async fn send_payload(
        &self,
        qq_target: &QqTarget,
        text: &str,
        keyboard: Option<&QqKeyboard>,
    ) -> Result<SentMessageId, ChatChannelError> {
        let chunks = split_utf8_chunks(text, QQ_MAX_MSG_BYTES);
        if chunks.is_empty() {
            return Ok(SentMessageId(String::new()));
        }

        let last_idx = chunks.len() - 1;
        let mut last_id = String::new();

        for (idx, chunk) in chunks.iter().enumerate() {
            let chunk_keyboard = if idx == last_idx { keyboard } else { None };
            let (msg_id, event_id) = {
                let mut store = self.reply_anchors.lock().await;
                store.take_reply_anchor(qq_target)
            };

            let had_anchor = msg_id.is_some() || event_id.is_some();
            match self
                .post_single_message(
                    qq_target,
                    chunk,
                    msg_id.as_deref(),
                    event_id.as_deref(),
                    chunk_keyboard,
                )
                .await
            {
                Ok(id) => last_id = id,
                Err(attempt_err) if had_anchor && attempt_err.anchor_possibly_invalid => {
                    // Passive anchor likely expired or reached reply limit; retry proactively once
                    // (preserving any inline keyboard so buttons aren't silently dropped on a
                    // stale interaction `event_id`).
                    tracing::warn!(
                        "[QQ] passive reply rejected for {:?}: {}; retrying proactively",
                        qq_target.scope,
                        attempt_err.err
                    );
                    self.reply_anchors.lock().await.invalidate(qq_target);
                    last_id = self
                        .post_single_message(qq_target, chunk, None, None, chunk_keyboard)
                        .await
                        .map_err(|e| e.err)?;
                }
                Err(attempt_err) => return Err(attempt_err.err),
            }
        }

        Ok(SentMessageId(last_id))
    }

    async fn send_interactive_to_qq_target(
        &self,
        qq_target: &QqTarget,
        message: &InteractiveMessage,
    ) -> Result<SentMessageId, ChatChannelError> {
        let keyboard = build_qq_keyboard(message);
        if keyboard.is_none() {
            let text = format_rich_message_for_qq(&message.base, self.markdown_support);
            return self.send_payload(qq_target, &text, None).await;
        }

        let text = format_interactive_qq_message(message, self.markdown_support);
        match self.send_payload(qq_target, &text, keyboard.as_ref()).await {
            Ok(id) => Ok(id),
            Err(err) => {
                // Gracefully fall back to plain rich text if the bot lacks inline keyboard
                // permission or the platform rejects the keyboard payload.
                tracing::warn!(
                    "[QQ] channel {} interactive keyboard send failed ({err}); falling back to plain text",
                    self.channel_id
                );
                let fallback =
                    format_rich_message_for_qq(&message.to_rich_fallback(), self.markdown_support);
                self.send_payload(qq_target, &fallback, None).await
            }
        }
    }

    async fn post_single_message(
        &self,
        qq_target: &QqTarget,
        content: &str,
        msg_id: Option<&str>,
        event_id: Option<&str>,
        keyboard: Option<&QqKeyboard>,
    ) -> Result<String, SendAttemptError> {
        let url = qq_target.scope.message_path(&qq_target.openid);
        let body = build_outbound_body(
            content,
            self.markdown_support,
            msg_id,
            event_id,
            keyboard,
        );

        let mut token = self.get_access_token().await.map_err(|err| SendAttemptError {
            err,
            anchor_possibly_invalid: false,
        })?;

        for attempt in 0..2 {
            let resp = self
                .client
                .post(&url)
                .header("Authorization", format!("QQBot {token}"))
                .json(&body)
                .send()
                .await
                .map_err(|e| SendAttemptError {
                    err: ChatChannelError::SendFailed(e.to_string()),
                    anchor_possibly_invalid: false,
                })?;

            let status = resp.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                self.token_state.invalidate().await;
                token = self.get_access_token().await.map_err(|err| SendAttemptError {
                    err,
                    anchor_possibly_invalid: false,
                })?;
                continue;
            }

            let resp_text = resp.text().await.map_err(|e| SendAttemptError {
                err: ChatChannelError::SendFailed(e.to_string()),
                anchor_possibly_invalid: false,
            })?;

            if !status.is_success() {
                let anchor_possibly_invalid = status.is_client_error()
                    && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                    && status != reqwest::StatusCode::UNAUTHORIZED;
                return Err(SendAttemptError {
                    err: ChatChannelError::SendFailed(format!(
                        "HTTP {}: {}",
                        status.as_u16(),
                        truncate_error(&resp_text, 240)
                    )),
                    anchor_possibly_invalid,
                });
            }

            if let Ok(parsed) = serde_json::from_str::<SendMessageResponse>(&resp_text) {
                if let Some(code) = parsed.code.filter(|&c| c != 0) {
                    return Err(SendAttemptError {
                        err: ChatChannelError::SendFailed(format!(
                            "QQ API error code={code}: {}",
                            parsed.message.unwrap_or_default()
                        )),
                        anchor_possibly_invalid: true,
                    });
                }
                return Ok(parsed.id.unwrap_or_default());
            }

            return Ok(String::new());
        }

        Err(SendAttemptError {
            err: ChatChannelError::SendFailed(
                "QQ API request unauthorized after token refresh".to_string(),
            ),
            anchor_possibly_invalid: false,
        })
    }

    async fn start_ws_receiver(
        &self,
        command_tx: mpsc::Sender<IncomingCommand>,
    ) -> Result<(), ChatChannelError> {
        // Validate credentials and fetch initial WS URL once, then hand both to the task.
        let (initial_token, initial_ws_url) = fetch_gateway_url_with_refresh(
            &self.client,
            &self.app_id,
            &self.app_secret,
            &self.token_state,
        )
        .await?;

        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
        *self.shutdown_tx.lock().await = Some(shutdown_tx.clone());

        let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();

        let channel_id = self.channel_id;
        let app_id = self.app_id.clone();
        let app_secret = self.app_secret.clone();
        let allowed_openids = self.allowed_openids.clone();
        let db = self.db.clone();
        let default_target = self.default_target.clone();
        let reply_anchors = self.reply_anchors.clone();
        let client = self.client.clone();
        let token_state = self.token_state.clone();
        let status = self.status.clone();

        tokio::spawn(async move {
            let mut retry_count = 0u32;
            let mut intents = QQ_WS_INTENTS;
            let mut session_id: Option<String> = None;
            let mut last_seq: Option<u64> = None;
            let mut dedupe = DedupeRing::default();
            let mut ready_tx = Some(ready_tx);
            let mut prefetched = Some((initial_token, initial_ws_url));

            loop {
                if *shutdown_rx.borrow() {
                    break;
                }

                let (token, ws_url) = if let Some(first) = prefetched.take() {
                    first
                } else {
                    let fetched = tokio::select! {
                        res = fetch_gateway_url_with_refresh(&client, &app_id, &app_secret, &token_state) => res,
                        _ = shutdown_rx.changed() => break,
                    };
                    match fetched {
                        Ok(pair) => pair,
                        Err(e) => {
                            tracing::error!("[QQ] channel {channel_id} gateway fetch failed: {e}");
                            *status.lock().await = ChannelConnectionStatus::Error;
                            let delay = Duration::from_secs(2u64.pow(retry_count.min(5)));
                            retry_count += 1;
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => continue,
                                _ = shutdown_rx.changed() => break,
                            }
                        }
                    }
                };

                let ws_connect = tokio::select! {
                    res = tokio::time::timeout(WS_CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&ws_url)) => res,
                    _ = shutdown_rx.changed() => break,
                };

                let ws_stream = match ws_connect {
                    Ok(Ok((stream, _))) => {
                        tracing::info!("[QQ] channel {channel_id} WebSocket connected");
                        stream
                    }
                    Ok(Err(e)) => {
                        tracing::error!("[QQ] channel {channel_id} WebSocket connect failed: {e}");
                        *status.lock().await = ChannelConnectionStatus::Error;
                        let delay = Duration::from_secs(2u64.pow(retry_count.min(5)));
                        retry_count += 1;
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => continue,
                            _ = shutdown_rx.changed() => break,
                        }
                    }
                    Err(_) => {
                        tracing::error!("[QQ] channel {channel_id} WebSocket handshake timed out");
                        *status.lock().await = ChannelConnectionStatus::Error;
                        let delay = Duration::from_secs(2u64.pow(retry_count.min(5)));
                        retry_count += 1;
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => continue,
                            _ = shutdown_rx.changed() => break,
                        }
                    }
                };

                let (mut write, mut read) = ws_stream.split();
                let mut heartbeat_interval: Option<tokio::time::Interval> = None;
                let mut awaiting_ack = false;
                let mut immediate_reconnect = false;
                let mut custom_delay: Option<Duration> = None;

                loop {
                    tokio::select! {
                        _ = async {
                            if let Some(iv) = heartbeat_interval.as_mut() {
                                iv.tick().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {
                            if awaiting_ack {
                                tracing::warn!("[QQ] channel {channel_id} heartbeat ACK timed out; reconnecting");
                                break;
                            }
                            let hb = serde_json::json!({ "op": OP_HEARTBEAT, "d": last_seq });
                            if let Err(e) = write.send(tungstenite::Message::Text(hb.to_string().into())).await {
                                tracing::warn!("[QQ] channel {channel_id} heartbeat send failed: {e}");
                                break;
                            }
                            awaiting_ack = true;
                        }
                        msg = read.next() => {
                            match msg {
                                Some(Ok(tungstenite::Message::Text(text))) => {
                                    let Ok(payload) = serde_json::from_str::<WsPayload>(&text) else {
                                        tracing::debug!("[QQ] channel {channel_id} ignoring unparseable WS frame");
                                        continue;
                                    };

                                    if let Some(s) = payload.s {
                                        last_seq = Some(s);
                                    }

                                    match payload.op {
                                        OP_HELLO => {
                                            let interval_ms = payload
                                                .d
                                                .get("heartbeat_interval")
                                                .and_then(|v| v.as_u64())
                                                .unwrap_or(30_000)
                                                .max(5_000);
                                            let mut iv = tokio::time::interval(Duration::from_millis(interval_ms));
                                            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                                            iv.tick().await;
                                            heartbeat_interval = Some(iv);
                                            awaiting_ack = false;

                                            let auth_frame = if let (Some(sid), Some(seq)) = (session_id.as_ref(), last_seq) {
                                                serde_json::json!({
                                                    "op": OP_RESUME,
                                                    "d": {
                                                        "token": format!("QQBot {token}"),
                                                        "session_id": sid,
                                                        "seq": seq,
                                                    }
                                                })
                                            } else {
                                                serde_json::json!({
                                                    "op": OP_IDENTIFY,
                                                    "d": {
                                                        "token": format!("QQBot {token}"),
                                                        "intents": intents,
                                                        "shard": [0, 1],
                                                    }
                                                })
                                            };

                                            if let Err(e) = write.send(tungstenite::Message::Text(auth_frame.to_string().into())).await {
                                                tracing::error!("[QQ] channel {channel_id} auth frame send failed: {e}");
                                                break;
                                            }
                                        }
                                        OP_HEARTBEAT => {
                                            let hb = serde_json::json!({ "op": OP_HEARTBEAT, "d": last_seq });
                                            let _ = write.send(tungstenite::Message::Text(hb.to_string().into())).await;
                                        }
                                        OP_HEARTBEAT_ACK => {
                                            awaiting_ack = false;
                                        }
                                        OP_RECONNECT => {
                                            tracing::info!("[QQ] channel {channel_id} received OP 7 Reconnect");
                                            immediate_reconnect = true;
                                            break;
                                        }
                                        OP_INVALID_SESSION => {
                                            let resumable = payload.d.as_bool().unwrap_or(false);
                                            tracing::warn!("[QQ] channel {channel_id} received OP 9 InvalidSession (resumable={resumable})");
                                            if !resumable {
                                                session_id = None;
                                                last_seq = None;
                                            }
                                            break;
                                        }
                                        OP_DISPATCH => {
                                            let event_type = payload.t.as_deref().unwrap_or("");
                                            match event_type {
                                                "READY" => {
                                                    if let Some(sid) = payload.d.get("session_id").and_then(|v| v.as_str()) {
                                                        session_id = Some(sid.to_string());
                                                    }
                                                    retry_count = 0;
                                                    *status.lock().await = ChannelConnectionStatus::Connected;
                                                    if let Some(tx) = ready_tx.take() {
                                                        let _ = tx.send(Ok(()));
                                                    }
                                                    tracing::info!("[QQ] channel {channel_id} Gateway READY (intents={intents})");
                                                }
                                                "RESUMED" => {
                                                    retry_count = 0;
                                                    *status.lock().await = ChannelConnectionStatus::Connected;
                                                    if let Some(tx) = ready_tx.take() {
                                                        let _ = tx.send(Ok(()));
                                                    }
                                                    tracing::info!("[QQ] channel {channel_id} Gateway RESUMED");
                                                }
                                                "C2C_MESSAGE_CREATE" => {
                                                    if let Some(parsed) = parse_c2c_message(&payload.d) {
                                                        if !dedupe.insert_if_new(&parsed.msg_id) {
                                                            continue;
                                                        }
                                                        if !is_allowed_sender(&allowed_openids, &parsed.sender_id, None) {
                                                            tracing::debug!("[QQ] channel {channel_id} ignored C2C from unauthorized openid");
                                                            continue;
                                                        }
                                                        let qq_target = QqTarget {
                                                            scope: QqScope::C2c,
                                                            openid: parsed.sender_id.clone(),
                                                        };
                                                        reply_anchors.lock().await.record_msg_id(
                                                            qq_target.clone(),
                                                            parsed.msg_id.clone(),
                                                        );
                                                        maybe_learn_default_target(
                                                            channel_id,
                                                            &default_target,
                                                            db.as_ref(),
                                                            qq_target,
                                                        ).await;

                                                        let target = ChannelMessageTarget::qq_c2c(
                                                            channel_id,
                                                            parsed.sender_id.clone(),
                                                            Some(serde_json::json!({ "msg_id": parsed.msg_id })),
                                                        );
                                                        let _ = command_tx.send(IncomingCommand {
                                                            channel_id,
                                                            sender_id: parsed.sender_id,
                                                            command_text: parsed.text,
                                                            callback_data: None,
                                                            target,
                                                            metadata: payload.d,
                                                        }).await;
                                                    }
                                                }
                                                "GROUP_AT_MESSAGE_CREATE" => {
                                                    if let Some(parsed) = parse_group_at_message(&payload.d) {
                                                        if !dedupe.insert_if_new(&parsed.msg_id) {
                                                            continue;
                                                        }
                                                        if !is_allowed_sender(
                                                            &allowed_openids,
                                                            &parsed.sender_id,
                                                            Some(&parsed.group_openid),
                                                        ) {
                                                            tracing::debug!("[QQ] channel {channel_id} ignored group message from unauthorized openid");
                                                            continue;
                                                        }
                                                        let qq_target = QqTarget {
                                                            scope: QqScope::Group,
                                                            openid: parsed.group_openid.clone(),
                                                        };
                                                        reply_anchors.lock().await.record_msg_id(
                                                            qq_target.clone(),
                                                            parsed.msg_id.clone(),
                                                        );
                                                        maybe_learn_default_target(
                                                            channel_id,
                                                            &default_target,
                                                            db.as_ref(),
                                                            qq_target,
                                                        ).await;

                                                        let target = ChannelMessageTarget::qq_group(
                                                            channel_id,
                                                            parsed.group_openid,
                                                            Some(serde_json::json!({ "msg_id": parsed.msg_id })),
                                                        );
                                                        let _ = command_tx.send(IncomingCommand {
                                                            channel_id,
                                                            sender_id: parsed.sender_id,
                                                            command_text: parsed.text,
                                                            callback_data: None,
                                                            target,
                                                            metadata: payload.d,
                                                        }).await;
                                                    }
                                                }
                                                "INTERACTION_CREATE" => {
                                                    if let Some(parsed) = parse_interaction_event(&payload.d) {
                                                        if !dedupe.insert_if_new(&parsed.interaction_id) {
                                                            continue;
                                                        }

                                                        let group_opt = if parsed.scope == QqScope::Group {
                                                            Some(parsed.target_openid.as_str())
                                                        } else {
                                                            None
                                                        };
                                                        if !is_allowed_sender(&allowed_openids, &parsed.sender_id, group_opt) {
                                                            tracing::debug!("[QQ] channel {channel_id} ignored interaction from unauthorized openid");
                                                            continue;
                                                        }

                                                        // Acknowledge authorized clicks within 3s on a detached task.
                                                        let ack_client = client.clone();
                                                        let ack_app_id = app_id.clone();
                                                        let ack_secret = app_secret.clone();
                                                        let ack_token_state = token_state.clone();
                                                        let ack_id = parsed.interaction_id.clone();
                                                        tokio::spawn(async move {
                                                            if let Err(e) = acknowledge_interaction(
                                                                &ack_client,
                                                                &ack_app_id,
                                                                &ack_secret,
                                                                &ack_token_state,
                                                                &ack_id,
                                                            ).await {
                                                                tracing::warn!("[QQ] failed to ack interaction {ack_id}: {e}");
                                                            }
                                                        });

                                                        let qq_target = QqTarget {
                                                            scope: parsed.scope.clone(),
                                                            openid: parsed.target_openid.clone(),
                                                        };
                                                        reply_anchors.lock().await.record_event_id(
                                                            qq_target.clone(),
                                                            parsed.interaction_id.clone(),
                                                        );
                                                        maybe_learn_default_target(
                                                            channel_id,
                                                            &default_target,
                                                            db.as_ref(),
                                                            qq_target,
                                                        ).await;

                                                        let payload_meta = Some(serde_json::json!({
                                                            "event_id": parsed.interaction_id
                                                        }));
                                                        let target = match parsed.scope {
                                                            QqScope::C2c => ChannelMessageTarget::qq_c2c(
                                                                channel_id,
                                                                parsed.target_openid,
                                                                payload_meta,
                                                            ),
                                                            QqScope::Group => ChannelMessageTarget::qq_group(
                                                                channel_id,
                                                                parsed.target_openid,
                                                                payload_meta,
                                                            ),
                                                        };
                                                        let _ = command_tx.send(IncomingCommand {
                                                            channel_id,
                                                            sender_id: parsed.sender_id,
                                                            command_text: parsed.button_data.clone(),
                                                            callback_data: Some(parsed.button_data),
                                                            target,
                                                            metadata: payload.d,
                                                        }).await;
                                                    }
                                                }
                                                other => {
                                                    tracing::debug!("[QQ] channel {channel_id} ignored event: {other}");
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                Some(Ok(tungstenite::Message::Ping(data))) => {
                                    let _ = write.send(tungstenite::Message::Pong(data)).await;
                                }
                                Some(Ok(tungstenite::Message::Close(frame))) => {
                                    let close_code = frame.as_ref().map(|f| u16::from(f.code));
                                    tracing::warn!("[QQ] channel {channel_id} WebSocket closed: code={close_code:?}");
                                    match close_code {
                                        Some(4004) => {
                                            session_id = None;
                                            last_seq = None;
                                            token_state.invalidate().await;
                                            if let Some(tx) = ready_tx.take() {
                                                let _ = tx.send(Err("QQ Gateway authentication failed (code 4004)".to_string()));
                                                break;
                                            }
                                        }
                                        Some(4006 | 4007 | 4009) => {
                                            session_id = None;
                                            last_seq = None;
                                        }
                                        Some(4014) => {
                                            session_id = None;
                                            last_seq = None;
                                            if (intents & QQ_INTENT_INTERACTION) != 0 {
                                                tracing::warn!(
                                                    "[QQ] channel {channel_id} INTERACTION intent (1<<26) disallowed (code 4014); falling back to GROUP_AND_C2C only"
                                                );
                                                intents = QQ_INTENT_GROUP_AND_C2C;
                                                immediate_reconnect = true;
                                            } else {
                                                tracing::error!(
                                                    "[QQ] channel {channel_id} GROUP_AND_C2C intent disallowed (code 4014)"
                                                );
                                                if let Some(tx) = ready_tx.take() {
                                                    let _ = tx.send(Err("QQ Gateway disallowed intents (code 4014)".to_string()));
                                                    break;
                                                }
                                                custom_delay = Some(Duration::from_secs(60));
                                            }
                                        }
                                        Some(4914 | 4915) => {
                                            tracing::error!(
                                                "[QQ] channel {channel_id} bot is offline or banned on QQ Open Platform (code={close_code:?})"
                                            );
                                            if let Some(tx) = ready_tx.take() {
                                                let _ = tx.send(Err(format!(
                                                    "QQ bot is offline or banned (code {close_code:?})"
                                                )));
                                                break;
                                            }
                                            custom_delay = Some(Duration::from_secs(60));
                                        }
                                        _ => {}
                                    }
                                    break;
                                }
                                Some(Err(e)) => {
                                    tracing::error!("[QQ] channel {channel_id} WebSocket read error: {e}");
                                    break;
                                }
                                None => {
                                    tracing::warn!("[QQ] channel {channel_id} WebSocket stream ended");
                                    break;
                                }
                                _ => {}
                            }
                        }
                        _ = shutdown_rx.changed() => {
                            let _ = write.close().await;
                            break;
                        }
                    }
                }

                if *shutdown_rx.borrow() {
                    break;
                }

                let delay = if immediate_reconnect {
                    Duration::from_secs(1)
                } else if let Some(d) = custom_delay {
                    d
                } else {
                    let d = Duration::from_secs(2u64.pow(retry_count.min(5)));
                    retry_count = retry_count.saturating_add(1);
                    d
                };

                *status.lock().await = ChannelConnectionStatus::Connecting;
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = shutdown_rx.changed() => break,
                }
            }

            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(Err("QQ WebSocket receiver stopped before READY".to_string()));
            }
            *status.lock().await = ChannelConnectionStatus::Disconnected;
            tracing::info!("[QQ] channel {channel_id} WebSocket receiver stopped");
        });

        // Wait for initial READY so `start()` returns only once truly Connected.
        match tokio::time::timeout(INITIAL_READY_TIMEOUT, ready_rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(msg))) => {
                let _ = shutdown_tx.send(true);
                *self.shutdown_tx.lock().await = None;
                *self.status.lock().await = ChannelConnectionStatus::Error;
                Err(ChatChannelError::ConnectionFailed(msg))
            }
            Ok(Err(_)) => {
                let _ = shutdown_tx.send(true);
                *self.shutdown_tx.lock().await = None;
                *self.status.lock().await = ChannelConnectionStatus::Error;
                Err(ChatChannelError::ConnectionFailed(
                    "QQ Gateway closed before READY".to_string(),
                ))
            }
            Err(_) => {
                let _ = shutdown_tx.send(true);
                *self.shutdown_tx.lock().await = None;
                *self.status.lock().await = ChannelConnectionStatus::Error;
                Err(ChatChannelError::ConnectionFailed(
                    "Timed out waiting for QQ Gateway READY".to_string(),
                ))
            }
        }
    }
}

#[async_trait]
impl ChatChannelBackend for QqBackend {
    fn channel_type(&self) -> ChannelType {
        ChannelType::Qq
    }

    async fn start(
        &self,
        command_tx: mpsc::Sender<IncomingCommand>,
    ) -> Result<(), ChatChannelError> {
        *self.status.lock().await = ChannelConnectionStatus::Connecting;
        if let Err(e) = self.start_ws_receiver(command_tx).await {
            *self.status.lock().await = ChannelConnectionStatus::Error;
            return Err(e);
        }
        Ok(())
    }

    async fn stop(&self) -> Result<(), ChatChannelError> {
        if let Some(tx) = self.shutdown_tx.lock().await.take() {
            let _ = tx.send(true);
        }
        *self.status.lock().await = ChannelConnectionStatus::Disconnected;
        Ok(())
    }

    async fn status(&self) -> ChannelConnectionStatus {
        *self.status.lock().await
    }

    async fn send_message(&self, text: &str) -> Result<SentMessageId, ChatChannelError> {
        let qq_target = self.resolve_target(None).await?;
        self.send_payload(&qq_target, text, None).await
    }

    async fn send_rich_message(
        &self,
        message: &RichMessage,
    ) -> Result<SentMessageId, ChatChannelError> {
        let qq_target = self.resolve_target(None).await?;
        let text = format_rich_message_for_qq(message, self.markdown_support);
        self.send_payload(&qq_target, &text, None).await
    }

    async fn send_rich_message_to(
        &self,
        message: &RichMessage,
        target: &ChannelMessageTarget,
    ) -> Result<SentMessageId, ChatChannelError> {
        let qq_target = self.resolve_target(Some(target)).await?;
        let text = format_rich_message_for_qq(message, self.markdown_support);
        self.send_payload(&qq_target, &text, None).await
    }

    async fn send_interactive_message(
        &self,
        message: &InteractiveMessage,
    ) -> Result<SentMessageId, ChatChannelError> {
        let qq_target = self.resolve_target(None).await?;
        self.send_interactive_to_qq_target(&qq_target, message).await
    }

    async fn send_interactive_message_to(
        &self,
        message: &InteractiveMessage,
        target: &ChannelMessageTarget,
    ) -> Result<SentMessageId, ChatChannelError> {
        let qq_target = self.resolve_target(Some(target)).await?;
        self.send_interactive_to_qq_target(&qq_target, message).await
    }

    async fn test_connection(&self) -> Result<(), ChatChannelError> {
        let _ = fetch_gateway_url_with_refresh(
            &self.client,
            &self.app_id,
            &self.app_secret,
            &self.token_state,
        )
        .await?;
        Ok(())
    }
}

// ── Protocol helpers ──

async fn fetch_access_token(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
    state: &TokenState,
) -> Result<String, ChatChannelError> {
    {
        let guard = state.cache.read().await;
        if let Some(cached) = guard.as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }
    }

    // Serialize concurrent token refreshes (double-checked locking).
    let _refresh_guard = state.refresh_lock.lock().await;
    {
        let guard = state.cache.read().await;
        if let Some(cached) = guard.as_ref() {
            if cached.expires_at > Instant::now() {
                return Ok(cached.token.clone());
            }
        }
    }

    let resp = client
        .post(QQ_TOKEN_URL)
        .json(&AccessTokenRequest {
            app_id,
            client_secret: app_secret,
        })
        .send()
        .await
        .map_err(|e| {
            ChatChannelError::AuthenticationFailed(format!("QQ token request failed: {e}"))
        })?;

    let status = resp.status();
    let body_text = resp.text().await.map_err(|e| {
        ChatChannelError::AuthenticationFailed(format!("QQ token read failed: {e}"))
    })?;

    if !status.is_success() {
        return Err(ChatChannelError::AuthenticationFailed(format!(
            "QQ token HTTP {}: {}",
            status.as_u16(),
            truncate_error(&body_text, 200)
        )));
    }

    let parsed: AccessTokenResponse = serde_json::from_str(&body_text).map_err(|e| {
        ChatChannelError::AuthenticationFailed(format!("Invalid QQ token response: {e}"))
    })?;

    let Some(token) = parsed.access_token.filter(|t| !t.is_empty()) else {
        return Err(ChatChannelError::AuthenticationFailed(format!(
            "QQ token error code={:?}: {}",
            parsed.code,
            parsed.message.unwrap_or_default()
        )));
    };

    let ttl = parsed
        .expires_in
        .saturating_sub(TOKEN_REFRESH_MARGIN_SECS)
        .max(60);
    *state.cache.write().await = Some(TokenCache {
        token: token.clone(),
        expires_at: Instant::now() + Duration::from_secs(ttl),
    });

    Ok(token)
}

async fn fetch_gateway_url_with_refresh(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
    token_state: &TokenState,
) -> Result<(String, String), ChatChannelError> {
    let mut token = fetch_access_token(client, app_id, app_secret, token_state).await?;
    for attempt in 0..2 {
        let resp = client
            .get(format!("{QQ_API_BASE_URL}/gateway"))
            .header("Authorization", format!("QQBot {token}"))
            .send()
            .await
            .map_err(|e| {
                ChatChannelError::ConnectionFailed(format!("QQ gateway request failed: {e}"))
            })?;

        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            token_state.invalidate().await;
            token = fetch_access_token(client, app_id, app_secret, token_state).await?;
            continue;
        }

        let body_text = resp.text().await.map_err(|e| {
            ChatChannelError::ConnectionFailed(format!("QQ gateway read failed: {e}"))
        })?;

        if !status.is_success() {
            return Err(ChatChannelError::ConnectionFailed(format!(
                "QQ gateway HTTP {}: {}",
                status.as_u16(),
                truncate_error(&body_text, 200)
            )));
        }

        let parsed: GatewayUrlResponse = serde_json::from_str(&body_text).map_err(|e| {
            ChatChannelError::ConnectionFailed(format!("Invalid QQ gateway response: {e}"))
        })?;

        let url = parsed.url.filter(|u| !u.is_empty()).ok_or_else(|| {
            ChatChannelError::ConnectionFailed(format!(
                "QQ gateway missing url (code={:?}: {})",
                parsed.code,
                parsed.message.unwrap_or_default()
            ))
        })?;
        return Ok((token, url));
    }

    Err(ChatChannelError::AuthenticationFailed(
        "QQ gateway unauthorized after token refresh".to_string(),
    ))
}

async fn acknowledge_interaction(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
    token_state: &TokenState,
    interaction_id: &str,
) -> Result<(), ChatChannelError> {
    let url = format!("{QQ_API_BASE_URL}/interactions/{interaction_id}");
    let mut token = fetch_access_token(client, app_id, app_secret, token_state).await?;

    for attempt in 0..2 {
        let resp = client
            .put(&url)
            .header("Authorization", format!("QQBot {token}"))
            .json(&serde_json::json!({ "code": 0 }))
            .send()
            .await
            .map_err(|e| ChatChannelError::SendFailed(e.to_string()))?;

        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            token_state.invalidate().await;
            token = fetch_access_token(client, app_id, app_secret, token_state).await?;
            continue;
        }

        if !status.is_success() {
            let code = status.as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(ChatChannelError::SendFailed(format!(
                "interaction ack HTTP {code}: {}",
                truncate_error(&text, 160)
            )));
        }
        return Ok(());
    }

    Err(ChatChannelError::SendFailed(
        "interaction ack unauthorized after token refresh".to_string(),
    ))
}

async fn maybe_learn_default_target(
    channel_id: i32,
    default_target: &Arc<RwLock<Option<QqTarget>>>,
    db: Option<&DatabaseConnection>,
    learned: QqTarget,
) {
    {
        let mut guard = default_target.write().await;
        if guard.is_some() {
            return;
        }
        *guard = Some(learned.clone());
    }

    tracing::info!(
        "[QQ] channel {channel_id} learned default target: {}:{}",
        learned.scope.as_str(),
        learned.openid
    );

    let Some(db) = db else {
        return;
    };

    match chat_channel_service::get_by_id(db, channel_id).await {
        Ok(Some(model)) => {
            let Ok(mut cfg_val) = serde_json::from_str::<serde_json::Value>(&model.config_json)
            else {
                tracing::warn!(
                    "[QQ] channel {channel_id} config_json is invalid JSON; skipping learned target persist"
                );
                return;
            };
            let Some(obj) = cfg_val.as_object_mut() else {
                return;
            };

            if let Some(existing_openid) = obj
                .get("target_openid")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                // DB already has an authoritative target; sync memory to match DB.
                let existing_scope = obj
                    .get("target_type")
                    .and_then(|v| v.as_str())
                    .and_then(QqScope::parse)
                    .unwrap_or(QqScope::C2c);
                *default_target.write().await = Some(QqTarget {
                    scope: existing_scope,
                    openid: existing_openid.to_string(),
                });
                return;
            }

            obj.insert(
                "target_type".to_string(),
                serde_json::Value::String(learned.scope.as_str().to_string()),
            );
            obj.insert(
                "target_openid".to_string(),
                serde_json::Value::String(learned.openid),
            );
            if let Ok(new_json) = serde_json::to_string(&cfg_val) {
                if let Err(e) = chat_channel_service::update(
                    db,
                    channel_id,
                    None,
                    None,
                    Some(new_json),
                    None,
                    None,
                    None,
                )
                .await
                {
                    tracing::warn!(
                        "[QQ] channel {channel_id} failed to persist learned target: {e}"
                    );
                }
            }
        }
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(
                "[QQ] channel {channel_id} failed to load channel for target persist: {e}"
            );
        }
    }
}

// ── Inbound event parsing ──

#[derive(Debug, PartialEq, Eq)]
struct ParsedC2cMessage {
    sender_id: String,
    msg_id: String,
    text: String,
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedGroupAtMessage {
    group_openid: String,
    sender_id: String,
    msg_id: String,
    text: String,
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedInteractionEvent {
    interaction_id: String,
    scope: QqScope,
    target_openid: String,
    sender_id: String,
    button_data: String,
}

fn parse_c2c_message(d: &serde_json::Value) -> Option<ParsedC2cMessage> {
    let sender_id = d
        .pointer("/author/user_openid")
        .or_else(|| d.pointer("/author/id"))
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    if sender_id.is_empty() {
        return None;
    }
    let msg_id = d
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let text = d
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return None;
    }
    Some(ParsedC2cMessage {
        sender_id,
        msg_id,
        text,
    })
}

fn parse_group_at_message(d: &serde_json::Value) -> Option<ParsedGroupAtMessage> {
    let group_openid = d
        .get("group_openid")
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    let sender_id = d
        .pointer("/author/member_openid")
        .or_else(|| d.pointer("/author/user_openid"))
        .or_else(|| d.pointer("/author/id"))
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    if group_openid.is_empty() || sender_id.is_empty() {
        return None;
    }
    let msg_id = d
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let raw_content = d.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let text = strip_qq_mentions(raw_content);
    if text.is_empty() {
        return None;
    }
    Some(ParsedGroupAtMessage {
        group_openid,
        sender_id,
        msg_id,
        text,
    })
}

fn parse_interaction_event(d: &serde_json::Value) -> Option<ParsedInteractionEvent> {
    let interaction_id = d
        .get("id")
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    if interaction_id.is_empty() {
        return None;
    }

    let button_data = d
        .pointer("/data/resolved/button_data")
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    if button_data.is_empty() {
        return None;
    }

    match d.get("chat_type").and_then(|v| v.as_u64()) {
        Some(1) => {
            let group_openid = d
                .get("group_openid")
                .and_then(|v| v.as_str())?
                .trim()
                .to_string();
            let sender_id = d
                .get("group_member_openid")
                .or_else(|| d.get("user_openid"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if group_openid.is_empty() || sender_id.is_empty() {
                return None;
            }
            Some(ParsedInteractionEvent {
                interaction_id,
                scope: QqScope::Group,
                target_openid: group_openid,
                sender_id,
                button_data,
            })
        }
        Some(2) => {
            let user_openid = d
                .get("user_openid")
                .or_else(|| d.pointer("/author/user_openid"))
                .and_then(|v| v.as_str())?
                .trim()
                .to_string();
            if user_openid.is_empty() {
                return None;
            }
            Some(ParsedInteractionEvent {
                interaction_id,
                scope: QqScope::C2c,
                target_openid: user_openid.clone(),
                sender_id: user_openid,
                button_data,
            })
        }
        _ => None,
    }
}

fn strip_qq_mentions(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find("<@!") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        if let Some(end) = after.find('>') {
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn is_allowed_sender(
    allowed_openids: &[String],
    sender_id: &str,
    group_openid: Option<&str>,
) -> bool {
    if allowed_openids.is_empty() {
        return true;
    }
    allowed_openids.iter().any(|allowed| {
        allowed.eq_ignore_ascii_case(sender_id)
            || group_openid.is_some_and(|gid| allowed.eq_ignore_ascii_case(gid))
    })
}

// ── Outbound formatting & chunking ──

fn format_rich_message_for_qq(message: &RichMessage, markdown_support: bool) -> String {
    let rendered = format_rich_message_inner(message, markdown_support, false);
    if matches!(message.level, MessageLevel::Warning | MessageLevel::Error) {
        cap_qq_notification_text(&rendered, QQ_MAX_NOTIFICATION_BYTES)
    } else {
        rendered
    }
}

/// Format an interactive QQ card compactly when inline buttons are attached:
/// - For permission cards whose body is only the text `/approve | /deny` hint
///   (single line), omit that redundant line because the buttons are right below.
/// - Merge adjacent `Session` + `Agent` metadata fields onto one line.
/// - Enforce `QQ_MAX_NOTIFICATION_BYTES` so the card always lands as 1 message.
fn format_interactive_qq_message(message: &InteractiveMessage, markdown_support: bool) -> String {
    let is_permission = message
        .callback_context
        .get("kind")
        .and_then(|v| v.as_str())
        == Some("permission");
    let omit_command_hint_body = is_permission && is_single_line_permission_hint(&message.base.body);
    let rendered = format_rich_message_inner(&message.base, markdown_support, omit_command_hint_body);
    cap_qq_notification_text(&rendered, QQ_MAX_NOTIFICATION_BYTES)
}

fn is_single_line_permission_hint(body: &str) -> bool {
    let trimmed = body.trim();
    !trimmed.is_empty()
        && !trimmed.contains('\n')
        && (trimmed.contains("approve") || trimmed.contains("deny"))
}

fn is_session_label(k: &str) -> bool {
    matches!(k, "会话" | "會話" | "Session")
}

fn is_agent_label(k: &str) -> bool {
    matches!(k, "智能体" | "智能體" | "Agent")
}

fn format_rich_message_inner(
    message: &RichMessage,
    markdown_support: bool,
    omit_body: bool,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(title) = &message.title {
        if !title.is_empty() {
            if markdown_support {
                lines.push(format!("**{title}**"));
            } else {
                lines.push(format!("【{title}】"));
            }
        }
    }
    if !omit_body && !message.body.trim().is_empty() {
        lines.push(message.body.clone());
    }

    let mut idx = 0;
    while idx < message.fields.len() {
        let (k, v) = &message.fields[idx];
        if is_session_label(k) {
            if let Some((next_k, next_v)) = message.fields.get(idx + 1) {
                if is_agent_label(next_k) {
                    lines.push(format!("{k}: {v} · {next_v}"));
                    idx += 2;
                    continue;
                }
            }
        }
        if k.is_empty() {
            lines.push(v.clone());
        } else {
            lines.push(format!("{k}: {v}"));
        }
        idx += 1;
    }

    lines.join("\n")
}

/// Cap a QQ notification/alert to a single compact message within `max_bytes`
/// UTF-8 bytes so it never gets split into multiple QQ messages.
fn cap_qq_notification_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }

    let has_cjk = text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    let suffix = if has_cjk {
        "\n…（已精简，完整内容请在 Codeg 查看）"
    } else {
        "\n… (truncated, view full details in Codeg)"
    };

    let budget = max_bytes.saturating_sub(suffix.len());
    if budget == 0 {
        let mut end = max_bytes.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_string();
    }

    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(nl) = text[..end].rfind('\n') {
        if nl >= end * 3 / 5 {
            end = nl;
        }
    }

    let head = text[..end].trim_end();
    format!("{head}{suffix}")
}

/// Sanitize a QQ inline keyboard `group_id`.
///
/// QQ Bot OpenAPI rejects `rows.buttons.group_id` (code 40011021) when it
/// contains punctuation such as `:`/`-` or exceeds short identifier limits.
/// Keep only ASCII alphanumerics capped at 20 bytes; `group_id` only scopes
/// mutual-exclusion state among buttons within the same message.
fn sanitize_qq_group_id(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(20)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn build_qq_keyboard(message: &InteractiveMessage) -> Option<QqKeyboard> {
    const QQ_MAX_KEYBOARD_ROWS: usize = 5;
    const QQ_MAX_BUTTONS_PER_ROW: usize = 5;
    const QQ_MAX_BUTTONS: usize = QQ_MAX_KEYBOARD_ROWS * QQ_MAX_BUTTONS_PER_ROW;

    if message.buttons.is_empty() {
        return None;
    }

    let group_id = message
        .callback_context
        .get("group_id")
        .or_else(|| message.callback_context.get("kind"))
        .and_then(|v| v.as_str())
        .and_then(sanitize_qq_group_id);

    // QQ enforces at most 5 rows x 5 buttons per row (code 40034029).
    // Keep compact approval sets (<= 3 buttons) on a single row; larger pickers
    // use 2 per row up to 10 buttons and widen to 3..=5 per row so row count
    // never exceeds 5.
    let buttons_slice = &message.buttons[..message.buttons.len().min(QQ_MAX_BUTTONS)];
    let per_row = if buttons_slice.len() <= 3 {
        buttons_slice.len()
    } else {
        buttons_slice
            .len()
            .div_ceil(QQ_MAX_KEYBOARD_ROWS)
            .clamp(2, QQ_MAX_BUTTONS_PER_ROW)
    };

    let mut rows = Vec::new();
    for (row_idx, chunk) in buttons_slice.chunks(per_row).enumerate() {
        let mut buttons = Vec::with_capacity(chunk.len());
        for (col_idx, btn) in chunk.iter().enumerate() {
            let style = match btn.style {
                ButtonStyle::Primary => 1,
                ButtonStyle::Danger | ButtonStyle::Default => 0,
            };
            buttons.push(QqKeyboardButton {
                id: format!("b{row_idx}_{col_idx}"),
                render_data: QqButtonRenderData {
                    label: btn.label.clone(),
                    visited_label: format!("✓ {}", btn.label),
                    style,
                },
                action: QqButtonAction {
                    action_type: 1,
                    permission: QqButtonPermission { permission_type: 2 },
                    data: btn.id.clone(),
                    click_limit: 1,
                },
                group_id: group_id.clone(),
            });
        }
        rows.push(QqKeyboardRow { buttons });
    }

    Some(QqKeyboard {
        content: QqKeyboardContent { rows },
    })
}

fn build_outbound_body(
    content: &str,
    markdown_support: bool,
    msg_id: Option<&str>,
    event_id: Option<&str>,
    keyboard: Option<&QqKeyboard>,
) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    if markdown_support {
        obj.insert("msg_type".to_string(), serde_json::json!(2));
        obj.insert(
            "markdown".to_string(),
            serde_json::json!({ "content": content }),
        );
    } else {
        obj.insert("msg_type".to_string(), serde_json::json!(0));
        obj.insert("content".to_string(), serde_json::json!(content));
    }

    if let Some(mid) = msg_id.filter(|s| !s.is_empty()) {
        obj.insert("msg_id".to_string(), serde_json::json!(mid));
        obj.insert("msg_seq".to_string(), serde_json::json!(next_msg_seq()));
    } else if let Some(eid) = event_id.filter(|s| !s.is_empty()) {
        obj.insert("event_id".to_string(), serde_json::json!(eid));
        obj.insert("msg_seq".to_string(), serde_json::json!(next_msg_seq()));
    }

    if let Some(kb) = keyboard {
        if let Ok(kb_val) = serde_json::to_value(kb) {
            obj.insert("keyboard".to_string(), kb_val);
        }
    }

    serde_json::Value::Object(obj)
}

/// Split `text` into UTF-8 safe chunks each at most `max_bytes` bytes.
fn split_utf8_chunks(text: &str, max_bytes: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if text.len() <= max_bytes {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut start = 0;

    while start < text.len() {
        let remaining = &text[start..];
        if remaining.len() <= max_bytes {
            chunks.push(remaining.to_string());
            break;
        }

        let mut split_at = max_bytes;
        while split_at > 0 && !remaining.is_char_boundary(split_at) {
            split_at -= 1;
        }
        if split_at == 0 {
            split_at = remaining
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(remaining.len());
        } else if let Some(nl) = remaining[..split_at].rfind('\n') {
            if nl >= split_at / 2 {
                split_at = nl + 1;
            }
        }

        chunks.push(remaining[..split_at].to_string());
        start += split_at;
    }

    chunks
}

fn truncate_error(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_c2c_message_event() {
        let payload = serde_json::json!({
            "id": "ROBOT1.0_abc",
            "content": "  /task fix bug  ",
            "author": { "user_openid": "USER_OPENID_123" }
        });
        let parsed = parse_c2c_message(&payload).expect("should parse C2C event");
        assert_eq!(parsed.sender_id, "USER_OPENID_123");
        assert_eq!(parsed.msg_id, "ROBOT1.0_abc");
        assert_eq!(parsed.text, "/task fix bug");
    }

    #[test]
    fn parses_group_at_message_and_strips_mentions() {
        let payload = serde_json::json!({
            "id": "GRP_MSG_1",
            "group_openid": "GROUP_OPENID_9",
            "content": " <@!123456>  /folder  ",
            "author": { "member_openid": "MEMBER_OPENID_7" }
        });
        let parsed = parse_group_at_message(&payload).expect("should parse group @ event");
        assert_eq!(parsed.group_openid, "GROUP_OPENID_9");
        assert_eq!(parsed.sender_id, "MEMBER_OPENID_7");
        assert_eq!(parsed.msg_id, "GRP_MSG_1");
        assert_eq!(parsed.text, "/folder");
    }

    #[test]
    fn parses_c2c_and_group_interaction_events_and_rejects_guild() {
        let c2c_ev = serde_json::json!({
            "id": "INT_1",
            "chat_type": 2,
            "user_openid": "USER_A",
            "data": { "resolved": { "button_data": "p:1:req-1" } }
        });
        let parsed = parse_interaction_event(&c2c_ev).expect("should parse c2c interaction");
        assert_eq!(parsed.scope, QqScope::C2c);
        assert_eq!(parsed.target_openid, "USER_A");
        assert_eq!(parsed.sender_id, "USER_A");
        assert_eq!(parsed.button_data, "p:1:req-1");

        let grp_ev = serde_json::json!({
            "id": "INT_2",
            "chat_type": 1,
            "group_openid": "GRP_B",
            "group_member_openid": "MEM_C",
            "data": { "resolved": { "button_data": "cfg:folder:42" } }
        });
        let parsed = parse_interaction_event(&grp_ev).expect("should parse group interaction");
        assert_eq!(parsed.scope, QqScope::Group);
        assert_eq!(parsed.target_openid, "GRP_B");
        assert_eq!(parsed.sender_id, "MEM_C");
        assert_eq!(parsed.button_data, "cfg:folder:42");

        let guild_ev = serde_json::json!({
            "id": "INT_3",
            "chat_type": 0,
            "user_openid": "USER_A",
            "data": { "resolved": { "button_data": "cfg:folder:42" } }
        });
        assert!(parse_interaction_event(&guild_ev).is_none());
    }

    #[test]
    fn allowlist_empty_allows_everyone_and_non_empty_filters() {
        assert!(is_allowed_sender(&[], "ANY_USER", None));
        let allow = vec!["USER_1".to_string(), "GROUP_9".to_string()];
        assert!(is_allowed_sender(&allow, "user_1", None));
        assert!(!is_allowed_sender(&allow, "USER_2", None));
        assert!(is_allowed_sender(&allow, "USER_2", Some("group_9")));
    }

    #[test]
    fn passive_anchor_respects_cap_and_preserves_msg_id_over_event_id() {
        let mut store = PassiveAnchorStore::default();
        let target = QqTarget {
            scope: QqScope::C2c,
            openid: "U1".to_string(),
        };
        store.record_msg_id(target.clone(), "M1".to_string());
        // Interaction event_id must not clobber a still-usable msg_id.
        store.record_event_id(target.clone(), "E1".to_string());

        for _ in 0..PASSIVE_MSG_MAX_REPLIES {
            let (mid, eid) = store.take_reply_anchor(&target);
            assert_eq!(mid.as_deref(), Some("M1"));
            assert!(eid.is_none());
        }
        // 5th reply falls back to proactive (no msg_id/event_id).
        let (mid, eid) = store.take_reply_anchor(&target);
        assert!(mid.is_none());
        assert!(eid.is_none());

        // Now that msg_id is exhausted, event_id can be recorded.
        store.record_event_id(target.clone(), "E2".to_string());
        let (mid, eid) = store.take_reply_anchor(&target);
        assert!(mid.is_none());
        assert_eq!(eid.as_deref(), Some("E2"));
    }

    #[test]
    fn permission_callback_tag_distinguishes_short_and_long_shared_prefix_ids() {
        assert_ne!(permission_callback_tag("1"), permission_callback_tag("10"));
        assert_ne!(
            permission_callback_tag("perm_1"),
            permission_callback_tag("perm_10")
        );
        let long_a = format!("{}_a", "x".repeat(60));
        let long_b = format!("{}_b", "x".repeat(60));
        let tag_a = permission_callback_tag(&long_a);
        let tag_b = permission_callback_tag(&long_b);
        assert!(tag_a.len() <= 48);
        assert!(tag_b.len() <= 48);
        assert_ne!(tag_a, tag_b);
    }

    #[test]
    fn splits_multibyte_utf8_safely() {
        let text = "中文测试内容\n".repeat(120);
        let chunks = split_utf8_chunks(&text, 200);
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(chunk.len() <= 200);
        }
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn builds_inline_keyboard_and_outbound_body() {
        let msg = InteractiveMessage {
            base: RichMessage::info("Allow Bash?").with_title("Permission Request"),
            buttons: vec![
                MessageButton {
                    id: "p:1:req-1".to_string(),
                    label: "Allow once".to_string(),
                    style: ButtonStyle::Primary,
                },
                MessageButton {
                    id: "p:a:req-1".to_string(),
                    label: "Always".to_string(),
                    style: ButtonStyle::Default,
                },
                MessageButton {
                    id: "p:0:req-1".to_string(),
                    label: "Deny".to_string(),
                    style: ButtonStyle::Danger,
                },
            ],
            callback_context: serde_json::json!({ "kind": "permission", "group_id": "perm:req-1" }),
        };

        let kb = build_qq_keyboard(&msg).expect("keyboard should exist");
        assert_eq!(kb.content.rows.len(), 1);
        assert_eq!(kb.content.rows[0].buttons.len(), 3);
        assert_eq!(kb.content.rows[0].buttons[0].render_data.style, 1);
        assert_eq!(kb.content.rows[0].buttons[0].action.action_type, 1);
        assert_eq!(kb.content.rows[0].buttons[0].action.data, "p:1:req-1");
        assert_eq!(
            kb.content.rows[0].buttons[0].group_id.as_deref(),
            Some("permreq1")
        );

        let plain_body = build_outbound_body("hello", false, Some("M1"), None, Some(&kb));
        assert_eq!(plain_body["msg_type"], 0);
        assert_eq!(plain_body["content"], "hello");
        assert_eq!(plain_body["msg_id"], "M1");
        assert!(plain_body["msg_seq"].as_u64().unwrap_or(0) > 0);
        assert!(plain_body.get("keyboard").is_some());

        let md_body = build_outbound_body("**hello**", true, None, None, None);
        assert_eq!(md_body["msg_type"], 2);
        assert_eq!(md_body["markdown"]["content"], "**hello**");
        assert!(md_body.get("msg_id").is_none());
    }

    #[test]
    fn inline_keyboard_respects_qq_row_and_group_id_limits() {
        let buttons: Vec<MessageButton> = (1..=14)
            .map(|i| MessageButton {
                id: format!("cfg:agent:a{i}"),
                label: format!("{i}. Agent {i}"),
                style: ButtonStyle::Default,
            })
            .collect();
        let msg = InteractiveMessage {
            base: RichMessage::info("Pick agent"),
            buttons,
            callback_context: serde_json::json!({
                "kind": "permission",
                "group_id": "perm:019d6f4a-1234-5678-9abc-def012345678"
            }),
        };

        let kb = build_qq_keyboard(&msg).expect("keyboard");
        assert!(kb.content.rows.len() <= 5, "got {} rows", kb.content.rows.len());
        assert!(kb.content.rows.iter().all(|r| r.buttons.len() <= 5));
        assert_eq!(
            kb.content
                .rows
                .iter()
                .map(|r| r.buttons.len())
                .sum::<usize>(),
            14
        );
        let gid = kb.content.rows[0].buttons[0]
            .group_id
            .as_deref()
            .expect("group_id");
        assert!(gid.len() <= 20);
        assert!(gid.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn deserializes_expires_in_string_or_integer() {
        let s: AccessTokenResponse =
            serde_json::from_str(r#"{"access_token":"tok","expires_in":"7200"}"#).unwrap();
        assert_eq!(s.expires_in, 7200);
        let n: AccessTokenResponse =
            serde_json::from_str(r#"{"access_token":"tok","expires_in":3600}"#).unwrap();
        assert_eq!(n.expires_in, 3600);
    }

    #[test]
    fn interactive_permission_card_renders_compactly_for_qq() {
        let msg = InteractiveMessage {
            base: RichMessage {
                title: Some("权限请求".to_string()),
                body: "/approve 批准 | /deny 拒绝".to_string(),
                fields: vec![
                    ("会话".to_string(), "XXL-Job 网页体验升级".to_string()),
                    ("智能体".to_string(), "Google Antigravity".to_string()),
                    ("请求操作".to_string(), "Bash: python3 - <<'PY' (42 lines)".to_string()),
                ],
                level: MessageLevel::Warning,
            },
            buttons: vec![
                MessageButton {
                    id: "p:1:req-1".to_string(),
                    label: "允许一次".to_string(),
                    style: ButtonStyle::Primary,
                },
                MessageButton {
                    id: "p:0:req-1".to_string(),
                    label: "拒绝".to_string(),
                    style: ButtonStyle::Danger,
                },
            ],
            callback_context: serde_json::json!({ "kind": "permission" }),
        };

        let rendered = format_interactive_qq_message(&msg, true);
        assert!(rendered.starts_with("**权限请求**\n"), "got:\n{rendered}");
        assert!(
            !rendered.contains("/approve"),
            "redundant command hint should be omitted when inline keyboard is present:\n{rendered}"
        );
        assert!(
            rendered.contains("会话: XXL-Job 网页体验升级 · Google Antigravity"),
            "session and agent should merge onto one line:\n{rendered}"
        );
        assert!(rendered.contains("请求操作: Bash: python3 - <<'PY' (42 lines)"));

        // Plain-text fallback still preserves the `/approve` hint.
        let fallback = format_rich_message_for_qq(&msg.to_rich_fallback(), true);
        assert!(fallback.contains("/approve 批准 | /deny 拒绝"));
    }

    #[test]
    fn notification_messages_are_capped_to_single_qq_chunk() {
        let long_body = "很长的问题说明与选项内容，包含详细上下文。\n".repeat(40);
        let warning = RichMessage {
            title: Some("智能体提问".to_string()),
            body: long_body.clone(),
            fields: Vec::new(),
            level: MessageLevel::Warning,
        };
        let rendered_warn = format_rich_message_for_qq(&warning, true);
        assert!(
            rendered_warn.len() <= QQ_MAX_NOTIFICATION_BYTES,
            "warning push should stay within single-message cap, got {} bytes",
            rendered_warn.len()
        );
        assert!(rendered_warn.contains("完整内容请在 Codeg 查看"));
        assert_eq!(split_utf8_chunks(&rendered_warn, QQ_MAX_MSG_BYTES).len(), 1);

        // Info replies (e.g. /task output) remain uncapped so multi-chunk replies still work.
        let info = RichMessage::info(long_body);
        let rendered_info = format_rich_message_for_qq(&info, true);
        assert!(rendered_info.len() > QQ_MAX_NOTIFICATION_BYTES);
    }
}
