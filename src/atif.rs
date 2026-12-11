//! The run as an ATIF trajectory (Agent Trajectory Interchange Format, used by Harbor):
//! https://docs.harborframework.com/agents/atif
//!
//! `trajectory.json` is rewritten after every step, so a run that is killed part way
//! still leaves a valid trajectory with running totals in `final_metrics`.

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: &str = "ATIF-v1.8";

pub struct Trajectory {
    path: PathBuf,
    root: Value,
    steps: Vec<Value>,
    final_metrics: Value,
}

/// Token and cost totals for `final_metrics`.
pub struct Totals {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub cost: Option<f64>,
}

impl Trajectory {
    pub fn new(path: PathBuf, model: &str, effort: &str, tools: &Value) -> Self {
        // ATIF tool definitions follow OpenAI's function-calling schema.
        let tool_definitions: Vec<Value> = tools
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| json!({"type": "function", "function": {"name": t["name"], "description": t["description"], "parameters": t["input_schema"]}}))
            .collect();
        let root = json!({
            "schema_version": SCHEMA_VERSION,
            "session_id": uuid4(),
            "agent": {
                "name": "cody",
                "version": env!("CARGO_PKG_VERSION"),
                "model_name": model,
                "tool_definitions": tool_definitions,
                "extra": {"reasoning_effort": effort},
            },
        });
        Trajectory { path, root, steps: Vec::new(), final_metrics: Value::Null }
    }

    /// Append a step; `step_id` and `timestamp` are filled in. Fields set to null are dropped.
    pub fn push(&mut self, source: &str, mut step: Value) {
        let obj = step.as_object_mut().expect("step is an object");
        obj.retain(|_, v| !v.is_null());
        let mut full = Map::new();
        full.insert("step_id".into(), json!(self.steps.len() + 1));
        full.insert("timestamp".into(), json!(now_iso8601()));
        full.insert("source".into(), json!(source));
        full.extend(std::mem::take(obj));
        self.steps.push(Value::Object(full));
    }

    pub fn set_totals(&mut self, t: &Totals, extra: Value) {
        let mut extra = extra;
        extra["total_cache_creation_input_tokens"] = json!(t.cache_write);
        self.final_metrics = json!({
            "total_prompt_tokens": t.input + t.cache_read + t.cache_write,
            "total_completion_tokens": t.output,
            "total_cached_tokens": t.cache_read,
            "total_cost_usd": t.cost,
            "extra": extra,
        });
        if let Some(m) = self.final_metrics.as_object_mut() {
            m.retain(|_, v| !v.is_null());
        }
    }

    /// Write the trajectory atomically (temp file + rename).
    pub fn save(&self) {
        let mut doc = self.root.clone();
        doc["steps"] = json!(self.steps);
        if !self.final_metrics.is_null() {
            let mut fm = self.final_metrics.clone();
            fm["total_steps"] = json!(self.steps.len());
            doc["final_metrics"] = fm;
        }
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&doc).unwrap()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

/// Per-call metrics from an Anthropic `usage` object, in ATIF's terms
/// (`prompt_tokens` includes cached and cache-write tokens).
pub fn step_metrics(usage: &Value, cost: Option<f64>) -> Value {
    let n = |k: &str| usage[k].as_u64().unwrap_or(0);
    let (i, o, w, r) = (n("input_tokens"), n("output_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"));
    let mut m = json!({
        "prompt_tokens": i + w + r,
        "completion_tokens": o,
        "cached_tokens": r,
        "extra": {"input_tokens": i, "cache_creation_input_tokens": w, "cache_read_input_tokens": r},
    });
    if let Some(c) = cost {
        m["cost_usd"] = json!(c);
    }
    m
}

fn uuid4() -> String {
    let mut b = [0u8; 16];
    let random = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b));
    if random.is_err() {
        // No /dev/urandom: derive from the clock and pid; uniqueness is all that matters here.
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        b[..8].copy_from_slice(&(t as u64).to_le_bytes());
        b[8..12].copy_from_slice(&std::process::id().to_le_bytes());
        b[12..].copy_from_slice(&((t >> 64) as u32).to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Current UTC time as ISO 8601 with milliseconds, e.g. 2026-12-11T05:06:36.123Z.
pub fn now_iso8601() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60,
        d.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn iso8601_shape() {
        let s = super::now_iso8601();
        assert_eq!(s.len(), 24, "{s}");
        assert!(s.starts_with("20") && s.ends_with('Z'), "{s}");
    }

    #[test]
    fn uuid_shape() {
        let u = super::uuid4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }
}
