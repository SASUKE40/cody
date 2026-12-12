//! Agent workflow phases and usage accounting. Python program staging runs
//! independently inside the worker and never advances a workflow phase.
use crate::{Price, Totals};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Inspect,
    Implement,
    Verify,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Implement => "implement",
            Self::Verify => "verify",
        }
    }

    pub fn restore(name: &str) -> Result<Self, String> {
        match name {
            "inspect" => Ok(Self::Inspect),
            "implement" => Ok(Self::Implement),
            "verify" => Ok(Self::Verify),
            _ => Err("invalid session stage".into()),
        }
    }

    pub fn instruction(self) -> &'static str {
        match self {
            Self::Inspect => {
                "Inspection stage. Examine the relevant evidence without making changes. End with brief findings and a proposed approach for the next stage."
            }
            Self::Implement => {
                "Implementation stage. Use the findings and existing Python state to do the requested work. End with a short handoff describing changes and checks still needed."
            }
            Self::Verify => {
                "Verification stage. Check the result against the task, run relevant checks where possible and give the final answer. Report any unresolved issues."
            }
        }
    }

    pub fn next(self, readonly: bool) -> Option<Self> {
        match self {
            Self::Inspect if !readonly => Some(Self::Implement),
            Self::Inspect | Self::Implement => Some(Self::Verify),
            Self::Verify => None,
        }
    }
}

struct Record {
    stage: Stage,
    first_turn: u64,
    started: Instant,
    elapsed: Option<Duration>,
    usage: Totals,
    turns: u64,
}

#[derive(Default)]
pub struct Run {
    pub total: Totals,
    records: Vec<Record>,
    pub computations: Vec<Value>,
}

impl Run {
    // Count a visit only when its first request actually starts. A limit can
    // stop the loop between a handoff and the next request.
    pub fn begin_turn(&mut self, stage: Stage, turn: u64) -> bool {
        if let Some(last) = self.records.last_mut()
            && last.elapsed.is_none()
            && last.stage == stage
        {
            last.turns += 1;
            return false;
        }
        self.records.push(Record {
            stage,
            first_turn: turn,
            started: Instant::now(),
            elapsed: None,
            usage: Totals::default(),
            turns: 1,
        });
        true
    }

    pub fn end_stage(&mut self, priced: bool) {
        if let Some(last) = self.records.last_mut()
            && last.elapsed.is_none()
        {
            let elapsed = last.started.elapsed();
            last.elapsed = Some(elapsed);
            let u = &last.usage;
            let cost = if priced { format!(" · ${:.6}", u.cost) } else { String::new() };
            eprintln!(
                "[cody] {} · {:.2}s · {} in · {} out{cost}",
                last.stage.name(),
                elapsed.as_secs_f64(),
                u.input + u.cache_read + u.cache_write,
                u.output
            );
        }
    }

    pub fn add(&mut self, usage: &Value, price: Option<Price>) -> Option<f64> {
        if let Some(last) = self.records.last_mut() {
            last.usage.add(usage, price);
        }
        self.total.add(usage, price)
    }

    pub fn checkpoint(&self, atif: &mut crate::atif::Trajectory, priced: bool, turn: u64) {
        let mut extra = json!({"turns":turn});
        self.include_stages(&mut extra, priced);
        atif.set_totals(&self.total.atif(priced), extra);
        atif.save();
    }

    pub fn include_stages(&self, extra: &mut Value, priced: bool) {
        if !self.computations.is_empty() {
            extra["computations"] = json!(self.computations);
        }
        if !self.records.is_empty() {
            extra["stages"] = self
                .records
                .iter()
                .map(|r| {
                    let u = &r.usage;
                    json!({
                        "stage": r.stage.name(),
                        "first_turn": r.first_turn,
                        "turns": r.turns,
                        "elapsed_secs": r.elapsed.unwrap_or_else(|| r.started.elapsed()).as_secs_f64(),
                        "input_tokens": u.input,
                        "cache_read_input_tokens": u.cache_read,
                        "cache_creation_input_tokens": u.cache_write,
                        "output_tokens": u.output,
                        "cost_usd": priced.then_some(u.cost),
                    })
                })
                .collect();
        }
    }
}
