use crate::{
    checks::{Checks, Outcome, Stage},
    monitor::{Link, Reach, Session, Stamp, Status},
};
use std::time::{Duration, Instant};

pub const SCOPE: &str = "For this PC, not a specific adapter. Online checks require your approval.";
const RECENT: Duration = Duration::from_secs(120);

#[derive(Debug, PartialEq, Eq)]
pub enum Tone {
    Positive,
    Caution,
    Offline,
    Unknown,
}

pub struct Diagnosis {
    pub tone: Tone,
    pub title: &'static str,
    pub windows: String,
    pub check: String,
    pub next: &'static str,
    pub notes: Vec<&'static str>,
}

#[derive(Clone, Copy)]
struct Round {
    stamp: Stamp,
    dns: Outcome,
    http: Outcome,
    https: Outcome,
}

fn latest(
    checks: &Checks,
    session: Option<&Session>,
    stamp: Stamp,
    at: Instant,
) -> Result<Round, &'static str> {
    const INCOMPLETE: &str = "The last check was incomplete. No results from it were used.";
    if checks.running() {
        return Err("Checks are still in progress. Waiting for all rounds to finish.");
    }
    let Some(batch) = &checks.latest else {
        return Err("No completed online check is available.");
    };
    match batch.stage {
        Stage::Cancelled => return Err("The last check was cancelled. Its results weren't used."),
        Stage::Testing(_) | Stage::Waiting => return Err(INCOMPLETE),
        Stage::Complete => {}
    }
    if batch.trials.len() != batch.count.rounds() {
        return Err(INCOMPLETE);
    }
    let mut last = None;
    for trial in &batch.trials {
        let [Some(dns), Some(http), Some(https)] = trial.phases.map(|p| p.map(|m| m.outcome))
        else {
            return Err(INCOMPLETE);
        };
        // HTTP is intentionally skipped after a failed lookup. HTTPS is independent.
        use Outcome::*;
        if !matches!(
            (dns, http),
            (LookupFailed | Timeout, Skipped)
                | (
                    Resolved,
                    Expected
                        | Changed
                        | Status(_)
                        | BodyError
                        | Timeout
                        | TransportError
                        | ClientError
                )
        ) || !matches!(https, Secure(_) | Timeout | TransportError | ClientError)
        {
            return Err(INCOMPLETE);
        }
        last = Some(Round {
            stamp: trial.stamp,
            dns,
            http,
            https,
        });
    }
    let round = last.ok_or(INCOMPLETE)?;
    // The wall clock dates the round; the final phase's monotonic start also bounds its age.
    if !stamp
        .signed_duration_since(round.stamp)
        .to_std()
        .is_ok_and(|age| age <= RECENT)
        || !at
            .checked_duration_since(batch.step_start.into_std())
            .is_some_and(|age| age <= RECENT)
    {
        return Err("The last check is over two minutes old or the clock changed. It wasn't used.");
    }
    if session.is_some_and(|s| round.stamp < s.stable_since) {
        return Err("Windows readings changed or paused since the last check. It wasn't used.");
    }
    Ok(round)
}

impl Round {
    fn evidence(self) -> String {
        use Outcome::*;
        let web = match self.http {
            Skipped if self.dns == Timeout => {
                "Name lookup (DNS) timed out; HTTP was skipped.".into()
            }
            Skipped => "Name lookup (DNS) failed; HTTP was skipped.".into(),
            Expected => "The HTTP test matched.".into(),
            Changed => "The HTTP test returned different text.".into(),
            Status(511) => "The HTTP test asked for sign-in (511).".into(),
            Status(code @ 300..=399) => format!("HTTP returned {code}; no redirect was followed."),
            Status(code) => format!("The HTTP test returned {code} instead of 200."),
            ClientError => "The app couldn't start the HTTP test.".into(),
            Timeout => "The HTTP test timed out.".into(),
            BodyError => "The HTTP reply was incomplete.".into(),
            _ => "The HTTP request failed.".into(),
        };
        let secure = match self.https {
            Secure(code @ 400..) => {
                format!("The secure site replied with an error (HTTPS {code}).")
            }
            Secure(code) => format!("The secure site replied (HTTPS {code})."),
            ClientError => "The app couldn't start the secure test (HTTPS).".into(),
            Timeout => "The secure test (HTTPS) timed out.".into(),
            _ => "No secure reply was received (HTTPS).".into(),
        };
        format!(
            "Last round at {}: {web} {secure}",
            self.stamp.format("%H:%M:%S")
        )
    }
}

enum Links {
    Connected,
    Down,
    Unknown,
}

fn windows(session: &Session) -> (Links, String) {
    let status = session.status.map_or_else(
        || "Windows internet status unavailable".to_owned(),
        |s| {
            format!(
                "Windows (NCSI) · IPv4: {} · IPv6: {}",
                s.v4.label(),
                s.v6.label()
            )
        },
    );
    let Some(rows) = &session.tracks else {
        return (
            Links::Unknown,
            format!("{status} · Adapter data unavailable; press F5 to retry"),
        );
    };
    if rows.is_empty() {
        return (
            Links::Down,
            format!("{status} · No network adapters listed"),
        );
    }
    let connected = rows.iter().filter(|t| t.adapter.up()).count();
    let links = if connected > 0 {
        Links::Connected
    } else if rows.iter().all(|t| {
        matches!(
            t.adapter.link,
            Link::Down | Link::Disabled | Link::Absent | Link::LowerDown
        )
    }) {
        Links::Down
    } else {
        return (
            Links::Unknown,
            format!("{status} · No adapter confirmed connected"),
        );
    };
    (
        links,
        format!(
            "{status} · Adapters connected: {connected} of {}",
            rows.len()
        ),
    )
}

fn advice(
    reach: Option<Reach>,
    links: Links,
    round: Option<Round>,
) -> (Tone, &'static str, &'static str) {
    use Outcome::*;
    use Tone::*;
    let disconnected = reach == Some(Reach::Disconnected);
    let down = matches!(links, Links::Down);
    let connected = matches!(links, Links::Connected);
    let reply = round.is_some_and(|r| {
        matches!(r.https, Secure(_)) || matches!(r.http, Expected | Changed | Status(_) | BodyError)
    });
    if !reply && (down || disconnected && !connected) {
        let (tone, title) = match reach {
            Some(Reach::Disconnected) => (Offline, "This PC appears to be offline"),
            Some(_) => (Caution, "Windows and the adapter readings disagree"),
            None => (Unknown, "No active connection reported"),
        };
        return (
            tone,
            title,
            "Check Wi-Fi, airplane mode or the Ethernet cable. Press F5 after reconnecting.",
        );
    }
    if let Some(r) = round {
        let secure = matches!(r.https, Secure(_));
        if matches!(r.http, Changed | Status(300..=399 | 511)) {
            return (
                Caution,
                "This network may need sign-in",
                "Look for a Windows sign-in prompt on a network you trust. A filter can also change the test page.",
            );
        }
        if r.http == ClientError || r.https == ClientError {
            return (
                Unknown,
                "The app couldn't run part of the check",
                "Press F5 for Windows status or review the check to retry. This app error doesn't mean you're offline.",
            );
        }
        if r.dns != Resolved {
            return if secure {
                (
                    Caution,
                    "One name lookup failed, but a secure site answered",
                    "The test name may be filtered. If other sites also fail, ask the network owner about name lookup (DNS).",
                )
            } else {
                (
                    Caution,
                    "The test site couldn't be found",
                    "Check your connection first. If other sites won't open, ask about name lookup (DNS) and VPN requirements.",
                )
            };
        }
        if !secure {
            let title = if reach == Some(Reach::Internet) {
                "Windows reports internet, but the secure test failed"
            } else {
                "The secure test couldn't confirm access"
            };
            return (
                Caution,
                title,
                "Try your usual app and check the PC clock. A blocked test site or a required proxy can cause this without an outage.",
            );
        }
        if r.http != Expected {
            return (
                Caution,
                "A secure site answered, but the plain web test failed",
                "Try your usual app. The test site may have a problem, or this network may block plain HTTP.",
            );
        }
        if down || reach.is_some_and(|r| r != Reach::Internet) {
            return (
                Caution,
                if down {
                    "A secure site answered, but no adapter shows a connection"
                } else {
                    "A secure site answered despite the Windows reading"
                },
                "Try your usual app and press F5. Windows may be catching up, or its own test may be blocked.",
            );
        }
        if matches!(r.https, Secure(400..)) {
            return (
                Caution,
                "The secure site answered with an error",
                "Try your usual app. A secure reply shows a connection, not that the site is working normally.",
            );
        }
        return (
            Positive,
            "The test sites responded",
            "If one app still fails, check that service or ask whether it needs a VPN or proxy.",
        );
    }
    match reach {
        None => (
            Unknown,
            "Internet access is unknown",
            "Press F5 to refresh Windows or check the network icon next to the clock. A missing reading isn't an outage.",
        ),
        Some(Reach::Internet) => (
            Positive,
            "Windows reports internet access",
            "If one app fails, check that service or ask whether it needs a VPN or proxy.",
        ),
        Some(Reach::Disconnected) => (
            Caution,
            "An adapter is connected, but Windows reports no connection",
            "Press F5 to refresh Windows. Check that you're connected to the intended network.",
        ),
        Some(_) => (
            Caution,
            "Windows hasn't confirmed internet access",
            "Look for a network sign-in prompt. If other devices also have trouble, check the router or ask the network owner.",
        ),
    }
}

pub fn assess(session: Option<&Session>, checks: &Checks, stamp: Stamp, at: Instant) -> Diagnosis {
    let fresh = session.filter(|s| s.fresh_at(at));
    let (links, windows) = match fresh {
        Some(s) => windows(s),
        None if session.is_some() => (
            Links::Unknown,
            "Windows readings are stale. The last sample below isn't used here. Press F5 to refresh.".into(),
        ),
        None => (Links::Unknown, "No Windows reading available.".into()),
    };
    let round = latest(checks, session, stamp, at);
    let reach = fresh.and_then(|s| s.status.map(Status::overall));
    let (tone, title, next) = advice(reach, links, round.ok());
    Diagnosis {
        tone,
        title,
        windows,
        check: round.map_or_else(str::to_owned, Round::evidence),
        next,
        notes: fresh.map_or_else(Vec::new, Session::guidance),
    }
}
