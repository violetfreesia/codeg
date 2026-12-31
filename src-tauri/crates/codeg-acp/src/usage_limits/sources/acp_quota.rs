//! Generic parser for ACP `quota/status_update` notifications pushed by an
//! adapter whose runtime tracks an account or gateway quota on behalf of the
//! active session.
//!
//! Shape (ACP "Quotas and Limits" draft, with optional display & balance
//! fields):
//! ```json
//! {
//!   "pools": [{
//!     "poolId": "monthly",
//!     "label": "Monthly",
//!     "meters": [{
//!       "meterId": "monthly",
//!       "label": "Monthly",
//!       "scopeLabel": "¥1328.3 / ¥3000",
//!       "window": "P30D",
//!       "usedPercent": 44.3,
//!       "resetsAt": "2027-01-01T00:00:00Z",
//!       "used": 1328.3,
//!       "limit": 3000.0,
//!       "remaining": 1671.7,
//!       "unit": "CNY",
//!       "status": "ok"
//!     }]
//!   }],
//!   "accountLabel": "alice",
//!   "planLabel": "Pro",
//!   "updatedAt": "2026-12-26T03:00:00Z"
//! }
//! ```

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::usage_limits::model::{
    BalanceUnit, UsageBalance, UsageFigures, UsageWindow, WindowKind,
};

use super::{clamp_percent, number, time};

/// Parsed figures and metadata from one generic `quota/status_update` payload.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAcpQuota {
    pub figures: UsageFigures,
    pub account_label: Option<String>,
    pub plan_label: Option<String>,
    pub data_at: Option<DateTime<Utc>>,
}

/// Parses a generic ACP `quota/status_update` payload into [`UsageFigures`].
/// Returns `None` when `pools` is empty or yields neither windows nor balances.
pub fn parse_status(status: &Value) -> Option<ParsedAcpQuota> {
    let pools = status.get("pools").and_then(Value::as_array)?;
    if pools.is_empty() {
        return None;
    }

    let mut windows = Vec::new();
    let mut balances = Vec::new();
    let mut seen_windows: HashSet<String> = HashSet::new();
    let mut seen_balances: HashSet<String> = HashSet::new();

    for pool in pools {
        let Some(pool_id) = non_empty_str(pool.get("poolId")) else {
            continue;
        };
        let pool_label = non_empty_str(pool.get("label"));
        let Some(meters) = pool.get("meters").and_then(Value::as_array) else {
            continue;
        };

        for meter in meters {
            let Some(meter_id) = non_empty_str(meter.get("meterId")) else {
                continue;
            };
            let meter_label = non_empty_str(meter.get("label"));
            let scope_label = non_empty_str(meter.get("scopeLabel")).map(str::to_string);
            let duration_mins = meter
                .get("window")
                .and_then(Value::as_str)
                .and_then(iso_duration_mins);
            let resets_at = time(meter.get("resetsAt"));
            let used = number(meter.get("used")).filter(|v| *v >= 0.0);
            let limit = number(meter.get("limit")).filter(|v| *v > 0.0);
            let remaining = number(meter.get("remaining")).filter(|v| *v >= 0.0);
            let meter_status = non_empty_str(meter.get("status"));
            let unit = non_empty_str(meter.get("unit"));

            let kind = infer_window_kind(meter_id, duration_mins);

            let used_percent = number(meter.get("usedPercent"))
                .or_else(|| match (used, limit) {
                    (Some(u), Some(l)) if l > 0.0 => Some(u / l * 100.0),
                    _ => None,
                })
                .map(|pct| {
                    if meter_status == Some("exceeded") {
                        pct.max(100.0)
                    } else {
                        pct
                    }
                })
                .or_else(|| (meter_status == Some("exceeded")).then_some(100.0));

            if let Some(pct) = used_percent {
                let id = window_id(pools.len(), pool_id, meter_id);
                if seen_windows.insert(id.clone()) {
                    let label = meter_label
                        .or(pool_label)
                        .map(str::to_string)
                        .unwrap_or_else(|| default_window_label(kind, meter_id));
                    windows.push(UsageWindow {
                        id,
                        kind,
                        label,
                        scope_label,
                        used_percent: clamp_percent(pct),
                        resets_at,
                        duration_mins,
                        model_scope: Vec::new(),
                    });
                }
            }

            if let Some(unit_raw) = unit {
                if unit_raw.eq_ignore_ascii_case("credits") {
                    if remaining.is_some() || used.is_some() || limit.is_some() {
                        let id = "credits".to_string();
                        if seen_balances.insert(id.clone()) {
                            let mut bal = UsageBalance::new(
                                id,
                                meter_label.or(pool_label).unwrap_or("Credits"),
                                BalanceUnit::Credits,
                            );
                            bal.remaining = remaining;
                            bal.used = used;
                            bal.limit = limit;
                            balances.push(bal);
                        }
                    }
                } else {
                    let code_upper = unit_raw.to_ascii_uppercase();
                    let code_lower = unit_raw.to_ascii_lowercase();
                    let computed_remaining = remaining.or_else(|| match (limit, used) {
                        (Some(l), Some(u)) => Some((l - u).max(0.0)),
                        _ => None,
                    });
                    if let Some(rem) = computed_remaining {
                        let id = format!("balance:{code_lower}");
                        if seen_balances.insert(id.clone()) {
                            let mut bal = UsageBalance::new(
                                id,
                                pool_label.unwrap_or("Balance"),
                                BalanceUnit::Currency(code_upper.clone()),
                            );
                            bal.remaining = Some(rem);
                            bal.limit = limit;
                            balances.push(bal);
                        }
                    }
                    if let Some(spent) = used {
                        let is_monthly = kind == WindowKind::Monthly
                            || meter_id == "monthly"
                            || meter_id == "spend_monthly"
                            || meter_id == "monthly_spend";
                        let id = if is_monthly {
                            "spend_monthly".to_string()
                        } else {
                            format!("spend:{meter_id}")
                        };
                        if seen_balances.insert(id.clone()) {
                            let mut bal = UsageBalance::new(
                                id,
                                if is_monthly {
                                    "Monthly spend"
                                } else {
                                    meter_label.unwrap_or(meter_id)
                                },
                                BalanceUnit::Currency(code_upper),
                            );
                            bal.used = Some(spent);
                            bal.limit = limit;
                            balances.push(bal);
                        }
                    }
                }
            }
        }
    }

    let figures = UsageFigures {
        windows,
        balances,
        reset_credits: None,
    };
    if figures.is_empty() {
        return None;
    }

    Some(ParsedAcpQuota {
        figures,
        account_label: non_empty_str(status.get("accountLabel")).map(str::to_string),
        plan_label: non_empty_str(status.get("planLabel")).map(str::to_string),
        data_at: time(status.get("updatedAt")),
    })
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn window_id(pool_count: usize, pool_id: &str, meter_id: &str) -> String {
    if meter_id == "monthly_spend" || (pool_count == 1 && pool_id == meter_id) {
        meter_id.to_string()
    } else {
        format!("{pool_id}:{meter_id}")
    }
}

fn infer_window_kind(meter_id: &str, duration_mins: Option<u32>) -> WindowKind {
    if let Some(mins) = duration_mins {
        if mins <= 24 * 60 {
            return WindowKind::Session;
        }
        if mins <= 10 * 24 * 60 {
            return WindowKind::Weekly;
        }
        if mins >= 27 * 24 * 60 && mins <= 32 * 24 * 60 {
            return WindowKind::Monthly;
        }
    }
    match meter_id {
        "five_hour" | "session" => WindowKind::Session,
        "weekly" => WindowKind::Weekly,
        "monthly" | "monthly_spend" | "spend_monthly" => WindowKind::Monthly,
        _ => WindowKind::Other,
    }
}

fn default_window_label(kind: WindowKind, meter_id: &str) -> String {
    match kind {
        WindowKind::Session => "Session".to_string(),
        WindowKind::Weekly => "Weekly".to_string(),
        WindowKind::Monthly => "Monthly".to_string(),
        WindowKind::Other => meter_id.to_string(),
    }
}

/// Minutes in simple ISO 8601 durations (`PT5H`, `PT90M`, `P7D`, `P30D`, `P1M`).
fn iso_duration_mins(text: &str) -> Option<u32> {
    if text == "P1M" {
        return Some(30 * 24 * 60);
    }
    let (unit_mins, digits) = if let Some(rest) = text.strip_prefix("PT") {
        if let Some(hours) = rest.strip_suffix('H') {
            (60u32, hours)
        } else {
            (1u32, rest.strip_suffix('M')?)
        }
    } else {
        (1440u32, text.strip_prefix('P')?.strip_suffix('D')?)
    };
    let count: u32 = digits.parse().ok()?;
    (count > 0).then(|| count.saturating_mul(unit_mins))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_or_missing_pools_returns_none() {
        assert!(parse_status(&json!({})).is_none());
        assert!(parse_status(&json!({"pools": []})).is_none());
        assert!(parse_status(&json!({"pools": [{"poolId": "m", "meters": []}]})).is_none());
    }

    #[test]
    fn parses_bounded_monthly_pool_with_scope_label_and_balances() {
        let payload = json!({
            "pools": [{
                "poolId": "monthly",
                "label": "Gateway",
                "meters": [{
                    "meterId": "monthly",
                    "window": "P30D",
                    "usedPercent": 44.28,
                    "scopeLabel": "¥1328.3 / ¥3000",
                    "resetsAt": "2027-01-01T00:00:00Z",
                    "used": 1328.3,
                    "limit": 3000.0,
                    "remaining": 1671.7,
                    "unit": "CNY",
                    "status": "warning"
                }]
            }],
            "accountLabel": "alice",
            "updatedAt": "2026-12-26T03:00:00Z"
        });

        let parsed = parse_status(&payload).expect("parsed");
        assert_eq!(parsed.account_label.as_deref(), Some("alice"));
        assert!(parsed.data_at.is_some());
        assert_eq!(parsed.figures.windows.len(), 1);
        let w = &parsed.figures.windows[0];
        assert_eq!(w.id, "monthly");
        assert_eq!(w.kind, WindowKind::Monthly);
        assert_eq!(w.scope_label.as_deref(), Some("¥1328.3 / ¥3000"));
        assert!((w.used_percent - 44.28).abs() < 0.001);
        assert!(w.resets_at.is_some());

        assert_eq!(parsed.figures.balances.len(), 2);
        assert_eq!(parsed.figures.balances[0].id, "balance:cny");
        assert_eq!(parsed.figures.balances[0].remaining, Some(1671.7));
        assert_eq!(parsed.figures.balances[0].limit, Some(3000.0));
        assert_eq!(parsed.figures.balances[1].id, "spend_monthly");
        assert_eq!(parsed.figures.balances[1].used, Some(1328.3));
    }

    #[test]
    fn parses_unlimited_spend_only_meter() {
        let payload = json!({
            "pools": [{
                "poolId": "monthly",
                "meters": [{
                    "meterId": "spend_monthly",
                    "used": 210.5,
                    "unit": "CNY"
                }]
            }],
            "planLabel": "Unlimited"
        });

        let parsed = parse_status(&payload).expect("parsed");
        assert_eq!(parsed.plan_label.as_deref(), Some("Unlimited"));
        assert!(parsed.figures.windows.is_empty());
        assert_eq!(parsed.figures.balances.len(), 1);
        assert_eq!(parsed.figures.balances[0].id, "spend_monthly");
        assert_eq!(parsed.figures.balances[0].used, Some(210.5));
        assert_eq!(
            parsed.figures.balances[0].unit,
            BalanceUnit::Currency("CNY".into())
        );
    }

    #[test]
    fn exceeded_status_clamps_to_hundred_percent() {
        let payload = json!({
            "pools": [{
                "poolId": "monthly",
                "meters": [{
                    "meterId": "monthly",
                    "used": 3200.0,
                    "limit": 3000.0,
                    "status": "exceeded"
                }]
            }]
        });
        let parsed = parse_status(&payload).expect("parsed");
        assert_eq!(parsed.figures.windows[0].used_percent, 100.0);
    }
}
