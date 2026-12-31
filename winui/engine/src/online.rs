use anyhow::{Context, Result, bail, ensure};
use rusty_network_engine::{
    UpdateSignal,
    checks::{self, Checks, Count, Phase, Stage, Stats, Trial, ms},
    diagnosis::{self, Tone},
    monitor::{Session, now},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fmt::Write,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    ReviewChecks { rounds: u8 },
    RunChecks { review: u64, confirmed: bool },
    StopChecks,
    CheckStatus,
}

#[derive(Default)]
pub struct Online {
    signal: UpdateSignal,
    checks: Checks,
    sequence: u64,
    pending: Option<(u64, Count, Instant)>,
    notice: Option<&'static str>,
}

fn trial_view(trial: &Trial, stage: Stage) -> Value {
    let (title, detail) = trial.diagnosis();
    let phases = Phase::ALL.map(|phase| {
        let measurement = trial.get(phase);
        let missing = match stage {
            Stage::Testing(active) if active == phase => "Running…",
            Stage::Cancelled | Stage::Complete => "Not run",
            _ => "Waiting",
        };
        json!({
            "name":phase.label(),
            "outcome":measurement.map_or_else(|| missing.to_owned(), |m| m.outcome.label()),
            "time":measurement.map(|m| m.time()),
            "success":measurement.map(|m| m.outcome.success())
        })
    });
    json!({
        "time":trial.stamp.format("%b %d · %H:%M:%S").to_string(),
        "title":title, "detail":detail, "phases":phases,
        "ms":trial.secure_time().map(|duration| duration.as_secs_f64()*1000.)
    })
}

fn stats_text(trials: &[Trial]) -> String {
    let stats = Stats::from_trials(trials);
    let time = |value: Option<Duration>| value.map(ms).unwrap_or_else(|| "—".to_owned());
    format!(
        "HTTPS replies: {}/{} started   ·   Median {}   ·   Jitter {}",
        stats.connected,
        trials.len(),
        time(stats.median),
        time(stats.jitter)
    )
}

impl Online {
    pub fn poll(&mut self) {
        if self.signal.changed()
            && let Some(notice) = self.checks.poll()
        {
            self.notice = Some(notice);
        }
    }

    pub fn handle(&mut self, request: &Value, session: Option<&Session>) -> Result<Value> {
        match serde_json::from_value(request.clone())? {
            Command::ReviewChecks { rounds } => {
                self.pending = None;
                ensure!(
                    !self.checks.running(),
                    "Finish or stop the current checks first."
                );
                let count = match rounds {
                    1 => Count::Once,
                    3 => Count::Three,
                    5 => Count::Five,
                    _ => bail!("Choose one, three or five rounds."),
                };
                self.sequence += 1;
                self.pending = Some((self.sequence, count, Instant::now()));
                return Ok(json!({
                    "reviewId":self.sequence, "rounds":rounds, "budget":count.budget(),
                    "http":checks::HTTP_URL, "https":checks::HTTPS_URL
                }));
            }
            Command::RunChecks { review, confirmed } => {
                let (id, count, created) =
                    self.pending.take().context("Review the requests first.")?;
                ensure!(
                    confirmed && review == id && created.elapsed() < Duration::from_secs(120),
                    "Review and approve this exact batch again."
                );
                self.notice = None;
                self.checks.start(&self.signal, count)?;
            }
            Command::StopChecks => {
                self.pending = None;
                self.checks.cancel();
            }
            Command::CheckStatus => {}
        }
        let notice = self.checks.poll().or(self.notice.take());
        let batch = self.checks.latest.as_ref();
        let expires = batch
            .filter(|b| b.stage == Stage::Complete)
            .and_then(|b| b.trials.last())
            .and_then(|trial| now().signed_duration_since(trial.stamp).to_std().ok())
            .and_then(|age| Duration::from_secs(120).checked_sub(age))
            .map(|remaining| remaining.as_millis() + 150);
        Ok(json!({
            "running":self.checks.running(), "stopping":self.checks.stopping(),
            "notice":notice, "progress":batch.map(|b| b.progress()),
            "stats":batch.map(|b| stats_text(&b.trials)),
            "trials":batch.map(|b| b.trials.iter().map(|trial|trial_view(trial,b.stage)).collect::<Vec<_>>()).unwrap_or_default(),
            "history":self.checks.history.iter().rev().map(|trial|trial_view(trial,Stage::Complete)).collect::<Vec<_>>(),
            "expiresInMs":expires,
            "assessment":self.assessment(session)
        }))
    }

    pub fn assessment(&self, session: Option<&Session>) -> Value {
        let result = diagnosis::assess(session, &self.checks, now(), Instant::now());
        let tone = match result.tone {
            Tone::Positive => "positive",
            Tone::Caution => "caution",
            Tone::Offline => "offline",
            Tone::Unknown => "unknown",
        };
        json!({
            "title":result.title, "tone":tone, "windows":result.windows,
            "evidence":result.check, "next":result.next, "notes":result.notes
        })
    }

    pub fn append_report(&self, text: &mut String, session: Option<&Session>) {
        let result = diagnosis::assess(session, &self.checks, now(), Instant::now());
        writeln!(
            text,
            "\nDiagnosis at capture · {}\n{}\n{}\n{}\nNext: {}",
            diagnosis::SCOPE,
            result.title,
            result.windows,
            result.check,
            result.next
        )
        .unwrap();
        for note in result.notes {
            writeln!(text, "- {note}").unwrap();
        }
        text.push_str("\nApproved online checks · session history\n");
        if self.checks.running() {
            text.push_str("The current batch is still running and is excluded.\n");
        } else if let Some(batch) = &self.checks.latest {
            writeln!(
                text,
                "Latest: {} · {}",
                batch.progress(),
                stats_text(&batch.trials)
            )
            .unwrap();
        }
        if self.checks.history.is_empty() {
            text.push_str("No completed or cancelled checks.\n");
        } else {
            text.push_str("Oldest first. DNS is the system lookup. HTTP checks the expected Windows test text. HTTPS independently verifies a secure response.\nJitter uses adjacent successful HTTPS timings only.\n");
        }
        for trial in &self.checks.history {
            writeln!(text, "{} · {}", trial.stamp, trial.diagnosis().0).unwrap();
            for phase in Phase::ALL {
                if let Some(m) = trial.get(phase) {
                    writeln!(
                        text,
                        "  {}: {} · {}",
                        phase.label(),
                        m.outcome.label(),
                        m.time()
                    )
                    .unwrap();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_network_engine::checks::{Batch, Measurement, Outcome};

    #[test]
    fn fixed_reviews_are_offline_and_a_cancelled_or_superseded_review_cannot_run() {
        let mut engine = Online::default();
        for bad in [
            json!({"op":"review_checks","rounds":2}),
            json!({"op":"review_checks","rounds":1,"host":"example.invalid"}),
        ] {
            assert!(engine.handle(&bad, None).is_err());
        }
        let first = engine
            .handle(&json!({"op":"review_checks","rounds":1}), None)
            .unwrap();
        let second = engine
            .handle(&json!({"op":"review_checks","rounds":5}), None)
            .unwrap();
        assert_eq!(second["budget"], 83);
        let start = |id: &Value| json!({"op":"run_checks", "confirmed":true, "review":id});
        assert!(engine.handle(&start(&first["reviewId"]), None).is_err());
        let third = engine
            .handle(&json!({"op":"review_checks","rounds":3}), None)
            .unwrap();
        engine.handle(&json!({"op":"stop_checks"}), None).unwrap();
        assert!(engine.handle(&start(&third["reviewId"]), None).is_err());
        assert!(!engine.checks.running());
    }

    #[test]
    fn a_cancelled_batch_keeps_history_but_does_not_claim_a_live_result() {
        let mut engine = Online::default();
        let trial = Trial {
            stamp: now(),
            phases: [Outcome::Resolved, Outcome::Expected, Outcome::Secure(200)].map(|outcome| {
                Some(Measurement {
                    outcome,
                    elapsed: Duration::from_millis(25),
                })
            }),
        };
        engine.checks.history.push_back(trial.clone());
        engine.checks.latest = Some(Batch {
            count: Count::Three,
            trials: vec![trial],
            stage: Stage::Cancelled,
            step_start: tokio::time::Instant::now(),
        });
        let state = engine.handle(&json!({"op":"check_status"}), None).unwrap();
        assert_eq!(state["history"][0]["ms"], 25.);
        assert!(
            state["assessment"]["evidence"]
                .as_str()
                .unwrap()
                .contains("cancelled")
        );
        assert_eq!(state["assessment"]["tone"], "unknown");
        assert_eq!(state["expiresInMs"], Value::Null);
    }

    #[test]
    fn pending_phases_and_stopped_history_have_distinct_labels() {
        let trial = Trial {
            stamp: now(),
            phases: [None; 3],
        };
        let running = trial_view(&trial, Stage::Testing(Phase::Dns));
        assert_eq!(running["phases"][0]["outcome"], "Running…");
        assert_eq!(running["phases"][1]["outcome"], "Waiting");
        let history = trial_view(&trial, Stage::Cancelled);
        assert_eq!(history["phases"][0]["outcome"], "Not run");
        assert_eq!(history["ms"], Value::Null);
    }
}
