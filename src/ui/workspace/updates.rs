//! In-app updates: one Updater for the whole app checks for a newer release, and every
//! window shows its progress in a pill at the bottom right, as Rex for Mac does. Nothing
//! downloads until Install is chosen.
use super::Workspace;
use crate::{
    settings::Settings,
    ui::{components::small_icon_button, icons::icon, theme::Theme},
    update::{
        self, Kind,
        download::{CANCELLED, Progress},
        package,
        release::{self, Release},
    },
};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, Bounds, Context, Entity, FontWeight, Global, Hsla,
    IntoElement, ParentElement, PathBuilder, Styled, Task, Transformation, canvas, div, point,
    prelude::*, px,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

/// The first check waits until rexia has settled in, then checks repeat daily.
const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
/// How often the pill redraws a download's progress.
const PROGRESS_TICK: Duration = Duration::from_millis(100);
const CHANGELOG: &str = "https://rexia.app/changelog";

#[derive(Clone, Debug)]
pub enum Stage {
    Idle,
    Available,
    Downloading(Arc<Progress>),
    /// Checking and installing the download; for a package, behind the password prompt.
    Preparing,
    Installed,
    Failed(String),
}

pub struct Updater {
    kind: Kind,
    enabled: bool,
    dismissed: Option<String>,
    release: Option<Release>,
    /// The newest version the last check found, offered or not.
    latest: Option<String>,
    stage: Stage,
    /// The scheduled checks, replaced when checks are turned off or on.
    schedule: Option<Task<()>>,
    /// A check, download or install under way.
    work: Option<Task<()>>,
}

struct UpdaterGlobal(Entity<Updater>);

impl Global for UpdaterGlobal {}

impl Updater {
    /// The app's Updater, made once with the settings rexia started with.
    pub fn global(
        settings: &Settings,
        state: &crate::settings::State,
        cx: &mut App,
    ) -> Entity<Self> {
        if let Some(existing) = cx.try_global::<UpdaterGlobal>() {
            return existing.0.clone();
        }
        let updater = cx.new(|cx| {
            let mut updater = Self {
                kind: Kind::detect(),
                enabled: settings.notifications.update_checks,
                dismissed: state.dismissed_update.clone(),
                release: None,
                latest: None,
                stage: Stage::Idle,
                schedule: None,
                work: None,
            };
            updater.reschedule(cx);
            updater
        });
        cx.set_global(UpdaterGlobal(updater.clone()));
        updater
    }

    /// Redraw `workspace` whenever the app's Updater changes, if the app has one.
    pub fn observe(workspace: &mut Context<Workspace>) {
        if let Some(updater) = workspace.try_global::<UpdaterGlobal>().map(|g| g.0.clone()) {
            workspace.observe(&updater, |_, _, cx| cx.notify()).detach();
        }
    }

    /// Follow a change to the settings: checks turned off or on.
    pub fn configure(
        &mut self,
        settings: &Settings,
        state: &crate::settings::State,
        cx: &mut Context<Self>,
    ) {
        self.dismissed = state.dismissed_update.clone();
        if self.enabled != settings.notifications.update_checks {
            self.enabled = settings.notifications.update_checks;
            if !self.enabled && matches!(self.stage, Stage::Available) {
                self.stage = Stage::Idle;
            }
            self.reschedule(cx);
            cx.notify();
        }
    }

    fn reschedule(&mut self, cx: &mut Context<Self>) {
        // Turning checks off makes no requests at all.
        if !self.enabled {
            self.schedule = None;
            return;
        }
        self.schedule = Some(cx.spawn(async move |this, cx| {
            let mut wait = FIRST_CHECK;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(found) = this.update(cx, |updater, cx| updater.check(cx)) else {
                    return;
                };
                wait = match found.await {
                    Ok(_) => CHECK_EVERY,
                    Err(_) => RETRY_AFTER,
                };
            }
        }));
    }

    /// Whether rexia can install updates itself here, rather than only point to them.
    pub fn installs(&self) -> bool {
        match &self.kind {
            Kind::AppImage(_) => true,
            Kind::Package(_) => package::available(),
            Kind::Nix | Kind::Other => false,
        }
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    pub fn release(&self) -> Option<&Release> {
        self.release.as_ref()
    }

    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    /// Ask GitHub for the newest release. Resolves to whether a newer one is out.
    pub fn check(&mut self, cx: &mut Context<Self>) -> Task<Result<bool, String>> {
        let busy = matches!(
            self.stage,
            Stage::Downloading(_) | Stage::Preparing | Stage::Installed
        );
        if busy {
            return Task::ready(Ok(true));
        }
        cx.spawn(async move |this, cx| {
            let latest = cx
                .background_executor()
                .spawn(async { release::latest() })
                .await;
            this.update(cx, |updater, cx| {
                let latest = latest?;
                updater.latest = Some(latest.version.clone());
                let newer = release::newer(&latest.version, update::VERSION);
                let dismissed = updater.dismissed.as_deref() == Some(latest.version.as_str());
                if newer && !dismissed {
                    if !matches!(updater.stage, Stage::Failed(_)) {
                        updater.stage = Stage::Available;
                    }
                    updater.release = Some(latest);
                    cx.notify();
                }
                Ok(newer)
            })
            .map_err(|_| "Rexia is closing".to_owned())?
        })
    }

    /// Install Update, Retry, or Relaunch Now, whichever the pill offers.
    pub fn accept(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        match self.stage {
            Stage::Available | Stage::Failed(_) => self.download(cx),
            Stage::Installed => self.relaunch(cx),
            Stage::Idle => Err("There's no update to install".into()),
            Stage::Downloading(_) | Stage::Preparing => Ok(()),
        }
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.stage = if message == CANCELLED {
            Stage::Available
        } else {
            Stage::Failed(message)
        };
        self.work = None;
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.installs() {
            return Err("Rexia can't install updates here".into());
        }
        let release = self.release.clone().ok_or("There's no update to install")?;
        let asset = release
            .asset(&self.kind)
            .ok_or("The release has nothing to install here")?;
        let kind = self.kind.clone();
        let progress = Arc::new(Progress::default());
        self.stage = Stage::Downloading(progress.clone());
        cx.notify();
        self.work = Some(cx.spawn(async move |this, cx| {
            let fetch = cx.background_executor().spawn({
                let progress = progress.clone();
                let kind = kind.clone();
                async move {
                    match &kind {
                        Kind::AppImage(path) => update::appimage::download(path, &asset, &progress),
                        _ => download_package(&asset, &progress),
                    }
                }
            });
            // Redraw the ring while the download runs.
            let ticking = cx.spawn({
                let this = this.clone();
                async move |cx| loop {
                    cx.background_executor().timer(PROGRESS_TICK).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            let downloaded = fetch.await;
            drop(ticking);
            let downloaded = match downloaded {
                Ok(path) => path,
                Err(message) => {
                    let _ = this.update(cx, |updater, cx| updater.fail(message, cx));
                    return;
                }
            };
            let _ = this.update(cx, |updater, cx| {
                updater.stage = Stage::Preparing;
                cx.notify();
            });
            let installed = cx
                .background_executor()
                .spawn(async move {
                    match &kind {
                        Kind::AppImage(path) => update::appimage::install(path, &downloaded),
                        _ => {
                            let result =
                                package::install(&release.sums, &release.signature, &downloaded);
                            let _ = std::fs::remove_file(&downloaded);
                            result
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |updater, cx| match installed {
                Ok(()) => {
                    updater.stage = Stage::Installed;
                    updater.work = None;
                    cx.notify();
                }
                Err(message) => updater.fail(message, cx),
            });
        }));
        Ok(())
    }

    fn relaunch(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let program = match &self.kind {
            Kind::AppImage(path) => path.clone(),
            _ => std::path::PathBuf::from("/usr/bin/rexia"),
        };
        update::relaunch(&program)?;
        cx.quit();
        Ok(())
    }

    /// Hide the pill. Dismissing an offered update remembers its version, so only a newer
    /// one is offered. Returns that version for the settings.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let remembered = match &self.stage {
            Stage::Downloading(progress) => {
                progress.cancel();
                return None;
            }
            Stage::Preparing | Stage::Idle => return None,
            Stage::Installed => None,
            Stage::Available | Stage::Failed(_) => self.release.as_ref().map(|r| r.version.clone()),
        };
        self.stage = Stage::Idle;
        if remembered.is_some() {
            self.dismissed = remembered.clone();
        }
        cx.notify();
        remembered
    }

    /// Show `stage` for `release`, for tests and screenshots of states that pass quickly.
    pub fn show(&mut self, release: Release, stage: Stage, cx: &mut Context<Self>) {
        self.release = Some(release);
        self.stage = stage;
        cx.notify();
    }

    /// `client.update.status`: the running version, the setting, and the updater's state.
    pub fn status(&self) -> Value {
        let state = match &self.stage {
            Stage::Idle => json!({"state": "idle"}),
            Stage::Available => json!({"state": "available"}),
            Stage::Downloading(progress) => {
                json!({"state": "downloading", "progress": progress.fraction()})
            }
            Stage::Preparing => json!({"state": "installing"}),
            Stage::Installed => json!({"state": "installed"}),
            Stage::Failed(message) => json!({"state": "failed", "error": message}),
        };
        let install = match &self.kind {
            Kind::AppImage(_) => "appimage",
            Kind::Package(update::Format::Deb) => "deb",
            Kind::Package(update::Format::Rpm) => "rpm",
            Kind::Package(update::Format::Pacman) => "pacman",
            Kind::Nix => "nix",
            Kind::Other => "other",
        };
        json!({
            "version": update::VERSION,
            "install": install,
            "installs_updates": self.installs(),
            "checks": self.enabled,
            "latest": self.latest,
            "available": self.release.as_ref().map(|r| r.version.clone()),
            "dismissed": self.dismissed,
            "updater": state,
        })
    }
}

/// Download a package into rexia's cache, where the helper reads it from.
fn download_package(
    asset: &release::Asset,
    progress: &Progress,
) -> Result<std::path::PathBuf, String> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache")
        })
        .join("rexia/updates");
    std::fs::create_dir_all(&cache)
        .map_err(|error| format!("Couldn't prepare the download: {error}."))?;
    let path = cache.join(&asset.name);
    let mut file = std::fs::File::create(&path)
        .map_err(|error| format!("Couldn't start the download: {error}."))?;
    let fetched = update::download::fetch(asset, &mut file, progress);
    if fetched.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    fetched.map(|()| path)
}

/// A ring that fills clockwise from the top as `fraction` goes from 0 to 1.
fn progress_ring(fraction: f32, color: Hsla, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<gpui::Pixels>, _, window, _| {
            let stroke = 2.5;
            let radius = (size - stroke) / 2.;
            let center = bounds.center();
            let at = |angle: f32| {
                point(
                    center.x + px(radius * angle.cos()),
                    center.y + px(radius * angle.sin()),
                )
            };
            let start = -std::f32::consts::FRAC_PI_2;
            let circle = |sweep: f32| {
                let mut path = PathBuilder::stroke(px(stroke));
                path.move_to(at(start));
                // Quarter turns at most, so each arc is unambiguous.
                let steps = (sweep / std::f32::consts::FRAC_PI_2).ceil().max(1.) as usize;
                for step in 1..=steps {
                    let end = start + sweep * step as f32 / steps as f32;
                    path.arc_to(point(px(radius), px(radius)), px(0.), false, true, at(end));
                }
                path.build().ok()
            };
            if let Some(track) = circle(std::f32::consts::TAU * 0.999) {
                window.paint_path(track, color.opacity(0.25));
            }
            if fraction > 0.
                && let Some(done) = circle(std::f32::consts::TAU * fraction.min(0.999))
            {
                window.paint_path(done, color);
            }
        },
    )
    .size(px(size))
    .flex_none()
}

/// A green that follows the terminal theme, for an installed update.
fn success(theme: &Theme) -> Hsla {
    gpui::rgb(theme.terminal.ansi[2]).into()
}

impl Workspace {
    pub(super) fn updater(&self, cx: &App) -> Option<Entity<Updater>> {
        cx.try_global::<UpdaterGlobal>()
            .map(|global| global.0.clone())
    }

    /// `client.update.check`: check now, and say what was found.
    pub fn check_for_update(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let updater = self.updater(cx).ok_or("Updates aren't available")?;
        let found = updater.update(cx, |updater, cx| updater.check(cx));
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |ws, cx| {
                match found {
                    Ok(true) => {}
                    Ok(false) => {
                        ws.notice = Some(format!("Rexia {} is the newest version", update::VERSION))
                    }
                    Err(message) => {
                        ws.notice = Some(format!("Couldn't check for updates: {message}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    pub fn accept_update(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let updater = self.updater(cx).ok_or("Updates aren't available")?;
        updater.update(cx, |updater, cx| updater.accept(cx))
    }

    pub fn update_status(&self, cx: &App) -> Value {
        self.updater(cx)
            .map(|updater| updater.read(cx).status())
            .unwrap_or(Value::Null)
    }

    fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        let Some(updater) = self.updater(cx) else {
            return;
        };
        if let Some(version) = updater.update(cx, |updater, cx| updater.dismiss(cx)) {
            self.update_state(|s| s.dismissed_update = Some(version), cx);
        }
    }

    /// The update pill at the bottom right, when there's something to say.
    pub(super) fn render_update(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let updater = self.updater(cx)?;
        let updater = updater.read(cx);
        let version = updater.release()?.version.clone();
        let installs = updater.installs();
        let what_is_new = format!("{CHANGELOG}#v{version}");

        let (accent, lead, title, detail, action): (
            Hsla,
            AnyElement,
            String,
            Option<String>,
            Option<&str>,
        ) = match updater.stage() {
            Stage::Idle => return None,
            Stage::Available => {
                let detail = match (installs, updater.kind()) {
                    (true, _) => None,
                    (false, Kind::Nix) => Some("Update it through Nix.".to_owned()),
                    (false, Kind::Package(_)) => {
                        Some("Update it with your package manager.".to_owned())
                    }
                    (false, _) => Some("Get it at rexia.app.".to_owned()),
                };
                (
                    theme.primary,
                    icon("download")
                        .size(px(18.))
                        .text_color(theme.primary)
                        .into_any_element(),
                    format!("Rexia {version} is available"),
                    detail,
                    installs.then_some("Install"),
                )
            }
            Stage::Downloading(progress) => {
                let percent = (progress.fraction() * 100.).floor() as u32;
                (
                    theme.primary,
                    progress_ring(progress.fraction(), theme.primary, 18.).into_any_element(),
                    format!("Downloading update {percent}%"),
                    None,
                    None,
                )
            }
            Stage::Preparing => {
                let spinner = icon("loader-2").size(px(18.)).text_color(theme.primary);
                let spinner = if theme.animation {
                    spinner
                        .with_animation(
                            "update-spinner",
                            gpui::Animation::new(Duration::from_secs(1)).repeat(),
                            |svg, t| {
                                svg.with_transformation(Transformation::rotate(gpui::radians(
                                    t * std::f32::consts::TAU,
                                )))
                            },
                        )
                        .into_any_element()
                } else {
                    spinner.into_any_element()
                };
                let title = match updater.kind() {
                    Kind::Package(_) => "Installing update",
                    _ => "Preparing update",
                };
                (theme.primary, spinner, title.to_owned(), None, None)
            }
            Stage::Installed => {
                let green = success(theme);
                (
                    green,
                    icon("circle-check")
                        .size(px(18.))
                        .text_color(green)
                        .into_any_element(),
                    "Update installed".to_owned(),
                    Some("Your sessions won't be lost.".to_owned()),
                    Some("Relaunch Now"),
                )
            }
            Stage::Failed(message) => (
                theme.error,
                icon("alert-triangle")
                    .size(px(18.))
                    .text_color(theme.error)
                    .into_any_element(),
                "Update failed".to_owned(),
                Some(message.clone()),
                Some("Retry"),
            ),
        };
        let dismissible = !matches!(updater.stage(), Stage::Preparing);
        let available = matches!(updater.stage(), Stage::Available);
        let has_buttons = dismissible || action.is_some() || available;

        let pill_button = |id: &'static str, label: &str, strong: bool| {
            div()
                .id(id)
                .flex_none()
                .px(px(12.))
                .py(px(5.))
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if strong { accent } else { theme.text_muted })
                .bg(if strong {
                    accent.opacity(0.16)
                } else {
                    theme.overlay(0.06)
                })
                .hover(move |d| {
                    d.bg(if strong {
                        accent.opacity(0.26)
                    } else {
                        accent.opacity(0.12)
                    })
                })
                .child(label.to_owned())
        };

        let text = div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(
                        if matches!(updater.stage(), Stage::Installed | Stage::Failed(_)) {
                            accent
                        } else {
                            theme.text
                        },
                    )
                    .whitespace_nowrap()
                    .child(title),
            )
            .children(detail.map(|detail| {
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(detail)
            }));

        let pill = div()
            .id("update-pill")
            .occlude()
            .flex()
            .items_center()
            .gap(px(10.))
            .max_w(px(460.))
            .pl(px(12.))
            .pr(px(if has_buttons { 6. } else { 16. }))
            .py(px(6.))
            .rounded_full()
            .bg(theme.surface_high)
            .border(theme.border_width.max(px(1.)))
            .border_color(accent.opacity(0.3))
            .when(theme.popup_shadows, |d| d.shadow_lg())
            .child(lead)
            .child(text)
            .when(available, |pill| {
                pill.child(
                    pill_button("update-whats-new", "What's New", !installs).on_click(
                        cx.listener(move |ws, _, _, cx| (ws.link_opener)(&what_is_new, cx)),
                    ),
                )
            })
            .children(action.map(|label| {
                pill_button("update-action", label, true).on_click(cx.listener(|ws, _, _, cx| {
                    if let Err(message) = ws.accept_update(cx) {
                        ws.notice = Some(message);
                        cx.notify();
                    }
                }))
            }))
            .when(dismissible, |pill| {
                let label = if matches!(updater.stage(), Stage::Downloading(_)) {
                    "Cancel Download"
                } else {
                    "Dismiss"
                };
                pill.child(
                    small_icon_button(
                        "update-dismiss",
                        "x",
                        theme.text_muted,
                        theme,
                        cx.listener(|ws, _, _, cx| ws.dismiss_update(cx)),
                    )
                    .size(px(26.))
                    .rounded_full()
                    .bg(theme.overlay(0.06))
                    .tooltip(crate::ui::components::tooltip(label, None)),
                )
            });

        // Above a notice that shares the corner.
        let notice_below = self.notice.is_some()
            && self.settings.notifications.notice_position
                == crate::settings::NoticePosition::BottomRight;
        Some(
            div()
                .absolute()
                .right(px(16.))
                .bottom(px(if notice_below { 76. } else { 16. }))
                .child(pill)
                .into_any_element(),
        )
    }
}

impl Workspace {
    /// Settings › Notifications › Updates.
    pub(super) fn update_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![self.toggle_row(
            "update-checks",
            "Check for updates",
            "Once a day, Rexia asks GitHub for the newest release, which shares this \
             computer's address with GitHub.",
            |s| s.notifications.update_checks,
            |s, v| s.notifications.update_checks = v,
            theme,
            cx,
        )]
    }
}
