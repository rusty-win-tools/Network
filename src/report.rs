use crate::{
    checks::{Checks, Phase, Stats, ms},
    diagnosis,
    monitor::{Kind, Session, Stamp, now, rate, span},
};
use pulse_ui::egui::Context;
use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Write as _},
    path::Path,
    sync::mpsc,
    thread,
    time::Instant,
};

#[derive(Default)]
pub struct Preview {
    pub text: String,
    pub detailed: bool,
}

fn timestamp(stamp: Stamp) -> String {
    stamp.format("%Y-%m-%d %H:%M:%S %:z").to_string()
}

pub fn address_list(values: &[String], detailed: bool) -> String {
    if values.is_empty() {
        "None listed".into()
    } else if detailed {
        values.join(", ")
    } else {
        format!("{} configured", values.len())
    }
}

impl Preview {
    pub fn capture(session: Option<&Session>, checks: &Checks, detailed: bool) -> Self {
        let stamp = now();
        let diagnosis = diagnosis::assess(session, checks, stamp, Instant::now());
        let mut text = format!(
            "Rusty Network {}  |  {}\n",
            env!("CARGO_PKG_VERSION"),
            timestamp(stamp)
        );
        text.push_str(if detailed {
            "PRIVATE: includes adapter names, descriptions and IP configuration.\n"
        } else {
            "Redacted: adapter names, identifiers and addresses omitted.\n"
        });
        writeln!(
            text,
            "\nCONNECTION DIAGNOSIS  |  At capture\n{}\n{}\n{}\n{}\nNext: {}",
            diagnosis::SCOPE,
            diagnosis.title,
            diagnosis.windows,
            diagnosis.check,
            diagnosis.next
        )
        .unwrap();
        for note in diagnosis.notes {
            writeln!(text, "- {note}").unwrap();
        }
        if let Some(session) = session {
            append_local(&mut text, session, detailed);
        } else {
            text.push_str("\nNo local Windows sample available.\n");
        }

        text.push_str("\nONLINE CHECKS  |  Session history, oldest first\n");
        if checks.running() {
            text.push_str("An in-progress batch is not included.\n");
        } else if let Some(batch) = &checks.latest {
            let stats = Stats::from_trials(&batch.trials);
            let optional = |v: Option<_>| v.map(ms).unwrap_or_else(|| "n/a".into());
            writeln!(
                text,
                "Last batch: {}. HTTPS responses: {}/{} started. Median {}. Jitter {}.",
                batch.progress(),
                stats.connected,
                batch.trials.len(),
                optional(stats.median),
                optional(stats.jitter)
            )
            .unwrap();
        }
        if checks.history.is_empty() {
            text.push_str("No completed or cancelled checks.\n");
        } else {
            text.push_str("DNS = system resolver; HTTP = Windows test; HTTPS = independent verified request.\n");
            text.push_str(
                "Jitter = mean absolute change between adjacent successful HTTPS timings.\n",
            );
            for trial in &checks.history {
                writeln!(
                    text,
                    "{}  |  {}",
                    timestamp(trial.stamp),
                    trial.diagnosis().0
                )
                .unwrap();
                for phase in Phase::ALL {
                    if let Some(m) = trial.get(phase) {
                        writeln!(
                            text,
                            "  {}: {}  ({})",
                            phase.label(),
                            m.outcome.label(),
                            m.time()
                        )
                        .unwrap();
                    }
                }
            }
        }
        Self { text, detailed }
    }
}

fn append_local(text: &mut String, session: &Session, detailed: bool) {
    writeln!(
        text,
        "\nWINDOWS  |  Sample {}  |  Since {}",
        timestamp(session.stamp),
        timestamp(session.since)
    )
    .unwrap();
    writeln!(text, "Network List Manager / NCSI: {}", session.summary()).unwrap();
    if let Some(status) = session.status {
        writeln!(
            text,
            "IPv4: {}  |  IPv6: {}",
            status.v4.label(),
            status.v6.label()
        )
        .unwrap();
    }
    text.push_str("\nADAPTERS  |  Receive / send; cumulative counters reported by Windows\n");
    if session.interfaces().is_empty() {
        text.push_str(if session.tracks.is_some() {
            "No non-loopback adapters.\n"
        } else {
            "Adapter data unavailable.\n"
        });
    }
    for (index, track) in session.interfaces().iter().enumerate() {
        let a = &track.adapter;
        writeln!(
            text,
            "Adapter {}: {}  |  {}",
            index + 1,
            a.medium(),
            a.link.label()
        )
        .unwrap();
        if detailed {
            writeln!(text, "  Name: {}  |  {}", a.name, a.description).unwrap();
        }
        if a.up() {
            writeln!(text, "  Link: {}  |  MTU: {}", a.speed.link(), a.mtu).unwrap();
        }
        if a.kind == Kind::Wifi {
            writeln!(text, "  Signal: {}", a.signal.label()).unwrap();
        }
        if let Some(r) = track.rate() {
            writeln!(text, "  At sample: {} / {}", rate(r.rx), rate(r.tx)).unwrap();
        }
        writeln!(
            text,
            "  Bytes: {} / {}  |  Errors: {} / {}  |  Discards: {} / {}",
            a.bytes.rx, a.bytes.tx, a.errors.rx, a.errors.tx, a.discards.rx, a.discards.tx
        )
        .unwrap();
        if let Some(ip) = &a.addresses {
            for (name, values) in [
                ("Local", &ip.local),
                ("Gateways", &ip.gateways),
                ("DNS", &ip.dns),
            ] {
                writeln!(text, "  {name}: {}", address_list(values, detailed)).unwrap();
            }
        } else {
            text.push_str("  IP configuration unavailable.\n");
        }
    }
    text.push_str(
        "\nWINDOWS INTERNET LOSS  |  Observed periods only; may include blocked checks\n",
    );
    if session.outages.is_empty() {
        text.push_str("None observed.\n");
    }
    for outage in &session.outages {
        writeln!(
            text,
            "{}  |  {}  |  {}  |  {}",
            timestamp(outage.start),
            outage.initial.label(),
            span(outage.duration),
            outage.end.label()
        )
        .unwrap();
    }
}

pub fn save_as(ctx: &Context, text: String) -> io::Result<mpsc::Receiver<&'static str>> {
    let (send, receive) = mpsc::channel();
    let ctx = ctx.clone();
    thread::Builder::new()
        .name("Save network report".into())
        .spawn(move || {
            let path = rfd::FileDialog::new()
                .set_title("Save network report to a new file")
                .add_filter("Plain text", &["txt"])
                .set_file_name(format!(
                    "Rusty Network {}.txt",
                    now().format("%Y%m%d-%H%M%S")
                ))
                .save_file();
            let result = match path {
                None => "Save cancelled",
                Some(path) => match write_new(&path, &text) {
                    Ok(()) => "Report saved",
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        "No file replaced. Choose a new name."
                    }
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => "Choose a new .txt file.",
                    Err(_) => {
                        "Could not finish saving. Check the folder, permissions and free space."
                    }
                },
            };
            let _ = send.send(result);
            ctx.request_repaint();
        })?;
    Ok(receive)
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        || path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(':'))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::create_new(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, process};

    #[test]
    fn saving_does_not_replace_an_existing_report() {
        let path = PathBuf::from(format!(".network-fixture-{}.txt", process::id()));
        write_new(&path, "first: synthetic").unwrap();
        let result = write_new(&path, "second");
        let actual = fs::read_to_string(&path);
        fs::remove_file(path).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(actual.unwrap(), "first: synthetic");
    }
}
