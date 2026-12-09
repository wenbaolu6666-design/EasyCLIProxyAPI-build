use crate::snapshot::normalize_pre_catalog_model;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use rusqlite::params;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct RankingLocalMetricsDto {
    pub period: String,
    pub mode: String,
    pub start: String,
    pub end: String,
    pub total_tokens: String,
    pub input_tokens: String,
    pub output_tokens: String,
    pub cache_read_tokens: String,
    pub cache_write_tokens: String,
    pub reasoning_tokens: String,
    pub request_count: String,
    pub success_count: String,
    pub success_rate: String,
    pub cache_read_rate: Option<String>,
    pub ttft_mean_ms: Option<String>,
    pub ttft_samples: String,
    pub latency_mean_ms: Option<String>,
    pub latency_samples: String,
    pub cost_usd: Option<String>,
    pub cost_complete: bool,
    pub matched_models: Option<i64>,
    pub total_models: i64,
    pub excluded_tokens: String,
    pub excluded_requests: String,
}

#[derive(Default)]
struct Prices {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

struct CatalogModel {
    prices: Prices,
}

struct ModelCatalog {
    by_name: HashMap<String, CatalogModel>,
}

impl ModelCatalog {
    fn parse(value: &serde_json::Value) -> Result<Self, String> {
        let models = value
            .get("models")
            .and_then(|v| v.as_array())
            .ok_or("invalid model catalog")?;
        let mut by_name = HashMap::new();
        for model in models {
            let Some(name) = model.get("model_name").and_then(|v| v.as_str()) else {
                continue;
            };
            let prices = model.get("prices").and_then(|v| v.get("default"));
            let entry = CatalogModel {
                prices: Prices {
                    input: prices.and_then(|p| p.get("input")).and_then(parse_price),
                    output: prices.and_then(|p| p.get("output")).and_then(parse_price),
                    cache_read: prices
                        .and_then(|p| p.get("cache_read"))
                        .and_then(parse_price),
                    cache_write: prices
                        .and_then(|p| p.get("cache_write"))
                        .and_then(parse_price),
                },
            };
            for key in std::iter::once(name.to_string()).chain(
                model
                    .get("alias")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string)),
            ) {
                by_name
                    .entry(key.to_ascii_lowercase())
                    .or_insert_with(|| CatalogModel {
                        prices: Prices {
                            input: entry.prices.input,
                            output: entry.prices.output,
                            cache_read: entry.prices.cache_read,
                            cache_write: entry.prices.cache_write,
                        },
                    });
            }
        }
        Ok(Self { by_name })
    }

    fn resolve(&self, raw: &str) -> Option<&CatalogModel> {
        let name = normalize_pre_catalog_model(raw)?;
        let mut candidate = name.to_ascii_lowercase();
        if let Some(found) = self.by_name.get(&candidate) {
            return Some(found);
        }
        for _ in 0..2 {
            let stripped = strip_gateway_suffix(&candidate)?;
            candidate = stripped;
            if let Some(found) = self.by_name.get(&candidate) {
                return Some(found);
            }
        }
        None
    }
}

fn parse_price(value: &serde_json::Value) -> Option<f64> {
    value
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn strip_gateway_suffix(lower: &str) -> Option<String> {
    const SUFFIXES: &[&str] = &[
        ":free",
        ":thinking",
        ":online",
        ":nitro",
        ":floor",
        ":extended",
        ":beta",
        ":exacto",
        ":batch",
        "[1m]",
        "[2m]",
        "-non-thinking",
        "-nothinking",
        "-thinking",
        "-minimal",
        "-low",
        "-medium",
        "-xhigh",
        "-high",
        "-tiered",
    ];
    for suffix in SUFFIXES {
        if lower.len() > suffix.len() && lower.ends_with(*suffix) {
            return Some(lower[..lower.len() - suffix.len()].to_string());
        }
    }
    if lower.ends_with(')') {
        if let Some(open) = lower.rfind('(') {
            if open > 0 {
                let inside = &lower[open + 1..lower.len() - 1];
                let allowed = matches!(
                    inside,
                    "minimal"
                        | "low"
                        | "medium"
                        | "high"
                        | "xhigh"
                        | "max"
                        | "none"
                        | "off"
                        | "auto"
                ) || (!inside.is_empty()
                    && inside.len() <= 8
                    && inside.bytes().all(|b| b.is_ascii_digit()));
                if allowed {
                    return Some(lower[..open].to_string());
                }
            }
        }
    }
    None
}

fn boundary(naive: chrono::NaiveDateTime) -> DateTime<Local> {
    Local
        .from_local_datetime(&naive)
        .single()
        .or_else(|| Local.from_local_datetime(&naive).earliest())
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .unwrap_or_else(|| naive.and_utc().with_timezone(&Local))
}

fn midnight(date: NaiveDate) -> DateTime<Local> {
    boundary(date.and_hms_opt(0, 0, 0).unwrap())
}

fn period_range(
    period: &str,
    now: DateTime<Local>,
) -> Result<(i64, i64, DateTime<Local>, DateTime<Local>, bool), String> {
    let today = midnight(now.date_naive());
    let (start, end, closed) = match period {
        "today" => (today, now, false),
        "yesterday" => (
            midnight(today.date_naive() - Duration::days(1)),
            today,
            true,
        ),
        "week" => {
            let monday =
                today.date_naive() - Duration::days(today.weekday().num_days_from_monday() as i64);
            (midnight(monday - Duration::days(7)), midnight(monday), true)
        }
        "month" => {
            let first = NaiveDate::from_ymd_opt(now.year(), now.month(), 1).unwrap();
            let previous = NaiveDate::from_ymd_opt(
                if now.month() == 1 {
                    now.year() - 1
                } else {
                    now.year()
                },
                if now.month() == 1 {
                    12
                } else {
                    now.month() - 1
                },
                1,
            )
            .unwrap();
            (midnight(previous), midnight(first), true)
        }
        "year" => (
            midnight(NaiveDate::from_ymd_opt(now.year(), 1, 1).unwrap()),
            now,
            false,
        ),
        "all" => (
            midnight(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
            now,
            false,
        ),
        _ => return Err("invalid local ranking period".into()),
    };
    let end_ms = if closed {
        end.timestamp_millis().saturating_sub(1)
    } else {
        end.timestamp_millis()
    };
    Ok((start.timestamp_millis(), end_ms, start, end, closed))
}

fn add_i64(total: &mut i64, value: i64) {
    *total = total.saturating_add(value);
}

fn pct(numerator: i64, denominator: i64) -> Option<String> {
    if denominator <= 0 {
        return None;
    }
    Some(format!(
        "{:.2}",
        numerator as f64 * 100.0 / denominator as f64
    ))
}

fn mean(sum: i64, samples: i64) -> Option<String> {
    if samples <= 0 {
        return None;
    }
    Some(format!("{:.2}", sum as f64 / samples as f64))
}

pub fn compute_local_metrics(
    root: &Path,
    period: &str,
    mode: &str,
    catalog_value: Option<&serde_json::Value>,
    now: DateTime<Local>,
) -> Result<RankingLocalMetricsDto, String> {
    if !matches!(mode, "all" | "filtered") {
        return Err("invalid local ranking mode".into());
    }
    let catalog = catalog_value.map(ModelCatalog::parse).transpose()?;
    if mode == "filtered" && catalog.is_none() {
        return Err("authoritative model catalog is required".into());
    }
    let (start_ms, end_ms, start, end, _) = period_range(period, now)?;
    let conn = ecpa_usage::open_usage_database_at(root)?;
    let model_expr = "CASE WHEN lower(trim(COALESCE(response_model, ''))) NOT IN ('', 'unknown') THEN response_model ELSE model END";
    if mode == "all" {
        let through =
            DateTime::from_timestamp_millis(end_ms).ok_or("invalid local ranking end time")?;
        let overview =
            ecpa_usage::usage_overview_for_window(&conn, start.to_rfc3339(), through.to_rfc3339())?;
        let timing_sql = format!("SELECT COUNT(DISTINCT {model_expr}),
            SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND ttft_ms BETWEEN 1 AND 3600000 THEN ttft_ms END),
            COUNT(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND ttft_ms BETWEEN 1 AND 3600000 THEN 1 END),
            SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND latency_ms BETWEEN 1 AND 3600000 THEN latency_ms END),
            COUNT(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND latency_ms BETWEEN 1 AND 3600000 THEN 1 END)
            FROM usage_events WHERE timestamp_ms BETWEEN ?1 AND ?2");
        let (models, ttft_sum, ttft_samples, latency_sum, latency_samples): (
            i64,
            Option<i64>,
            i64,
            Option<i64>,
            i64,
        ) = conn
            .query_row(&timing_sql, params![start_ms, end_ms], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|error| format!("Failed to read local timing samples: {error}"))?;
        return Ok(RankingLocalMetricsDto {
            period: period.into(),
            mode: mode.into(),
            start: start.to_rfc3339(),
            end: end.to_rfc3339(),
            total_tokens: overview.total_tokens.to_string(),
            input_tokens: overview.input_tokens.to_string(),
            output_tokens: overview.output_tokens.to_string(),
            reasoning_tokens: overview.reasoning_tokens.to_string(),
            cache_read_tokens: overview.cache_read_tokens.to_string(),
            cache_write_tokens: overview.cache_creation_tokens.to_string(),
            request_count: overview.total_requests.to_string(),
            success_count: overview.success_count.to_string(),
            success_rate: format!("{:.2}", overview.success_rate),
            cache_read_rate: (overview.input_tokens > 0)
                .then(|| format!("{:.2}", overview.cache_hit_rate * 100.0)),
            ttft_mean_ms: mean(ttft_sum.unwrap_or(0), ttft_samples),
            ttft_samples: ttft_samples.to_string(),
            latency_mean_ms: mean(latency_sum.unwrap_or(0), latency_samples),
            latency_samples: latency_samples.to_string(),
            cost_usd: (overview.priced_requests > 0)
                .then(|| format!("{:.2}", overview.estimated_cost)),
            cost_complete: overview.priced_requests == overview.total_requests,
            matched_models: None,
            total_models: models,
            excluded_tokens: "0".into(),
            excluded_requests: "0".into(),
        });
    }
    let sql = format!(
        r#"
        SELECT {model_expr} AS raw_model,
            COALESCE(SUM(MAX(total_tokens, 0)), 0),
            COALESCE(SUM(MAX(input_tokens, 0)), 0),
            COALESCE(SUM(MAX(output_tokens, 0)), 0),
            COALESCE(SUM(MAX(cache_read_tokens, 0)), 0),
            COALESCE(SUM(MAX(cache_creation_tokens, 0)), 0),
            COALESCE(SUM(MAX(reasoning_tokens, 0)), 0),
            COUNT(1),
            COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND ttft_ms <= 3600000 THEN ttft_ms ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND ttft_ms <= 3600000 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND latency_ms > 0 AND latency_ms <= 3600000 THEN latency_ms ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND latency_ms > 0 AND latency_ms <= 3600000 THEN 1 ELSE 0 END), 0)
        FROM usage_events
        WHERE timestamp_ms >= ?1 AND timestamp_ms <= ?2
          AND (generate != 0 OR total_tokens > 0 OR input_tokens > 0 OR output_tokens > 0
            OR cached_tokens > 0 OR cache_read_tokens > 0 OR cache_creation_tokens > 0 OR reasoning_tokens > 0)
        GROUP BY {model_expr}
    "#
    );
    let mut statement = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare local ranking query: {e}"))?;
    let rows = statement
        .query_map(params![start_ms, end_ms], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })
        .map_err(|e| format!("Failed to query local ranking metrics: {e}"))?;

    let mut total_tokens = 0i64;
    let mut input_tokens = 0i64;
    let mut output_tokens = 0i64;
    let mut cache_read_tokens = 0i64;
    let mut cache_write_tokens = 0i64;
    let mut reasoning_tokens = 0i64;
    let mut request_count = 0i64;
    let mut success_count = 0i64;
    let mut ttft_sum_ms = 0i64;
    let mut ttft_samples = 0i64;
    let mut latency_sum_ms = 0i64;
    let mut latency_samples = 0i64;
    let mut excluded_tokens = 0i64;
    let mut excluded_requests = 0i64;
    let (mut matched_models, mut total_models, mut cost_usd, mut cost_complete) =
        (0i64, 0i64, 0.0f64, true);

    for row in rows {
        let (
            raw_model,
            total,
            input,
            output,
            cache_read,
            cache_write,
            reasoning,
            requests,
            successes,
            ttft_sum,
            ttft_n,
            latency_sum,
            latency_n,
        ) = row.map_err(|e| format!("Failed to read local ranking metrics: {e}"))?;
        total_models += 1;
        let matched = catalog
            .as_ref()
            .and_then(|catalog| catalog.resolve(&raw_model));
        if mode == "filtered" && matched.is_none() {
            add_i64(&mut excluded_tokens, total);
            add_i64(&mut excluded_requests, requests);
            continue;
        }
        let input = input.max(cache_read.saturating_add(cache_write));
        let output = output.max(reasoning);
        let total = total.max(input.saturating_add(output));
        add_i64(&mut total_tokens, total);
        add_i64(&mut input_tokens, input);
        add_i64(&mut output_tokens, output);
        add_i64(&mut cache_read_tokens, cache_read);
        add_i64(&mut cache_write_tokens, cache_write);
        add_i64(&mut reasoning_tokens, reasoning);
        add_i64(&mut request_count, requests);
        add_i64(&mut success_count, successes);
        add_i64(&mut ttft_sum_ms, ttft_sum);
        add_i64(&mut ttft_samples, ttft_n);
        add_i64(&mut latency_sum_ms, latency_sum);
        add_i64(&mut latency_samples, latency_n);
        if matched.is_some() {
            matched_models += 1;
        }
        if let Some(model) = matched {
            let prices = &model.prices;
            if prices.input.is_none()
                || prices.output.is_none()
                || prices.cache_read.is_none()
                || prices.cache_write.is_none()
            {
                cost_complete = false;
            }
            let uncached = input
                .saturating_sub(cache_read)
                .saturating_sub(cache_write)
                .max(0);
            cost_usd += (uncached as f64 * prices.input.unwrap_or(0.0)
                + cache_read as f64 * prices.cache_read.unwrap_or(0.0)
                + cache_write as f64 * prices.cache_write.unwrap_or(0.0)
                + output as f64 * prices.output.unwrap_or(0.0))
                / 1_000_000.0;
        } else {
            cost_complete = false;
        }
    }

    Ok(RankingLocalMetricsDto {
        period: period.into(),
        mode: mode.into(),
        start: start.to_rfc3339(),
        end: end.to_rfc3339(),
        total_tokens: total_tokens.to_string(),
        input_tokens: input_tokens.to_string(),
        output_tokens: output_tokens.to_string(),
        cache_read_tokens: cache_read_tokens.to_string(),
        cache_write_tokens: cache_write_tokens.to_string(),
        reasoning_tokens: reasoning_tokens.to_string(),
        request_count: request_count.to_string(),
        success_count: success_count.to_string(),
        success_rate: pct(success_count, request_count).unwrap_or_else(|| "0.00".into()),
        cache_read_rate: pct(cache_read_tokens, input_tokens),
        ttft_mean_ms: mean(ttft_sum_ms, ttft_samples),
        ttft_samples: ttft_samples.to_string(),
        latency_mean_ms: mean(latency_sum_ms, latency_samples),
        latency_samples: latency_samples.to_string(),
        cost_usd: if cost_usd > 0.0 {
            Some(format!("{cost_usd:.2}"))
        } else {
            None
        },
        cost_complete,
        matched_models: Some(matched_models),
        total_models,
        excluded_tokens: excluded_tokens.to_string(),
        excluded_requests: excluded_requests.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_resolves_aliases_paths_and_gateway_suffixes() {
        let catalog = ModelCatalog::parse(&serde_json::json!({"models": [{
            "model_name": "step-5", "alias": ["step-five"], "prices": {"default": {"input": "1"}}
        }]}))
        .unwrap();
        assert!(catalog.resolve("provider/step-5").is_some());
        assert!(catalog.resolve("STEP-FIVE").is_some());
        assert!(catalog.resolve("step-5:online").is_some());
        assert!(catalog.resolve("step-5-research").is_none());
    }
}
