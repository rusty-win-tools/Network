#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod charts;
mod checks;
mod diagnosis;
mod local;
mod monitor;
mod pages;
mod report;
#[cfg(test)]
mod tests;

use checks::{Checks, Count};
use local::Monitor;
use monitor::Session;
use pulse_ui::{
    self as kit, Shell, eframe,
    egui::{self, Align, Context, Key, Layout, Modifiers, ScrollArea, Ui},
};
use report::Preview;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

const OVERVIEW: usize = 0;
const ADAPTERS: usize = 1;
const CHECKS: usize = 2;
const HISTORY: usize = 3;
const REPORT: usize = 4;
const PAGES: &[(&str, &str)] = &[
    ("\u{e774}", "Overview"),
    ("\u{e968}", "Adapters"),
    ("\u{e9d9}", "Online checks"),
    ("\u{e81c}", "History"),
    ("\u{e8a5}", "Report"),
];

fn main() {
    pulse_ui::run("Network", |cc, shell| App::new(&cc.egui_ctx, shell));
}

#[derive(Clone, Copy)]
enum Action {
    Check(Count),
    Copy,
    Save,
}

struct App {
    shell: Shell,
    page: usize,
    monitor: Option<Monitor>,
    session: Option<Session>,
    adapter: Option<u64>,
    show_ips: bool,
    checks: Checks,
    repeats: Count,
    preview: Preview,
    saving: Option<mpsc::Receiver<&'static str>>,
    confirmation: Option<Action>,
}

impl App {
    fn new(ctx: &Context, shell: Shell) -> Self {
        Self {
            shell,
            page: OVERVIEW,
            monitor: Monitor::start(ctx).ok(),
            session: None,
            adapter: None,
            show_ips: false,
            checks: Checks::default(),
            repeats: Count::Once,
            preview: Preview::default(),
            saving: None,
            confirmation: None,
        }
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(session) = self.monitor.as_ref().and_then(|m| m.latest.take()) {
            let displayed = |s: &Session| s.selected(self.adapter).map(|t| t.adapter.id);
            if self.session.as_ref().and_then(displayed) != displayed(&session) {
                self.show_ips = false;
            }
            if let Some(id) = self.adapter
                && session.tracks.is_some()
                && !session.interfaces().iter().any(|t| t.adapter.id == id)
            {
                self.adapter = None;
            }
            self.session = Some(session);
        }
        if let Some(notice) = self.checks.poll() {
            self.shell.notice(notice);
        }
        if let Some(saving) = &self.saving {
            match saving.try_recv() {
                Ok(message) => {
                    self.saving = None;
                    self.shell.notice(message);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.saving = None;
                    self.shell.notice("The save dialog closed unexpectedly.");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ctx.request_repaint_after(if self.checks.running() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(1)
        });
    }

    fn refresh(&mut self, ctx: &Context) {
        if !self.monitor.as_ref().is_some_and(Monitor::refresh) {
            self.monitor = Monitor::start(ctx).ok();
        }
        self.shell.notice(if self.monitor.is_some() {
            "Windows refresh requested"
        } else {
            "Could not start the Windows monitor."
        });
    }

    fn navigate(&mut self, page: usize) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.show_ips = false;
        self.preview = if page == REPORT {
            Preview::capture(self.session.as_ref(), &self.checks, false)
        } else {
            Preview::default()
        };
    }

    fn review(&mut self) {
        self.navigate(CHECKS);
        if !self.checks.running() {
            self.confirmation = Some(Action::Check(self.repeats));
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        for (page, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
            .into_iter()
            .enumerate()
        {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, key)) {
                self.navigate(page);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.refresh(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::R)) {
            self.review();
        }
        if self.checks.running() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.checks.cancel();
        }
        if self.page == REPORT {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::C)) {
                self.export(ctx, Action::Copy);
            } else if self.saving.is_none()
                && ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S))
            {
                self.export(ctx, Action::Save);
            }
        }
    }

    fn export(&mut self, ctx: &Context, action: Action) {
        if self.preview.detailed {
            self.confirmation = Some(action);
        } else {
            self.accept(ctx, action);
        }
    }

    fn accept(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Check(count) => {
                if self.checks.start(ctx, count).is_err() {
                    self.shell
                        .notice("Could not start the check worker. Try again.");
                }
            }
            Action::Copy => {
                ctx.copy_text(self.preview.text.clone());
                self.shell.notice("Report sent to the clipboard");
            }
            Action::Save => match report::save_as(ctx, self.preview.text.clone()) {
                Ok(job) => self.saving = Some(job),
                Err(_) => self
                    .shell
                    .notice("Could not open the save dialog. Try copying the report."),
            },
        }
    }

    fn confirm(&mut self, ctx: &Context, action: Action) {
        let t = self.shell.t;
        let (title, label) = match action {
            Action::Check(_) => ("Contact Microsoft?", "Run online checks"),
            Action::Copy => ("Copy private network details?", "Copy details"),
            Action::Save => ("Save private network details?", "Save details…"),
        };
        let mut accepted = false;
        let closed = kit::dialog(ctx, t, title, |ui| {
            if let Action::Check(count) = action {
                ui.label(format!(
                    "{} round(s) · 5 s per phase · up to {} s total budget.",
                    count.rounds(),
                    count.budget()
                ));
                ui.label(format!(
                    "1. Windows DNS lookup for the HTTP host\n2. GET {}\n3. HEAD {}",
                    checks::HTTP_URL,
                    checks::HTTPS_URL
                ));
                ui.label("Uses the system route, not the selected adapter. Direct requests bypass proxies. No redirects, cookies or sign-in.");
                ui.colored_label(t.warning, "Your resolver sees the names. Microsoft can see your public IP. Plain HTTP is visible on the network.");
            } else {
                ui.label("The preview includes adapter names, hardware descriptions, local addresses, gateways and DNS servers.");
                ui.colored_label(t.warning, "Clipboard history or synced folders can make these details available on other devices.");
            }
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    accepted = kit::primary(ui, t, label).clicked();
                    ui.button("Cancel").clicked() || accepted
                })
                .inner
            })
            .inner
        });
        if closed {
            self.confirmation = None;
            if accepted {
                self.accept(ctx, action);
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, PAGES[self.page].1, |ui| {
            if self.page == REPORT {
                if ui
                    .add_enabled(
                        self.saving.is_none(),
                        egui::Button::new(if self.saving.is_some() {
                            "Saving…"
                        } else {
                            "Save as…"
                        }),
                    )
                    .on_hover_text("New .txt file  (Ctrl+S)")
                    .clicked()
                {
                    self.export(ui.ctx(), Action::Save);
                }
                if kit::primary(ui, t, "Copy report")
                    .on_hover_text("Copy the preview  (Ctrl+Shift+C)")
                    .clicked()
                {
                    self.export(ui.ctx(), Action::Copy);
                }
            }
            if self.checks.running() {
                let stopping = self.checks.stopping();
                if ui
                    .add_enabled(
                        !stopping,
                        egui::Button::new(if stopping {
                            "Stopping…"
                        } else {
                            "Stop checks"
                        }),
                    )
                    .on_hover_text("Esc")
                    .clicked()
                {
                    self.checks.cancel();
                }
                ui.spinner();
            } else if self.page == OVERVIEW
                && kit::primary(ui, t, "Online checks…")
                    .on_hover_text("Review external requests  (Ctrl+R)")
                    .clicked()
            {
                self.review();
            }
            if matches!(self.page, OVERVIEW | ADAPTERS | HISTORY) {
                if kit::glyph_button(ui, "\u{e72c}", "Refresh local Windows data  (F5)").clicked() {
                    self.refresh(ui.ctx());
                }
                if let Some(s) = &self.session {
                    ui.label(kit::small(t, s.stamp.format("%H:%M:%S").to_string()));
                }
            }
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if matches!(self.page, ADAPTERS | HISTORY)
            && self
                .session
                .as_ref()
                .is_some_and(|s| !s.fresh_at(Instant::now()))
        {
            ui.colored_label(
                t.warning,
                "Windows data is stale. Showing the last sample. Press F5 to request new readings.",
            );
        }
        if matches!(self.page, OVERVIEW | ADAPTERS) && self.session.is_none() {
            if self.monitor.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading Windows network status…");
                });
            } else {
                kit::empty(
                    ui,
                    t,
                    "\u{e7ba}",
                    "Monitor unavailable",
                    "Press F5 to retry starting the Windows monitor.",
                );
            }
        }
        match self.page {
            OVERVIEW => {
                if let Some(page) = pages::overview(
                    ui,
                    t,
                    self.session.as_ref(),
                    &self.checks,
                    &mut self.adapter,
                ) {
                    self.navigate(page);
                }
            }
            ADAPTERS => {
                if let Some(session) = &self.session {
                    pages::adapters(ui, t, session, &mut self.adapter, &mut self.show_ips);
                }
            }
            CHECKS => {
                if pages::online(ui, t, &self.checks, &mut self.repeats) {
                    self.review();
                }
            }
            HISTORY => pages::history(ui, t, self.session.as_ref(), &self.checks),
            REPORT => {
                if let Some(detailed) = pages::report(ui, t, &self.preview) {
                    self.preview = Preview::capture(self.session.as_ref(), &self.checks, detailed);
                }
            }
            _ => unreachable!(),
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        let mut page = self.page;
        self.shell.nav(
            ctx,
            &mut page,
            PAGES,
            "Ctrl+1–5   Pages\nF5   Refresh local data\nCtrl+R   Review checks\nEsc   Stop checks",
        );
        if self.confirmation.is_none() {
            self.navigate(page);
            self.shortcuts(ctx);
        }
        kit::body(self.shell.t).show(ctx, |ui| {
            self.header(ui);
            ScrollArea::vertical()
                .id_salt(self.page)
                .auto_shrink([false, false])
                .show(ui, |ui| self.content(ui));
        });
        if let Some(action) = self.confirmation {
            self.confirm(ctx, action);
        }
        self.shell.finish(ctx);
    }
}
