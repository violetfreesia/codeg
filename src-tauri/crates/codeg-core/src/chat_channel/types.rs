use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    Lark,
    Qq,
    Telegram,
    Weixin,
}

// ── Per-channel strong typed configs ──

#[derive(Debug, Clone, Deserialize)]
pub struct TelegramConfig {
    pub chat_id: String,
    #[serde(default)]
    pub topic_mode: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LarkConfig {
    pub app_id: String,
    pub chat_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WeixinConfig {
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QqConfig {
    pub app_id: String,
    /// Default proactive target type: "c2c" or "group" (learned automatically if omitted).
    #[serde(default)]
    pub target_type: Option<String>,
    /// Default proactive target OpenID (user_openid or group_openid).
    #[serde(default)]
    pub target_openid: Option<String>,
    /// Optional allowlist of sender OpenIDs allowed to trigger commands (empty = allow all).
    #[serde(default)]
    pub allowed_openids: Vec<String>,
    /// Whether to send messages with `msg_type: 2` (Markdown) instead of `msg_type: 0` (plain text).
    #[serde(default)]
    pub markdown_support: bool,
}

impl std::fmt::Display for ChannelType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelType::Lark => write!(f, "lark"),
            ChannelType::Qq => write!(f, "qq"),
            ChannelType::Telegram => write!(f, "telegram"),
            ChannelType::Weixin => write!(f, "weixin"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelConnectionStatus {
    Connected,
    Connecting,
    Disconnected,
    Error,
}

#[derive(Debug, Clone)]
pub struct SentMessageId(pub String);

pub struct IncomingCommand {
    pub channel_id: i32,
    pub sender_id: String,
    pub command_text: String,
    pub callback_data: Option<String>,
    pub target: ChannelMessageTarget,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelMessageTarget {
    pub channel_id: i32,
    pub chat_id: Option<String>,
    pub thread_key: Option<String>,
    pub thread_kind: Option<String>,
    pub provider_payload: Option<serde_json::Value>,
}

impl ChannelMessageTarget {
    pub fn channel(channel_id: i32) -> Self {
        Self {
            channel_id,
            chat_id: None,
            thread_key: None,
            thread_kind: None,
            provider_payload: None,
        }
    }

    pub fn telegram_general(channel_id: i32, chat_id: impl Into<String>) -> Self {
        Self {
            channel_id,
            chat_id: Some(chat_id.into()),
            thread_key: None,
            thread_kind: Some(TELEGRAM_GENERAL_THREAD_KIND.to_string()),
            provider_payload: None,
        }
    }

    pub fn telegram_forum_topic(
        channel_id: i32,
        chat_id: impl Into<String>,
        thread_key: impl Into<String>,
    ) -> Self {
        Self {
            channel_id,
            chat_id: Some(chat_id.into()),
            thread_key: Some(thread_key.into()),
            thread_kind: Some(TELEGRAM_FORUM_THREAD_KIND.to_string()),
            provider_payload: None,
        }
    }

    pub fn qq_c2c(
        channel_id: i32,
        user_openid: impl Into<String>,
        provider_payload: Option<serde_json::Value>,
    ) -> Self {
        Self {
            channel_id,
            chat_id: Some(user_openid.into()),
            thread_key: None,
            thread_kind: Some(QQ_C2C_THREAD_KIND.to_string()),
            provider_payload,
        }
    }

    pub fn qq_group(
        channel_id: i32,
        group_openid: impl Into<String>,
        provider_payload: Option<serde_json::Value>,
    ) -> Self {
        Self {
            channel_id,
            chat_id: Some(group_openid.into()),
            thread_key: None,
            thread_kind: Some(QQ_GROUP_THREAD_KIND.to_string()),
            provider_payload,
        }
    }

    pub fn is_telegram_forum_topic(&self) -> bool {
        self.thread_kind.as_deref() == Some(TELEGRAM_FORUM_THREAD_KIND)
            && self.thread_key.is_some()
    }

    pub fn is_telegram_general_topic(&self) -> bool {
        self.thread_kind.as_deref() == Some(TELEGRAM_GENERAL_THREAD_KIND)
    }

    pub fn matches_thread(&self, other: &Self) -> bool {
        self.channel_id == other.channel_id
            && self.chat_id == other.chat_id
            && self.thread_kind == other.thread_kind
            && self.thread_key == other.thread_key
    }
}

pub const TELEGRAM_FORUM_THREAD_KIND: &str = "telegram_forum_topic";
pub const TELEGRAM_GENERAL_THREAD_KIND: &str = "telegram_general_topic";
pub const QQ_C2C_THREAD_KIND: &str = "qq_c2c";
pub const QQ_GROUP_THREAD_KIND: &str = "qq_group";

/// Produce a deterministic, collision-resistant tag (<= 48 bytes) for a
/// permission `request_id` so `"p:a:<tag>"` stays within Telegram's 64-byte
/// `callback_data` limit and QQ's button data limit while distinguishing
/// short/numeric IDs (e.g. `"1"` vs `"10"`) and long shared-prefix IDs.
pub fn permission_callback_tag(request_id: &str) -> String {
    const MAX_BYTES: usize = 48;
    if request_id.len() <= MAX_BYTES {
        return request_id.to_string();
    }
    // FNV-1a 64-bit hash of the full request_id (16 hex chars)
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in request_id.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut prefix_end = 31;
    while prefix_end > 0 && !request_id.is_char_boundary(prefix_end) {
        prefix_end -= 1;
    }
    format!("{}_{:016x}", &request_id[..prefix_end], hash)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct RichMessage {
    pub title: Option<String>,
    pub body: String,
    pub fields: Vec<(String, String)>,
    pub level: MessageLevel,
}

impl RichMessage {
    pub fn info(body: impl Into<String>) -> Self {
        Self {
            title: None,
            body: body.into(),
            fields: Vec::new(),
            level: MessageLevel::Info,
        }
    }

    pub fn error(body: impl Into<String>) -> Self {
        Self {
            title: None,
            body: body.into(),
            fields: Vec::new(),
            level: MessageLevel::Error,
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.push((key.into(), value.into()));
        self
    }

    pub fn to_plain_text(&self) -> String {
        let mut text = String::new();
        if let Some(title) = &self.title {
            text.push_str(title);
            text.push('\n');
        }
        text.push_str(&self.body);
        for (key, value) in &self.fields {
            text.push_str(&format!("\n{}: {}", key, value));
        }
        text
    }
}

// ── Phase 2 forward-compatible types ──

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    Primary,
    Danger,
    Default,
}

#[derive(Debug, Clone)]
pub struct MessageButton {
    pub id: String,
    pub label: String,
    pub style: ButtonStyle,
}

#[derive(Debug, Clone)]
pub struct InteractiveMessage {
    pub base: RichMessage,
    pub buttons: Vec<MessageButton>,
    pub callback_context: serde_json::Value,
}

impl InteractiveMessage {
    pub fn to_rich_fallback(&self) -> RichMessage {
        let mut msg = self.base.clone();
        if !self.buttons.is_empty() {
            let button_text: Vec<String> = self
                .buttons
                .iter()
                .map(|b| format!("[{}]", b.label))
                .collect();
            msg.body
                .push_str(&format!("\n\n{}", button_text.join("  ")));
        }
        msg
    }
}
