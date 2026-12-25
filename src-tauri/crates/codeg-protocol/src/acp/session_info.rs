//! What the `get_session_info` tool's companion side needs of the session
//! lookup; the lookup itself is the app's `acp::session_info`.

/// Hard cap on how many recent turns a single `get_session_info` call may
/// request. The companion clamps the agent-supplied `max_messages` to this, and
/// the resolver treats it as the authoritative ceiling so a pathological value
/// can't blow up the UDS frame or the LLM context.
pub const MAX_SESSION_MESSAGES: u32 = 200;

/// Maximum length (in Unicode scalar values) accepted by `set_session_title`.
/// Keeps sidebar rows, header bars, and synced IM forum topics readable and
/// bounded.
pub const MAX_SESSION_TITLE_CHARS: usize = 200;

/// Normalize and validate a title passed to `set_session_title`: collapse any
/// line breaks/whitespace runs into single spaces, trim outer whitespace, and
/// reject empty or oversized values.
pub fn normalize_session_title(raw: &str) -> Result<String, String> {
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return Err("`title` must be a non-empty string.".to_string());
    }
    let len = cleaned.chars().count();
    if len > MAX_SESSION_TITLE_CHARS {
        return Err(format!(
            "`title` is too long ({len} characters; maximum is {MAX_SESSION_TITLE_CHARS})."
        ));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_session_title_collapses_whitespace_and_newlines() {
        assert_eq!(
            normalize_session_title("  Fix\n  login\tbug  ").unwrap(),
            "Fix login bug"
        );
    }

    #[test]
    fn normalize_session_title_rejects_empty_and_oversized() {
        assert!(normalize_session_title("   \n\t ").is_err());
        let ok = "a".repeat(MAX_SESSION_TITLE_CHARS);
        assert_eq!(normalize_session_title(&ok).unwrap(), ok);
        let too_long = "a".repeat(MAX_SESSION_TITLE_CHARS + 1);
        assert!(normalize_session_title(&too_long).is_err());
    }
}
