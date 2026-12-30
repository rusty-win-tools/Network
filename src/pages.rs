use crate::{
    ADAPTERS, CHECKS, HISTORY, REPORT, charts,
    checks::{Batch, Checks, Count, HTTP_URL, HTTPS_URL, LIMIT, Phase, Stage, Stats, Trial, ms},
    diagnosis::{self, Tone},
    monitor::{Adapter, Kind, OUTAGE_LIMIT, Session, Signal, Track, now, rate, span},
    report::{Preview, address_list},
};
use pulse_ui::{
    self as kit, Palette, bold,
    egui::{
        self, Align, CollapsingHeader, ComboBox, Grid, Label, Layout, RichText, ScrollArea, Ui,
    },
    panel, section, small,
};
use std::time::Instant;

pub fn overview(
    ui: &mut Ui,
    t: Palette,
    session: Option<&Session>,
    checks: &Checks,
    selected: &mut Option<u64>,
) -> Option<usize> {
    let mut next = None;
    let at = Instant::now();
    let diagnosis = diagnosis::assess(session, checks, now(), at);
    panel(ui, t, |ui| {
        ui.spacing_mut().item_spacing.y = 6.;
        ui.horizontal_wrapped(|ui| {
            kit::badge(ui, t, "Connection diagnosis");
            ui.add(Label::new(small(t, diagnosis::SCOPE)).wrap());
        });
        let color = match diagnosis.tone {
            Tone::Positive => t.series[0],
            Tone::Caution => t.warning,
            Tone::Offline => t.danger,
            Tone::Unknown => t.ink,
        };
        ui.add(Label::new(RichText::new(diagnosis.title).font(bold(23.)).color(color)).wrap());
        ui.add(Label::new(diagnosis.windows).wrap());
        ui.add(Label::new(diagnosis.check).wrap());
        ui.separator();
        ui.add(
            Label::new(RichText::new(format!("Next: {}", diagnosis.next)).font(bold(kit::BODY)))
                .wrap(),
        );
        for note in diagnosis.notes {
            ui.add(Label::new(note).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("View checks")
                .on_hover_text("View results without starting a request  (Ctrl+3)")
                .clicked()
            {
                next = Some(CHECKS);
            }
            let history = session.map_or_else(
                || "History".into(),
                |s| format!("Outages · {}", s.outages.len()),
            );
            if ui
                .button(history)
                .on_hover_text("History  (Ctrl+4)")
                .clicked()
            {
                next = Some(HISTORY);
            }
            if ui
                .button("Preview report")
                .on_hover_text("Freeze a redacted preview  (Ctrl+5)")
                .clicked()
            {
                next = Some(REPORT);
            }
        });
    });

    let Some(session) = session else {
        return next;
    };
    if let Some(current) = session.selected(*selected) {
        panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(section(if session.fresh_at(at) {
                    "Live traffic"
                } else {
                    "Last traffic sample"
                }));
                let width = (ui.available_width() - 126.).min(420.);
                let label = if selected.is_none() {
                    format!("Auto · {}", current.adapter.name)
                } else {
                    current.adapter.name.clone()
                };
                ComboBox::from_id_salt("traffic adapter")
                    .width(width)
                    .truncate()
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        ui.set_max_width(width);
                        ui.selectable_value(
                            selected,
                            None,
                            "Automatic · prefer a connected gateway",
                        );
                        for track in session.interfaces() {
                            let a = &track.adapter;
                            ui.selectable_value(
                                selected,
                                Some(a.id),
                                format!("{} · {}", a.name, a.link.label()),
                            );
                        }
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Details").clicked() {
                        next = Some(ADAPTERS);
                    }
                });
            });
            charts::traffic(ui, t, current);
            let a = &current.adapter;
            ui.horizontal_wrapped(|ui| {
                ui.label(small(t, format!("{} · {}", a.medium(), a.link.label())));
                if a.up() {
                    ui.label(small(t, format!("Link Rx / Tx: {}", a.speed.link())));
                    if a.kind == Kind::Wifi {
                        ui.label(small(t, format!("Signal: {}", a.signal.label())));
                    }
                }
            });
        });
    } else {
        no_adapters(ui, t, session);
    }
    next
}

fn no_adapters(ui: &mut Ui, t: Palette, session: &Session) {
    let message = if session.tracks.is_some() {
        "Windows lists no non-loopback interfaces. Check your device or reconnect an adapter."
    } else {
        "Windows did not provide interface counters. Press F5 to retry."
    };
    kit::empty(ui, t, "\u{e968}", "No adapter data", message);
}

pub fn adapters(
    ui: &mut Ui,
    t: Palette,
    session: &Session,
    selected: &mut Option<u64>,
    show_ips: &mut bool,
) {
    let rows = session.interfaces();
    let Some(current) = session.selected(*selected) else {
        no_adapters(ui, t, session);
        return;
    };
    let last_selection = *selected;
    panel(ui, t, |ui| {
        ui.horizontal(|ui| {
            let connected = rows.iter().filter(|r| r.adapter.up()).count();
            ui.label(section(format!("{connected} of {} connected", rows.len())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.selectable_value(selected, None, "Automatic");
            });
        });
        ui.label(small(t, "Select an adapter to inspect it. Automatic favors an active gateway, then hardware. This does not select a route."));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            adapter_row(ui, t, None, false);
            ScrollArea::vertical()
                .id_salt("adapter list")
                .max_height(190.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for track in rows {
                        let a = &track.adapter;
                        let response = adapter_row(ui, t, Some(track), a.id == current.adapter.id);
                        if response
                            .on_hover_text(format!(
                                "{} · {} · {}",
                                a.name,
                                a.medium(),
                                a.link.label()
                            ))
                            .clicked()
                        {
                            *selected = Some(a.id);
                        }
                    }
                });
        });
    });
    if *selected != last_selection {
        *show_ips = false;
    }
    if let Some(track) = session.selected(*selected) {
        let a = &track.adapter;
        panel(ui, t, |ui| {
            ui.add(Label::new(section(&a.name)).wrap());
            if !a.description.is_empty() {
                ui.label(small(t, &a.description));
            }
            ui.horizontal_wrapped(|ui| {
                kit::badge(ui, t, &a.medium());
                ui.label(a.link.label());
                if a.up() {
                    ui.label(format!("Link Rx / Tx: {}", a.speed.link()));
                    ui.label(small(t, format!("MTU {} B", a.mtu)));
                }
            });
            if a.kind == Kind::Wifi && a.up() {
                signal(ui, t, a);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(section("IP configuration"));
                ui.checkbox(show_ips, "Show addresses");
            });
            if let Some(ip) = &a.addresses {
                for (label, values) in [
                    ("Local / prefix", &ip.local),
                    ("Gateways", &ip.gateways),
                    ("DNS servers", &ip.dns),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized([132., 22.], Label::new(small(t, label)).halign(Align::Min));
                        ui.add(
                            Label::new(address_list(values, *show_ips))
                                .selectable(true)
                                .wrap(),
                        );
                    });
                }
            } else {
                ui.label(small(
                    t,
                    "No configuration returned by Windows. Press F5 to retry.",
                ));
            }
            ui.label(small(t, "Configured values, not reachability tests. VPNs and policy can change the route or resolver."));
        });
        panel(ui, t, |ui| {
            ui.label(section("Windows counters · receive / send"));
            ui.columns(3, |cols| {
                let bytes = format!("{} / {}", kit::bytes(a.bytes.rx), kit::bytes(a.bytes.tx));
                let errors = format!("{} / {}", a.errors.rx, a.errors.tx);
                let discards = format!("{} / {}", a.discards.rx, a.discards.tx);
                for (value, name, index) in [
                    (&bytes, "Traffic", 0),
                    (&errors, "Errors", 1),
                    (&discards, "Discards", 2),
                ] {
                    cols[index].label(small(t, name));
                    cols[index].label(value);
                }
            });
            ui.label(small(t, "Cumulative since the driver's last reset, not just this session. See Overview for the live plot."));
        });
    }
}

fn adapter_row(ui: &mut Ui, t: Palette, track: Option<&Track>, selected: bool) -> egui::Response {
    let (name, medium, state, rx, tx) = if let Some(track) = track {
        let a = &track.adapter;
        let rx = track.rate().map_or_else(|| "—".into(), |v| rate(v.rx));
        let tx = track.rate().map_or_else(|| "—".into(), |v| rate(v.tx));
        (a.name.as_str(), a.medium(), a.link.label(), rx, tx)
    } else {
        (
            "Adapter",
            "Type".into(),
            "State",
            "Receive".into(),
            "Send".into(),
        )
    };
    kit::row(
        ui,
        t,
        &[
            (name, 0.27, Align::Min),
            (&medium, 0.22, Align::Min),
            (state, 0.19, Align::Min),
            (&rx, 0.16, Align::Max),
            (&tx, 0.16, Align::Max),
        ],
        track.is_none(),
        selected,
    )
}

fn signal(ui: &mut Ui, t: Palette, adapter: &Adapter) {
    ui.label(format!("Wi-Fi signal: {}", adapter.signal.label()));
    match adapter.signal {
        Signal::Dbm(value) => {
            kit::meter(
                ui,
                t,
                (value as f32 + 100.) / 50.,
                if value < -74 { t.warning } else { t.series[0] },
            );
            ui.label(small(t, "Driver RSSI · closer to 0 is stronger. Signal alone does not determine throughput."));
        }
        Signal::Denied => {
            ui.label(small(t, "Windows blocked signal access. Review Location privacy for desktop apps or organizational policy if appropriate, then press F5. Traffic and link rates still work."));
        }
        Signal::Unavailable | Signal::NotConnected => {
            ui.label(small(t, "The driver or WLAN service did not provide signal strength. Use the Windows Wi-Fi indicator; adapter counters remain available."));
        }
    }
}

pub fn online(ui: &mut Ui, t: Palette, checks: &Checks, count: &mut Count) -> bool {
    let mut review = false;
    panel(ui, t, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(section("Connectivity check"));
            kit::badge(
                ui,
                t,
                if checks.running() {
                    "Online · running"
                } else {
                    "External · opt-in"
                },
            );
        });
        ui.label("Uses the PC's system route, not an individual adapter. Direct requests bypass proxies; a filtered test host can fail even when other sites work.");
        ui.add_enabled_ui(!checks.running(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(count, Count::Once, "Once");
                ui.selectable_value(count, Count::Three, "3 rounds");
                ui.selectable_value(count, Count::Five, "5 rounds");
                review = kit::primary(ui, t, "Review requests…")
                    .on_hover_text("Ctrl+R · review before connecting")
                    .clicked();
            });
        });
        ui.label(small(
            t,
            format!(
                "5 s per phase · 2 s between rounds · {} s budget · Esc to stop",
                count.budget()
            ),
        ));
    });
    if let Some(batch) = &checks.latest {
        show_batch(ui, t, batch);
    } else if checks.running() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Preparing check…");
        });
    }
    panel(ui, t, |ui| {
        ui.label(section("What each phase measures"));
        ui.label("DNS · Windows resolves the HTTP host. A cached answer can be fast.");
        ui.label(format!("HTTP · GET {HTTP_URL}"));
        ui.label(small(t, "Uses the DNS result. Only a 200 with the exact text “Microsoft Connect Test” matches. Redirects are not followed."));
        ui.label(format!("HTTPS · HEAD {HTTPS_URL}"));
        ui.label(small(t, "Includes a separate lookup, connection, TLS verification and response headers. Runs even if the first lookup fails. No body requested."));
        ui.label(small(t, "These are request times, not ping or bandwidth tests. No cookies, credentials or automatic repeats after a batch."));
    });
    review
}

fn show_batch(ui: &mut Ui, t: Palette, batch: &Batch) {
    let Some(trial) = batch.trials.last() else {
        return;
    };
    panel(ui, t, |ui| {
        let (title, guidance) = trial.diagnosis();
        ui.horizontal_wrapped(|ui| {
            ui.label(section(format!(
                "{} · {title}",
                trial.stamp.format("%m-%d  %H:%M:%S")
            )));
            kit::badge(ui, t, &batch.progress());
        });
        ui.label(guidance);
        phases(ui, t, trial, batch.stage);
        if batch.count != Count::Once {
            let stats = Stats::from_trials(&batch.trials);
            let optional = |duration: Option<_>| duration.map(ms).unwrap_or_else(|| "—".into());
            ui.separator();
            ui.columns(3, |cols| {
                charts::metric(
                    &mut cols[0],
                    t,
                    "HTTPS · connected / started",
                    &format!("{} / {}", stats.connected, batch.trials.len()),
                    t.ink,
                );
                charts::metric(
                    &mut cols[1],
                    t,
                    "Median HTTPS",
                    &optional(stats.median),
                    t.series[0],
                );
                charts::metric(
                    &mut cols[2],
                    t,
                    "HTTPS jitter",
                    &optional(stats.jitter),
                    t.series[1],
                );
            });
            ui.label(small(t, "Jitter is the mean absolute change between consecutive successful HTTPS times. Failed or missing rounds break the series."));
            if batch.trials.len() > 1 {
                Grid::new("round results")
                    .num_columns(5)
                    .spacing([21., 6.])
                    .show(ui, |ui| {
                        for heading in ["Round", "DNS", "HTTP", "HTTPS", "Result"] {
                            ui.label(small(t, heading));
                        }
                        ui.end_row();
                        for (index, attempt) in batch.trials.iter().enumerate() {
                            ui.label((index + 1).to_string());
                            for phase in Phase::ALL {
                                if let Some(m) = attempt.get(phase) {
                                    ui.colored_label(
                                        if m.outcome.success() {
                                            t.ink
                                        } else {
                                            t.warning
                                        },
                                        m.time(),
                                    )
                                    .on_hover_text(m.outcome.label());
                                } else {
                                    ui.label("—");
                                }
                            }
                            ui.label(attempt.diagnosis().0);
                            ui.end_row();
                        }
                    });
            }
        }
        ui.label(small(
            t,
            "These results describe the round shown, not current PC status. See Overview for the diagnosis or History for trends.",
        ));
    });
}

fn phases(ui: &mut Ui, t: Palette, trial: &Trial, stage: Stage) {
    Grid::new("check phases")
        .num_columns(3)
        .min_col_width(98.)
        .spacing([36., 8.])
        .show(ui, |ui| {
            for phase in Phase::ALL {
                ui.label(RichText::new(phase.label()).font(bold(15.)));
                if let Some(m) = trial.get(phase) {
                    ui.label(m.time());
                    ui.colored_label(
                        if m.outcome.success() {
                            t.series[0]
                        } else {
                            t.warning
                        },
                        m.outcome.label(),
                    );
                } else {
                    ui.label("—");
                    ui.label(small(
                        t,
                        if stage == Stage::Testing(phase) {
                            "Running…"
                        } else if stage == Stage::Cancelled {
                            "Not run"
                        } else {
                            "Waiting"
                        },
                    ));
                }
                ui.end_row();
            }
        });
}

pub fn history(ui: &mut Ui, t: Palette, session: Option<&Session>, checks: &Checks) {
    panel(ui, t, |ui| {
        ui.label(section("Windows internet loss"));
        ui.label(small(t, format!("Up to {OUTAGE_LIMIT} observed periods without NCSI internet access. “Last seen” means a sampling gap, not confirmed recovery.")));
        let Some(session) = session else {
            ui.label("Waiting for a Windows status sample.");
            return;
        };
        ui.label(small(
            t,
            format!(
                "Monitoring since {} · local time · history clears when you close the app",
                session.since.format("%Y-%m-%d %H:%M:%S")
            ),
        ));
        if session.outages.is_empty() {
            ui.label(if session.status.is_none() {
                "Windows connectivity status unavailable."
            } else {
                "No loss of internet reported this session."
            });
        } else {
            ScrollArea::vertical()
                .id_salt("outages")
                .max_height(182.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Grid::new("status timeline")
                        .num_columns(4)
                        .spacing([22., 8.])
                        .show(ui, |ui| {
                            for heading in ["First observed", "Initial state", "Duration", "End"] {
                                ui.label(small(t, heading));
                            }
                            ui.end_row();
                            for event in session.outages.iter().rev() {
                                ui.label(event.start.format("%Y-%m-%d %H:%M:%S").to_string());
                                ui.label(event.initial.label());
                                ui.label(span(event.duration));
                                ui.label(event.end.label());
                                ui.end_row();
                            }
                        });
                });
        }
    });
    if checks.history.is_empty() {
        kit::empty(
            ui,
            t,
            "\u{e81c}",
            "No online check history",
            "Use Online checks to review a request. Completed and cancelled batches will appear here.",
        );
        return;
    }
    panel(ui, t, |ui| {
        ui.label(section("HTTPS time by round"));
        ui.label(small(t, format!("Last {LIMIT} rounds · evenly spaced by attempt, not time. Crosses mean no secure response or not run.")));
        charts::trend(ui, t, &checks.history);
    });
    panel(ui, t, |ui| {
        ui.label(section("Online checks · newest first"));
        for trial in checks.history.iter().rev() {
            let (title, detail) = trial.diagnosis();
            let elapsed = trial.secure_time().map_or_else(|| "—".into(), ms);
            let label = format!(
                "{}     {title}     HTTPS {elapsed}",
                trial.stamp.format("%m-%d  %H:%M:%S")
            );
            CollapsingHeader::new(label)
                .id_salt(trial.stamp)
                .show(ui, |ui| {
                    ui.label(detail);
                    let stage = if trial.get(Phase::Https).is_none() {
                        Stage::Cancelled
                    } else {
                        Stage::Complete
                    };
                    phases(ui, t, trial, stage);
                });
        }
    });
}

pub fn report(ui: &mut Ui, t: Palette, preview: &Preview) -> Option<bool> {
    let mut detailed = preview.detailed;
    let mut update = false;
    panel(ui, t, |ui| {
        ui.horizontal(|ui| {
            ui.label(section("Frozen preview"));
            kit::badge(
                ui,
                t,
                if detailed {
                    "Private details"
                } else {
                    "Redacted"
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                update = ui.button("Update preview").clicked();
            });
        });
        update |= ui
            .checkbox(
                &mut detailed,
                "Include adapter names, descriptions, local IPs, gateways and DNS servers",
            )
            .changed();
        if detailed {
            ui.colored_label(
                t.warning,
                "Private details included. Redaction resets when you leave Report.",
            );
        } else {
            ui.label(small(t, "Names, identifiers and addresses are omitted. Times, interface types and measurements remain."));
        }
        ui.label(small(t, "Review before sharing. Ctrl+Shift+C copies this text. Ctrl+S saves to a new .txt file without replacing files."));
    });
    panel(ui, t, |ui| {
        ui.add(
            Label::new(RichText::new(&preview.text).monospace())
                .selectable(true)
                .wrap(),
        );
    });
    update.then_some(detailed)
}
