//! What a delegation target offers, and how an explicit `model` / `thinking`
//! selection becomes the option ids that agent actually exposes.
//!
//! Two directions, both built on the same snapshot the option probe already
//! returns ([`AgentOptionsSnapshot`]):
//!
//! * **discovery** — [`build_report`] turns a snapshot into the
//!   `get_agent_options` answer: the models, the thinking levels of one model,
//!   and what a delegation that names neither would run with;
//! * **selection** — [`resolve`] turns a call's [`DelegationOverrides`] into
//!   the `(config id, value)` pairs the child MUST end up holding, and
//!   [`confirm_against`] checks a live session against them.
//!
//! Nothing here guesses: an agent whose options cannot be identified offers
//! no model / thinking selection at all, and a selection that was not applied
//! is a failure, never a silent fallback to something else.

use std::collections::BTreeMap;

use crate::acp::delegation::types::{
    option_error_codes, AgentDelegationDefaults, AgentModelInfo, AgentOptionCapabilities,
    AgentOptionDefaults, AgentOptionsReport, DelegationOptionError, DelegationOverrides,
    ThinkingLevels,
};
use crate::acp::types::{AgentOptionsSnapshot, SessionConfigKindInfo, SessionConfigOptionInfo};
use crate::models::AgentType;

/// The conventional id of a model selector — the pair
/// `acp::connection::is_model_config_option` matches on, restated here because
/// this module reads the probe's already-mapped `SessionConfigOptionInfo`.
pub const MODEL_CONFIG_ID: &str = "model";

/// The id pi-acp gives its thinking-level selector (`category:
/// "thought_level"`, which is the ACP-level signal every agent that has one
/// publishes it under). Verified against `pi-acp/src/acp/agent.ts`.
pub const THOUGHT_LEVEL_CONFIG_ID: &str = "thought_level";

/// Which option ids of an agent carry the two selections the delegating agent
/// can name. `None` on either side means the agent exposes no such selector —
/// a request for it is refused rather than sent to a guessed id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DelegationOptionMapping {
    pub model_config_id: Option<String>,
    pub thinking_config_id: Option<String>,
}

impl DelegationOptionMapping {
    pub fn model_supported(&self) -> bool {
        self.model_config_id.is_some()
    }

    pub fn thinking_supported(&self) -> bool {
        self.thinking_config_id.is_some()
    }
}

/// The mapping for an agent whose option ids are known WITHOUT asking it.
///
/// Only pi is listed: its two ids are fixed in `pi-acp` (`model`,
/// `thought_level`), so a delegation that names a model for a pi child needs
/// no probe at all. Every other agent is asked — [`mapping_from_options`] on
/// a probe snapshot — because an id that merely looks right can switch the
/// wrong thing.
pub fn static_mapping(agent_type: AgentType) -> Option<DelegationOptionMapping> {
    match agent_type {
        AgentType::Pi => Some(DelegationOptionMapping {
            model_config_id: Some(MODEL_CONFIG_ID.to_string()),
            thinking_config_id: Some(THOUGHT_LEVEL_CONFIG_ID.to_string()),
        }),
        _ => None,
    }
}

/// Whether an advertised option is the agent's model selector: a `select`
/// (only a select carries a model id) under the `model` category or the
/// conventional `model` id.
fn is_model_option(option: &SessionConfigOptionInfo) -> bool {
    matches!(option.kind, SessionConfigKindInfo::Select(_))
        && (option.category.as_deref() == Some("model") || option.id == MODEL_CONFIG_ID)
}

/// Whether an advertised option is the agent's thinking-level selector. Only
/// the ACP `thought_level` category and pi's `thought_level` id are
/// recognized: an agent that spells reasoning effort some other way is
/// reported as not supporting it, never guessed at.
fn is_thinking_option(option: &SessionConfigOptionInfo) -> bool {
    matches!(option.kind, SessionConfigKindInfo::Select(_))
        && (option.category.as_deref() == Some("thought_level")
            || option.id == THOUGHT_LEVEL_CONFIG_ID)
}

/// Read the mapping off what an agent actually advertised.
pub fn mapping_from_options(options: &[SessionConfigOptionInfo]) -> DelegationOptionMapping {
    DelegationOptionMapping {
        model_config_id: options
            .iter()
            .find(|o| is_model_option(o))
            .map(|o| o.id.clone()),
        thinking_config_id: options
            .iter()
            .find(|o| is_thinking_option(o))
            .map(|o| o.id.clone()),
    }
}

/// Every value a `select` option offers, flat rows first then grouped ones,
/// in the agent's own order.
fn select_values(option: &SessionConfigOptionInfo) -> Vec<(String, String)> {
    let SessionConfigKindInfo::Select(select) = &option.kind else {
        return Vec::new();
    };
    select
        .options
        .iter()
        .chain(select.groups.iter().flat_map(|g| g.options.iter()))
        .map(|o| (o.value.clone(), o.name.clone()))
        .collect()
}

/// The value a `select` option currently holds.
fn select_current(option: &SessionConfigOptionInfo) -> Option<String> {
    match &option.kind {
        SessionConfigKindInfo::Select(select) => Some(select.current_value.clone()),
        SessionConfigKindInfo::Boolean(_) => None,
    }
}

/// The option ids and values a child must end up holding for a call's
/// explicit selection. Applied on top of whatever the child would otherwise
/// launch with; confirmed on the live session before its first prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedOverrides {
    /// config id → the value the child MUST hold.
    pub expected: BTreeMap<String, String>,
}

impl ResolvedOverrides {
    /// Layer the explicit selection over a child's launch preferences.
    /// Explicit wins over every inherited value for the same id — the
    /// delegation defaults and an assistant's own options included.
    pub fn apply(&self, config_values: &mut BTreeMap<String, String>) {
        for (id, value) in &self.expected {
            config_values.insert(id.clone(), value.clone());
        }
    }
}

/// Turn a call's explicit selection into the option ids/values the child must
/// hold. Refuses up front what the target cannot express, so nothing is
/// spawned for a request that could only fail.
pub fn resolve(
    agent_type: AgentType,
    mapping: &DelegationOptionMapping,
    overrides: &DelegationOverrides,
) -> Result<ResolvedOverrides, Box<DelegationOptionError>> {
    let mut expected = BTreeMap::new();
    if let Some(model) = &overrides.model {
        let Some(id) = &mapping.model_config_id else {
            return Err(Box::new(DelegationOptionError {
                code: option_error_codes::MODEL_NOT_SUPPORTED.to_string(),
                message: format!(
                    "{agent_type} exposes no model selector, so this task cannot be pinned to \
                     a model. Delegate without `model` to use its configured default."
                ),
                agent_type: Some(agent_type),
                model: Some(model.clone()),
                requested: Some(model.clone()),
                available: Vec::new(),
            }));
        };
        expected.insert(id.clone(), model.clone());
    }
    if let Some(thinking) = &overrides.thinking {
        let Some(id) = &mapping.thinking_config_id else {
            return Err(Box::new(DelegationOptionError {
                code: option_error_codes::THINKING_NOT_SUPPORTED.to_string(),
                message: format!(
                    "{agent_type} exposes no thinking-level selector, so this task cannot be \
                     pinned to a thinking level. Delegate without `thinking` to use its \
                     configured default."
                ),
                agent_type: Some(agent_type),
                model: overrides.model.clone(),
                requested: Some(thinking.clone()),
                available: Vec::new(),
            }));
        };
        expected.insert(id.clone(), thinking.clone());
    }
    Ok(ResolvedOverrides { expected })
}

/// One explicit selection the live session does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigMismatch {
    pub config_id: String,
    pub requested: String,
    /// What the session holds instead; `None` when it lists no such option at
    /// all (the mapping was wrong, or the agent withdrew it).
    pub actual: Option<String>,
    /// What the session's option offers, in its own order.
    pub available: Vec<String>,
}

/// The verdict on an explicit selection, read off a live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigConfirmation {
    /// Every explicitly selected value is the one the session holds.
    Applied,
    /// At least one is not — in `expected` order.
    Mismatched(Vec<ConfigMismatch>),
}

impl ConfigConfirmation {
    pub fn is_applied(&self) -> bool {
        matches!(self, Self::Applied)
    }
}

/// Check a session's advertised options against what a call explicitly
/// selected. Exact match only: a model the agent renamed, a level it rounded
/// down, a value it healed to another spelling — all count as NOT applied,
/// because the delegating agent asked for one thing and would otherwise be
/// billed for, and read the answer of, another.
pub fn confirm_against(
    options: &[SessionConfigOptionInfo],
    expected: &BTreeMap<String, String>,
) -> ConfigConfirmation {
    let mut mismatches = Vec::new();
    for (config_id, requested) in expected {
        let option = options.iter().find(|o| &o.id == config_id);
        let actual = option.and_then(select_current);
        if actual.as_deref() == Some(requested.as_str()) {
            continue;
        }
        mismatches.push(ConfigMismatch {
            config_id: config_id.clone(),
            requested: requested.clone(),
            actual,
            available: option
                .map(|o| select_values(o).into_iter().map(|(v, _)| v).collect())
                .unwrap_or_default(),
        });
    }
    if mismatches.is_empty() {
        ConfigConfirmation::Applied
    } else {
        ConfigConfirmation::Mismatched(mismatches)
    }
}

/// The refusal for a session that does not hold what was explicitly selected.
/// The model is named first: a model the agent silently fell back from is the
/// costlier surprise, and the thinking levels in the answer belong to the
/// model that actually runs.
pub fn mismatch_error(
    agent_type: AgentType,
    mapping: &DelegationOptionMapping,
    overrides: &DelegationOverrides,
    mismatches: &[ConfigMismatch],
) -> DelegationOptionError {
    let model_mismatch = mapping
        .model_config_id
        .as_ref()
        .and_then(|id| mismatches.iter().find(|m| &m.config_id == id));
    let thinking_mismatch = mapping
        .thinking_config_id
        .as_ref()
        .and_then(|id| mismatches.iter().find(|m| &m.config_id == id));
    let describe = |m: &ConfigMismatch| match &m.actual {
        Some(actual) => format!("the session runs '{}' instead", actual),
        None => "the session exposes no such option".to_string(),
    };
    let available_list = |m: &ConfigMismatch| {
        if m.available.is_empty() {
            String::new()
        } else {
            format!(" Available: {}.", m.available.join(", "))
        }
    };
    if let Some(m) = model_mismatch {
        return DelegationOptionError {
            code: option_error_codes::INVALID_MODEL.to_string(),
            message: format!(
                "Model '{}' was not applied: {}.{} The task was not started.",
                m.requested,
                describe(m),
                available_list(m)
            ),
            agent_type: Some(agent_type),
            model: overrides
                .model
                .clone()
                .or_else(|| Some(m.requested.clone())),
            requested: Some(m.requested.clone()),
            available: m.available.clone(),
        };
    }
    if let Some(m) = thinking_mismatch {
        return DelegationOptionError {
            code: option_error_codes::INVALID_THINKING.to_string(),
            message: format!(
                "Thinking level '{}' was not applied: {}.{} The task was not started.",
                m.requested,
                describe(m),
                available_list(m)
            ),
            agent_type: Some(agent_type),
            model: overrides.model.clone(),
            requested: Some(m.requested.clone()),
            available: m.available.clone(),
        };
    }
    let detail = mismatches
        .iter()
        .map(|m| format!("'{}'='{}' ({})", m.config_id, m.requested, describe(m)))
        .collect::<Vec<_>>()
        .join(", ");
    DelegationOptionError {
        code: option_error_codes::CONFIG_APPLY_FAILED.to_string(),
        message: format!(
            "The requested selection was not applied: {detail}. The task was not started."
        ),
        agent_type: Some(agent_type),
        model: overrides.model.clone(),
        requested: None,
        available: Vec::new(),
    }
}

/// Build the `get_agent_options` answer from a probe snapshot.
///
/// `selected_model` is the model the probe was asked to switch to, if any.
/// When the session did not end up holding it, the answer is a refusal: the
/// thinking levels in the snapshot belong to whatever model the session
/// actually runs, and handing them back as the selected model's would be a
/// lie the delegating agent acts on.
pub fn build_report(
    agent_type: AgentType,
    bot: Option<String>,
    snapshot: &AgentOptionsSnapshot,
    mapping: &DelegationOptionMapping,
    defaults: Option<&AgentDelegationDefaults>,
    selected_model: Option<&str>,
    cached: bool,
) -> Result<AgentOptionsReport, Box<DelegationOptionError>> {
    let model_option = snapshot.config_options.iter().find(|o| is_model_option(o));
    let thinking_option = snapshot
        .config_options
        .iter()
        .find(|o| is_thinking_option(o));
    let models: Vec<AgentModelInfo> = model_option
        .map(|o| {
            select_values(o)
                .into_iter()
                .map(|(id, name)| AgentModelInfo { id, name })
                .collect()
        })
        .unwrap_or_default();

    if let Some(requested) = selected_model {
        let unapplied = mapping
            .model_config_id
            .as_ref()
            .is_some_and(|id| snapshot.unapplied_config_ids.iter().any(|u| u == id));
        if unapplied || model_option.is_none() {
            return Err(Box::new(DelegationOptionError {
                code: option_error_codes::INVALID_MODEL.to_string(),
                message: format!(
                    "{agent_type} does not offer model '{requested}'.{}",
                    if models.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " Available: {}.",
                            models
                                .iter()
                                .map(|m| m.id.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                ),
                agent_type: Some(agent_type),
                model: Some(requested.to_string()),
                requested: Some(requested.to_string()),
                available: models.iter().map(|m| m.id.clone()).collect(),
            }));
        }
    }

    // What an unadorned delegation runs with: the configured delegation
    // default when there is one, otherwise the agent's own pick (which is
    // what a probe reports as the current value even for an option it
    // applied a selection to — see `report_agent_chosen_values`).
    let inherited = |id: &Option<String>| {
        id.as_ref()
            .and_then(|id| defaults.and_then(|d| d.config_values.get(id).cloned()))
    };
    let default_model =
        inherited(&mapping.model_config_id).or_else(|| model_option.and_then(select_current));
    let default_thinking =
        inherited(&mapping.thinking_config_id).or_else(|| thinking_option.and_then(select_current));

    // The levels belong to the model the probe session actually ran: the one
    // it was asked to switch to, or its own current model.
    let thinking = thinking_option.and_then(|option| {
        let model = selected_model
            .map(str::to_string)
            .or_else(|| model_option.and_then(select_current))?;
        Some(ThinkingLevels {
            model,
            levels: select_values(option).into_iter().map(|(v, _)| v).collect(),
        })
    });

    Ok(AgentOptionsReport {
        agent_type,
        bot,
        models,
        defaults: AgentOptionDefaults {
            model: default_model,
            thinking: default_thinking,
        },
        thinking,
        capabilities: AgentOptionCapabilities {
            model: mapping.model_supported(),
            thinking: mapping.thinking_supported(),
        },
        cached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::types::{
        SessionConfigSelectGroupInfo, SessionConfigSelectInfo, SessionConfigSelectOptionInfo,
    };

    fn select_option(
        id: &str,
        category: Option<&str>,
        current: &str,
        values: &[(&str, &str)],
    ) -> SessionConfigOptionInfo {
        SessionConfigOptionInfo {
            id: id.to_string(),
            name: id.to_string(),
            description: None,
            category: category.map(str::to_string),
            kind: SessionConfigKindInfo::Select(SessionConfigSelectInfo {
                current_value: current.to_string(),
                options: values
                    .iter()
                    .map(|(value, name)| SessionConfigSelectOptionInfo {
                        value: value.to_string(),
                        name: name.to_string(),
                        description: None,
                        reasoning_efforts: None,
                    })
                    .collect(),
                groups: Vec::new(),
            }),
            recommended_value: None,
        }
    }

    fn pi_options(model: &str, thinking: &str) -> Vec<SessionConfigOptionInfo> {
        vec![
            select_option(
                "model",
                Some("model"),
                model,
                &[("a/one", "One"), ("b/two", "Two")],
            ),
            select_option(
                "thought_level",
                Some("thought_level"),
                thinking,
                &[("low", "Low"), ("high", "High")],
            ),
        ]
    }

    fn snapshot(options: Vec<SessionConfigOptionInfo>, unapplied: &[&str]) -> AgentOptionsSnapshot {
        AgentOptionsSnapshot {
            config_options: options,
            unapplied_config_ids: unapplied.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn pi_is_mapped_without_asking_it() {
        let mapping = static_mapping(AgentType::Pi).expect("pi is known");
        assert_eq!(mapping.model_config_id.as_deref(), Some("model"));
        assert_eq!(mapping.thinking_config_id.as_deref(), Some("thought_level"));
        assert!(static_mapping(AgentType::Codex).is_none());
    }

    #[test]
    fn a_mapping_is_read_off_what_an_agent_advertises() {
        let mapping = mapping_from_options(&pi_options("a/one", "low"));
        assert_eq!(mapping.model_config_id.as_deref(), Some("model"));
        assert_eq!(mapping.thinking_config_id.as_deref(), Some("thought_level"));

        // An agent that spells reasoning effort its own way offers no thinking
        // selection — never a guess at a plausible id.
        let odd = vec![select_option(
            "effort",
            Some("reasoning"),
            "x",
            &[("x", "X")],
        )];
        let mapping = mapping_from_options(&odd);
        assert!(!mapping.thinking_supported());
        assert!(!mapping.model_supported());

        // A non-select option is no selector, whatever it is called.
        let boolean = SessionConfigOptionInfo {
            id: "model".to_string(),
            name: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            kind: SessionConfigKindInfo::Boolean(crate::acp::types::SessionConfigBooleanInfo {
                current_value: true,
            }),
            recommended_value: None,
        };
        assert!(!mapping_from_options(&[boolean]).model_supported());
    }

    #[test]
    fn grouped_rows_count_as_offered_values() {
        let mut option = select_option("model", Some("model"), "a/one", &[("a/one", "One")]);
        if let SessionConfigKindInfo::Select(select) = &mut option.kind {
            select.groups.push(SessionConfigSelectGroupInfo {
                group: "b".to_string(),
                name: "B".to_string(),
                options: vec![SessionConfigSelectOptionInfo {
                    value: "b/two".to_string(),
                    name: "Two".to_string(),
                    description: None,
                    reasoning_efforts: None,
                }],
            });
        }
        let values: Vec<String> = select_values(&option).into_iter().map(|(v, _)| v).collect();
        assert_eq!(values, vec!["a/one".to_string(), "b/two".to_string()]);
    }

    #[test]
    fn resolving_refuses_what_the_target_cannot_express() {
        let none = DelegationOptionMapping::default();
        let err = resolve(
            AgentType::Codex,
            &none,
            &DelegationOverrides {
                model: Some("m".into()),
                thinking: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, option_error_codes::MODEL_NOT_SUPPORTED);
        assert_eq!(err.requested.as_deref(), Some("m"));

        let err = resolve(
            AgentType::Codex,
            &none,
            &DelegationOverrides {
                model: None,
                thinking: Some("high".into()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, option_error_codes::THINKING_NOT_SUPPORTED);

        // Nothing selected resolves to nothing — the pre-existing launch.
        assert_eq!(
            resolve(AgentType::Codex, &none, &DelegationOverrides::default()).unwrap(),
            ResolvedOverrides::default()
        );
    }

    #[test]
    fn an_explicit_selection_wins_over_every_inherited_value() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let resolved = resolve(
            AgentType::Pi,
            &mapping,
            &DelegationOverrides {
                model: Some("b/two".into()),
                thinking: Some("high".into()),
            },
        )
        .unwrap();
        let mut config_values = BTreeMap::from([
            ("model".to_string(), "a/one".to_string()),
            ("thought_level".to_string(), "low".to_string()),
            ("permission_mode".to_string(), "ask".to_string()),
        ]);
        resolved.apply(&mut config_values);
        assert_eq!(config_values["model"], "b/two");
        assert_eq!(config_values["thought_level"], "high");
        // An option nobody selected explicitly is left as it was.
        assert_eq!(config_values["permission_mode"], "ask");
    }

    #[test]
    fn confirmation_is_an_exact_match() {
        let options = pi_options("b/two", "high");
        let expected = BTreeMap::from([
            ("model".to_string(), "b/two".to_string()),
            ("thought_level".to_string(), "high".to_string()),
        ]);
        assert_eq!(
            confirm_against(&options, &expected),
            ConfigConfirmation::Applied
        );
        assert!(confirm_against(&options, &expected).is_applied());

        // The agent fell back to another model: a mismatch, with what it runs
        // and what it offers.
        let fell_back = BTreeMap::from([("model".to_string(), "a/one".to_string())]);
        let ConfigConfirmation::Mismatched(mismatches) = confirm_against(&options, &fell_back)
        else {
            panic!("a different model is not applied");
        };
        assert_eq!(mismatches.len(), 1);
        assert_eq!(mismatches[0].actual.as_deref(), Some("b/two"));
        assert_eq!(mismatches[0].available, vec!["a/one", "b/two"]);

        // An option the session does not list at all is a mismatch too.
        let unknown = BTreeMap::from([("reasoning_effort".to_string(), "high".to_string())]);
        let ConfigConfirmation::Mismatched(mismatches) = confirm_against(&options, &unknown) else {
            panic!("an absent option is not applied");
        };
        assert_eq!(mismatches[0].actual, None);
        assert!(mismatches[0].available.is_empty());

        // Nothing selected needs no confirmation.
        assert_eq!(
            confirm_against(&options, &BTreeMap::new()),
            ConfigConfirmation::Applied
        );
    }

    #[test]
    fn a_mismatch_is_named_as_the_option_it_breaks() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let overrides = DelegationOverrides {
            model: Some("a/one".into()),
            thinking: Some("max".into()),
        };
        let options = pi_options("b/two", "high");
        let ConfigConfirmation::Mismatched(mismatches) = confirm_against(
            &options,
            &BTreeMap::from([
                ("model".to_string(), "a/one".to_string()),
                ("thought_level".to_string(), "max".to_string()),
            ]),
        ) else {
            panic!("both are wrong");
        };
        // The model is reported first — its fallback is the costlier surprise.
        let err = mismatch_error(AgentType::Pi, &mapping, &overrides, &mismatches);
        assert_eq!(err.code, option_error_codes::INVALID_MODEL);
        assert_eq!(err.requested.as_deref(), Some("a/one"));
        assert_eq!(err.available, vec!["a/one", "b/two"]);
        assert!(err.message.contains("b/two"), "{}", err.message);

        let only_thinking = vec![mismatches[1].clone()];
        let err = mismatch_error(AgentType::Pi, &mapping, &overrides, &only_thinking);
        assert_eq!(err.code, option_error_codes::INVALID_THINKING);
        assert_eq!(err.requested.as_deref(), Some("max"));
        assert_eq!(err.model.as_deref(), Some("a/one"));

        // A mismatch on an id that is neither is the generic failure.
        let odd = vec![ConfigMismatch {
            config_id: "reasoning_effort".into(),
            requested: "high".into(),
            actual: None,
            available: vec![],
        }];
        let err = mismatch_error(AgentType::Pi, &mapping, &overrides, &odd);
        assert_eq!(err.code, option_error_codes::CONFIG_APPLY_FAILED);
    }

    #[test]
    fn a_report_lists_the_models_the_levels_and_the_defaults() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let report = build_report(
            AgentType::Pi,
            None,
            &snapshot(pi_options("a/one", "low"), &[]),
            &mapping,
            None,
            None,
            false,
        )
        .unwrap();
        assert_eq!(report.models.len(), 2);
        assert_eq!(report.models[1].id, "b/two");
        assert_eq!(report.models[1].name, "Two");
        assert_eq!(report.defaults.model.as_deref(), Some("a/one"));
        assert_eq!(report.defaults.thinking.as_deref(), Some("low"));
        let thinking = report.thinking.expect("levels");
        assert_eq!(thinking.model, "a/one");
        assert_eq!(thinking.levels, vec!["low", "high"]);
        assert!(report.capabilities.model && report.capabilities.thinking);
        assert!(!report.cached);
    }

    #[test]
    fn the_delegation_default_is_reported_over_the_agents_own_pick() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let defaults = AgentDelegationDefaults {
            mode_id: None,
            config_values: BTreeMap::from([("model".to_string(), "b/two".to_string())]),
        };
        let report = build_report(
            AgentType::Pi,
            None,
            &snapshot(pi_options("a/one", "low"), &[]),
            &mapping,
            Some(&defaults),
            None,
            true,
        )
        .unwrap();
        assert_eq!(report.defaults.model.as_deref(), Some("b/two"));
        // Untouched by the defaults: the agent's own.
        assert_eq!(report.defaults.thinking.as_deref(), Some("low"));
        assert!(report.cached);
    }

    #[test]
    fn levels_answered_for_a_model_belong_to_that_model() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let report = build_report(
            AgentType::Pi,
            Some("uid".into()),
            &snapshot(pi_options("b/two", "high"), &[]),
            &mapping,
            None,
            Some("b/two"),
            false,
        )
        .unwrap();
        assert_eq!(report.thinking.unwrap().model, "b/two");
        assert_eq!(report.bot.as_deref(), Some("uid"));
    }

    /// The probe switched to no such model, so the session still runs its own
    /// — and its thinking levels are NOT the requested model's.
    #[test]
    fn a_model_the_probe_could_not_apply_is_refused_not_answered() {
        let mapping = static_mapping(AgentType::Pi).unwrap();
        let err = build_report(
            AgentType::Pi,
            None,
            &snapshot(pi_options("a/one", "low"), &["model"]),
            &mapping,
            None,
            Some("nope/nope"),
            false,
        )
        .unwrap_err();
        assert_eq!(err.code, option_error_codes::INVALID_MODEL);
        assert_eq!(err.requested.as_deref(), Some("nope/nope"));
        assert_eq!(err.available, vec!["a/one", "b/two"]);
    }

    #[test]
    fn an_agent_without_selectors_reports_no_capabilities() {
        let report = build_report(
            AgentType::Codex,
            None,
            &snapshot(Vec::new(), &[]),
            &DelegationOptionMapping::default(),
            None,
            None,
            false,
        )
        .unwrap();
        assert!(report.models.is_empty());
        assert!(report.thinking.is_none());
        assert!(!report.capabilities.model && !report.capabilities.thinking);
        assert_eq!(report.defaults, AgentOptionDefaults::default());
    }
}
