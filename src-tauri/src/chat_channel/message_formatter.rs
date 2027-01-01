use super::i18n::{self, Lang};
use super::tool_detail;
use super::types::{MessageLevel, RichMessage};
use crate::acp::question::QuestionSpec;

pub fn format_turn_complete(agent_type: &str, stop_reason: &str, lang: Lang) -> RichMessage {
    let reason = match stop_reason {
        "end_turn" => i18n::stop_reason_end_turn(lang),
        "cancelled" => i18n::stop_reason_cancelled(lang),
        _ => stop_reason,
    };
    RichMessage::info(i18n::turn_complete_body(lang, agent_type))
        .with_title(i18n::turn_complete_title(lang))
        .with_field(i18n::stop_reason_label(lang), reason)
}

/// Maximum lines / characters shown for an agent error message in IM pushes.
const MAX_ERROR_LINES: usize = 6;
const MAX_ERROR_CHARS: usize = 300;
/// Bounds for `question_request` pushes so multi-question / long-option prompts
/// stay readable on mobile chat clients.
const MAX_QUESTIONS_SHOWN: usize = 3;
const MAX_QUESTION_CHARS: usize = 160;
const MAX_OPTIONS_SHOWN: usize = 4;
const MAX_OPTION_CHARS: usize = 60;

/// `code` is the error's stable one, `message` what the agent or Codeg said.
pub fn format_agent_error(
    agent_type: &str,
    code: Option<&str>,
    message: &str,
    lang: Lang,
) -> RichMessage {
    RichMessage {
        title: Some(i18n::agent_error_title(lang).to_string()),
        body: i18n::agent_error_body(lang, agent_type, code),
        fields: vec![(
            i18n::error_message_label(lang).to_string(),
            truncate_multiline(message, MAX_ERROR_LINES, MAX_ERROR_CHARS),
        )],
        level: MessageLevel::Error,
    }
}

/// Build the global-event-push notification for an agent permission request.
///
/// This is the passive, notification-only surface for sessions NOT initiated
/// from a chat channel (desktop / web): it tells the user an agent is blocked
/// waiting for approval and to act in Codeg. Chat-channel-initiated sessions
/// keep their interactive `/approve`,`/deny` flow in `session_event_subscriber`
/// and are suppressed here by the event subscriber (see `process_envelope`).
///
/// `tool_call` is the raw ACP tool-call object; the requested operation is
/// rendered with the same shared detail formatter the session relay uses, so a
/// `Bash` / `Write` / `Read` reads identically across both surfaces.
pub fn format_permission_request(tool_call: &serde_json::Value, lang: Lang) -> RichMessage {
    let tool_title = tool_call
        .get("title")
        .and_then(|v| v.as_str())
        .or_else(|| tool_call.get("tool_name").and_then(|v| v.as_str()))
        .unwrap_or("Unknown tool");

    let raw_input = tool_call
        .get("rawInput")
        .or_else(|| tool_call.get("raw_input"))
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Null => None,
            other => Some(other.to_string()),
        });

    let tool_desc = tool_detail::format_tool_call_detail(tool_title, raw_input.as_deref());

    RichMessage {
        title: Some(i18n::permission_request_title(lang).to_string()),
        body: i18n::permission_request_body(lang).to_string(),
        fields: vec![(
            i18n::permission_operation_label(lang).to_string(),
            tool_desc,
        )],
        level: MessageLevel::Warning,
    }
}

/// Build the "user message" notification for a prompt the user submitted from
/// the Codeg conversation UI. `text_preview` is the already-bounded message
/// text (see `ConnectionManager::send_prompt_linked`); it becomes the body so a
/// channel / webhook consumer sees what was sent.
pub fn format_user_prompt_sent(text_preview: &str, lang: Lang) -> RichMessage {
    RichMessage::info(text_preview.to_string()).with_title(i18n::user_message_title(lang))
}

/// Build the global-event-push notification for an agent's `ask_user_question`
/// call. Like a permission request it is a blocking interactive gate — the
/// agent is parked until the user answers — so it carries `Warning` level and,
/// in the subscriber, bypasses the debounce (a blocked agent emits no further
/// event to re-trigger a lost nudge).
///
/// Each question becomes one field: the label is its `header` chip (falling
/// back to the localized "Question" when empty), and the value is the question
/// text with its option labels appended on their own lines, so an IM / webhook
/// consumer sees what is being asked and the available choices.
pub fn format_question_request(questions: &[QuestionSpec], lang: Lang) -> RichMessage {
    let mut fields: Vec<(String, String)> = questions
        .iter()
        .take(MAX_QUESTIONS_SHOWN)
        .map(|q| {
            let trimmed_header = q.header.trim();
            let label = if trimmed_header.is_empty()
                || is_redundant_question_header(trimmed_header, &q.question)
            {
                i18n::question_label(lang).to_string()
            } else {
                tool_detail::truncate_str(trimmed_header, 32)
            };
            let mut value = tool_detail::truncate_str(q.question.trim(), MAX_QUESTION_CHARS);
            for opt in q.options.iter().take(MAX_OPTIONS_SHOWN) {
                value.push_str("\n• ");
                value.push_str(&tool_detail::truncate_str(
                    opt.label.trim(),
                    MAX_OPTION_CHARS,
                ));
            }
            if q.options.len() > MAX_OPTIONS_SHOWN {
                let extra = q.options.len() - MAX_OPTIONS_SHOWN;
                match lang {
                    Lang::ZhCn | Lang::ZhTw => {
                        value.push_str(&format!("\n• … 等共 {} 项", q.options.len()));
                    }
                    _ => {
                        value.push_str(&format!("\n• … (+{extra} more)"));
                    }
                }
            }
            (label, value)
        })
        .collect();

    if questions.len() > MAX_QUESTIONS_SHOWN {
        let remaining = questions.len() - MAX_QUESTIONS_SHOWN;
        let note = match lang {
            Lang::ZhCn => format!("… 另有 {remaining} 个问题，请在 Codeg 中查看"),
            Lang::ZhTw => format!("… 另有 {remaining} 個問題，請在 Codeg 中查看"),
            _ => format!("… +{remaining} more question(s), view in Codeg"),
        };
        fields.push((String::new(), note));
    }

    RichMessage {
        title: Some(i18n::question_request_title(lang).to_string()),
        body: i18n::question_request_body(lang).to_string(),
        fields,
        level: MessageLevel::Warning,
    }
}

/// Detect auto-derived headers that merely repeat the opening prefix of the
/// question text (e.g. `header: "交付形态希望采用哪种方式"`,
/// `question: "交付形态希望采用哪种方式？"`), so we don't print the same
/// phrase twice as `header: question`.
fn is_redundant_question_header(header: &str, question: &str) -> bool {
    let clean_header = header.trim().trim_end_matches(|c: char| {
        matches!(c, ':' | '：' | '?' | '？' | ',' | '，' | '.' | '。' | '…' | ' ')
    });
    if clean_header.chars().count() < 6 {
        return false;
    }
    question.trim().starts_with(clean_header)
}

fn truncate_multiline(s: &str, max_lines: usize, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.lines().count() <= max_lines && trimmed.chars().count() <= max_chars {
        return s.to_string();
    }
    let collected: String = trimmed
        .lines()
        .take(max_lines)
        .collect::<Vec<_>>()
        .join("\n");
    if collected.chars().count() > max_chars {
        tool_detail::truncate_str(&collected, max_chars)
    } else if trimmed.lines().count() > max_lines {
        format!("{collected}\n...")
    } else {
        collected
    }
}

pub struct DailyReportData {
    pub date: String,
    pub conversations_by_agent: Vec<(String, u32)>,
    pub total_conversations: u32,
    pub projects_involved: Vec<String>,
    pub key_activities: Vec<String>,
}

pub fn format_daily_report(report: &DailyReportData, lang: Lang) -> RichMessage {
    let mut body = i18n::daily_report_summary(lang, &report.date);

    body.push_str(&format!(
        "\n\n{}",
        i18n::total_sessions(lang, report.total_conversations)
    ));

    if !report.conversations_by_agent.is_empty() {
        body.push_str(&format!("\n\n{}", i18n::by_agent_label(lang)));
        for (agent, count) in &report.conversations_by_agent {
            body.push_str(&format!(
                "\n  {}",
                i18n::agent_session_count(lang, agent, *count)
            ));
        }
    }

    if !report.projects_involved.is_empty() {
        body.push_str(&format!(
            "\n\n{}",
            i18n::projects_label(lang, &report.projects_involved.join(", "))
        ));
    }

    if !report.key_activities.is_empty() {
        body.push_str(&format!("\n\n{}", i18n::key_activities_label(lang)));
        for activity in &report.key_activities {
            body.push_str(&format!("\n  • {}", activity));
        }
    }

    RichMessage::info(body).with_title(i18n::daily_report_title(lang))
}

#[cfg(test)]
mod agent_error_tests {
    use super::*;

    const LANGS: [Lang; 10] = [
        Lang::En,
        Lang::ZhCn,
        Lang::ZhTw,
        Lang::Ja,
        Lang::Ko,
        Lang::Es,
        Lang::De,
        Lang::Fr,
        Lang::Pt,
        Lang::Ar,
    ];

    fn body(code: Option<&str>, lang: Lang) -> String {
        let message = format_agent_error("Codex CLI", code, "exit status 1", lang);
        assert_eq!(message.fields[0].1, "exit status 1");
        message.body
    }

    #[test]
    fn an_error_with_a_code_says_what_to_do() {
        for (code, says) in [
            ("process_exited", "Send a message in its conversation"),
            ("agent_auth_required", "Settings → Agents → Codex"),
            ("agent_runtime_outdated", "too old for this version"),
            ("source_not_in_effect", "choose another connection"),
            ("workspace_trust_declined", "trust the folder when"),
        ] {
            let told = body(Some(code), Lang::En);
            assert!(told.starts_with("Codex ") && told.contains(says), "{told}");
            for lang in LANGS {
                let told = body(Some(code), lang);
                assert!(told.contains("Codex"), "{lang:?}: {told}");
                assert_ne!(told, body(None, lang), "{lang:?} has its own words");
            }
        }
    }

    #[test]
    fn an_error_without_words_of_its_own_is_told_in_general() {
        for code in [None, Some("spawn_failed")] {
            assert_eq!(body(code, Lang::En), "Codex CLI encountered an error");
        }
    }

    /// The settings have no sign-in of a custom agent (#1610).
    #[test]
    fn a_custom_agent_is_signed_in_to_outside_codeg() {
        for lang in LANGS {
            let code = Some("agent_auth_required");
            let told = format_agent_error("Factory Droid", code, "", lang).body;
            assert!(told.contains("Factory Droid"), "{lang:?}: {told}");
            assert!(!told.contains('→') && !told.contains('←'), "{lang:?}: {told}");
            assert_ne!(told, body(code, lang).replace("Codex CLI", "Factory Droid"));
        }
    }
}

#[cfg(test)]
mod permission_request_tests {
    use super::*;

    #[test]
    fn renders_title_warning_and_operation_from_object_input() {
        let tool_call = serde_json::json!({
            "title": "Bash",
            "rawInput": { "command": "rm -rf build" }
        });
        let msg = format_permission_request(&tool_call, Lang::En);
        assert_eq!(msg.level, MessageLevel::Warning);
        assert_eq!(msg.title.as_deref(), Some("Permission Request"));
        let text = msg.to_plain_text();
        assert!(text.contains("Bash: rm -rf build"), "got {text}");
    }

    #[test]
    fn handles_bare_string_raw_input_and_localizes_title() {
        let tool_call = serde_json::json!({
            "title": "Bash",
            "rawInput": "ls -la"
        });
        let msg = format_permission_request(&tool_call, Lang::ZhCn);
        assert_eq!(msg.title.as_deref(), Some("权限请求"));
        assert!(msg.to_plain_text().contains("Bash: ls -la"));
    }

    #[test]
    fn falls_back_to_unknown_tool_when_empty() {
        let msg = format_permission_request(&serde_json::json!({}), Lang::En);
        assert!(msg.to_plain_text().contains("Unknown tool"));
    }
}

#[cfg(test)]
mod user_prompt_sent_tests {
    use super::*;

    #[test]
    fn renders_localized_title_and_message_as_body() {
        let msg = format_user_prompt_sent("refactor the auth module", Lang::En);
        assert_eq!(msg.level, MessageLevel::Info);
        assert_eq!(msg.title.as_deref(), Some("User Message"));
        assert_eq!(msg.body, "refactor the auth module");
    }

    #[test]
    fn localizes_title_per_language() {
        let msg = format_user_prompt_sent("你好", Lang::ZhCn);
        assert_eq!(msg.title.as_deref(), Some("用户消息"));
        assert!(msg.to_plain_text().contains("你好"));
    }
}

#[cfg(test)]
mod question_request_tests {
    use super::*;
    use crate::acp::question::QuestionOption;

    fn spec(header: &str, question: &str, options: &[&str]) -> QuestionSpec {
        QuestionSpec {
            id: "q1".into(),
            question: question.into(),
            header: header.into(),
            multi_select: false,
            options: options
                .iter()
                .map(|l| QuestionOption {
                    label: (*l).into(),
                    description: String::new(),
                })
                .collect(),
            is_secret: false,
            allow_other: true,
        }
    }

    #[test]
    fn renders_title_warning_header_and_option_labels() {
        let q = spec(
            "Approach",
            "Which approach should we take?",
            &["MVP first", "Risk first"],
        );
        let msg = format_question_request(&[q], Lang::En);
        assert_eq!(msg.level, MessageLevel::Warning);
        assert_eq!(msg.title.as_deref(), Some("Agent Question"));
        let text = msg.to_plain_text();
        assert!(text.contains("Approach"), "got {text}");
        assert!(text.contains("Which approach should we take?"), "got {text}");
        assert!(text.contains("MVP first"), "got {text}");
        assert!(text.contains("Risk first"), "got {text}");
    }

    #[test]
    fn empty_header_falls_back_to_localized_question_label() {
        let msg = format_question_request(&[spec("", "Proceed?", &[])], Lang::En);
        assert_eq!(msg.fields[0].0, "Question");
        assert_eq!(msg.fields[0].1, "Proceed?");
    }

    #[test]
    fn one_field_per_question() {
        let msg = format_question_request(
            &[spec("A", "first?", &[]), spec("B", "second?", &[])],
            Lang::En,
        );
        assert_eq!(msg.fields.len(), 2);
    }

    #[test]
    fn localizes_title_per_language() {
        let msg = format_question_request(&[spec("方式", "选哪个？", &[])], Lang::ZhCn);
        assert_eq!(msg.title.as_deref(), Some("智能体提问"));
    }

    #[test]
    fn deduplicates_header_when_it_repeats_question_prefix() {
        let q = spec(
            "交付形态希望采用哪种方式",
            "交付形态希望采用哪种方式？",
            &["方案 A", "方案 B"],
        );
        let msg = format_question_request(&[q], Lang::ZhCn);
        assert_eq!(msg.fields[0].0, "问题");
        assert!(msg.fields[0].1.starts_with("交付形态希望采用哪种方式？"));
    }

    #[test]
    fn bounds_long_questions_options_and_question_count() {
        let long_opt = "选项说明".repeat(30);
        let qs: Vec<QuestionSpec> = (1..=5)
            .map(|i| {
                spec(
                    &format!("Q{i}"),
                    &format!("Question {i} {}", "detail ".repeat(40)),
                    &[&long_opt, "B", "C", "D", "E", "F"],
                )
            })
            .collect();
        let msg = format_question_request(&qs, Lang::ZhCn);
        // 3 shown questions + 1 overflow summary line
        assert_eq!(msg.fields.len(), 4);
        assert!(msg.fields[0].1.contains("等共 6 项"));
        assert!(msg.fields[3].1.contains("另有 2 个问题"));
    }

    #[test]
    fn truncates_overlong_agent_error_messages() {
        let huge = (0..20)
            .map(|i| format!("stack frame line {i}: {}", "x".repeat(40)))
            .collect::<Vec<_>>()
            .join("\n");
        let msg = format_agent_error("Codex CLI", None, &huge, Lang::ZhCn);
        assert!(msg.fields[0].1.chars().count() <= MAX_ERROR_CHARS + 4);
        assert!(msg.fields[0].1.ends_with("..."));
    }
}
