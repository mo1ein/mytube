use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

use super::{catalog_button, theme, theme::Icon, watch::Watch};
use crate::update::{self, Release};
use eframe::egui::{self, Context, Ui};

enum ResultEvent {
    Checked(anyhow::Result<Option<Release>>),
    Installed(anyhow::Result<()>),
}

pub(super) struct Updates {
    next_check: Instant,
    pending: Option<Receiver<ResultEvent>>,
    release: Option<Release>,
    destination: Option<PathBuf>,
    dismissed: Option<semver::Version>,
    installing: bool,
    error: Option<String>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            next_check: Instant::now(),
            pending: None,
            release: None,
            destination: update::installation(),
            dismissed: None,
            installing: false,
            error: None,
        }
    }
}

impl Updates {
    fn start(&mut self, ctx: &Context, task: impl FnOnce() -> ResultEvent + Send + 'static) {
        let (tx, rx) = channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(task());
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
    }

    pub fn poll(&mut self, ctx: &Context) {
        if cfg!(test) {
            return;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(ResultEvent::Checked(result)) => {
                    let retry = if result.is_err() { 900 } else { 6 * 3600 };
                    if let Ok(available) = result {
                        self.release = available;
                    }
                    self.next_check = Instant::now() + Duration::from_secs(retry);
                }
                Ok(ResultEvent::Installed(Ok(()))) => {
                    self.installing = false;
                    self.pending = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                Ok(ResultEvent::Installed(Err(error))) => {
                    self.installing = false;
                    self.error = Some(format!("{error:#}"));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    if self.installing && ctx.input(|i| i.viewport().close_requested()) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    }
                    return;
                }
                Err(_) => {
                    if self.installing {
                        self.error = Some("The update was interrupted.".into());
                        self.installing = false;
                    }
                    self.next_check = Instant::now() + Duration::from_secs(900);
                }
            }
            self.pending = None;
        }
        let wait = self.next_check.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            self.start(ctx, || ResultEvent::Checked(update::check()));
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    pub fn banner(&mut self, ui: &mut Ui, watch: &Watch) {
        let Some(release) = &self.release else { return };
        if self.dismissed.as_ref() == Some(&release.version) {
            return;
        }
        let version = release.version.clone();
        let mut install = false;
        egui::Panel::top("release_notification")
            .resizable(false)
            .show_separator_line(false)
            .frame(theme::sidebar_frame(24, 8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.installing {
                        ui.spinner();
                        ui.label(format!("Updating to MyTube {version}…"));
                        return;
                    }
                    let title = if self.error.is_some() {
                        format!("Couldn't update to MyTube {version}")
                    } else {
                        format!("MyTube {version} is available")
                    };
                    ui.label(theme::strong(title, 14., theme::palette(ui).text));
                    let mut action = |label: &str, width, primary, icon| {
                        catalog_button(watch, ui, label, label, width, primary, Some(icon))
                    };
                    if self.destination.is_some() {
                        install = action("Update", 92., true, Icon::Refresh)
                            .on_hover_text("Install the update and restart MyTube")
                            .clicked();
                    }
                    if action("View releases", 124., false, Icon::External).clicked()
                        && let Err(error) = webbrowser::open(update::RELEASES)
                    {
                        self.error = Some(error.to_string());
                    }
                    if action("Later", 76., false, Icon::Clock).clicked() {
                        self.dismissed = Some(version);
                        self.error = None;
                    }
                });
                if let Some(error) = &self.error {
                    ui.label(error);
                }
            });
        if install && let Some(destination) = self.destination.clone() {
            let release = release.clone();
            self.installing = true;
            self.error = None;
            self.start(ui.ctx(), move || {
                ResultEvent::Installed(update::install(&release, &destination))
            });
        }
    }
}
