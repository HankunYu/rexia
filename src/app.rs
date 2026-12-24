//! Start rexia: read settings and the Noctalia theme, then open the workspace window.
use crate::{
    noctalia,
    notify::Notifier,
    settings::{self, HostConfig, Settings},
    ui::{icons::Assets, theme::Theme, workspace::Workspace},
};
use anyhow::Context as _;
use clap::Parser;
use gpui::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions,
    px, size,
};
use std::{
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Parser)]
#[command(version, about = "A Rex client for Linux, themed by Noctalia")]
pub struct Options {
    /// Connect to this server instead of the local one, as `rex -S` takes it.
    #[arg(long, short = 'S')]
    pub server: Option<String>,
    /// Show this session first, by ID.
    #[arg(long, short = 's')]
    pub session: Option<String>,
    /// Use this settings file instead of $XDG_CONFIG_HOME/rexia/settings.toml, and keep
    /// local state in state.toml beside it instead of $XDG_DATA_HOME/rexia/state.toml.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Print the Noctalia template registration for rexia's palette, then exit.
    #[arg(long)]
    pub noctalia_template: bool,
}

fn template_path() -> PathBuf {
    let installed = std::env::current_exe().ok().and_then(|exe| {
        Some(
            exe.parent()?
                .parent()?
                .join("share/rexia/noctalia/rexia.toml"),
        )
    });
    installed.filter(|p| p.exists()).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/noctalia/rexia.toml")
    })
}

/// Name a display when the environment doesn't, as in a terminal whose server started
/// outside the graphical session. Without one GPUI would run on with no window.
fn name_display() -> anyhow::Result<()> {
    let named = |key| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    if ["WAYLAND_DISPLAY", "DISPLAY", "ZED_HEADLESS"]
        .into_iter()
        .any(named)
    {
        return Ok(());
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let display = runtime
        .and_then(|directory| default_display(&directory))
        .context("no display to open a window on: set WAYLAND_DISPLAY or DISPLAY")?;
    // SAFETY: this runs before rexia starts any threads.
    unsafe { std::env::set_var("WAYLAND_DISPLAY", display) };
    Ok(())
}

/// The display Wayland clients use when none is named, if a compositor has its socket there.
fn default_display(runtime: &Path) -> Option<&'static str> {
    const NAME: &str = "wayland-0";
    let socket = std::fs::metadata(runtime.join(NAME)).ok()?;
    socket.file_type().is_socket().then_some(NAME)
}

pub fn run() -> anyhow::Result<()> {
    let options = Options::parse();
    if options.noctalia_template {
        print!("{}", noctalia::template_registration(&template_path()));
        return Ok(());
    }
    name_display()?;
    let path = options
        .config
        .clone()
        .unwrap_or_else(settings::default_path);
    let state_path = options
        .config
        .as_ref()
        .map(|p| p.with_file_name("state.toml"))
        .unwrap_or_else(settings::default_state_path);
    let mut settings = Settings::load(&path)?;
    let mut state = settings::State::load_or_migrate(&state_path, &path)?;
    let save_path = if let Some(server) = &options.server {
        // A one-off server replaces the host list for this run and isn't saved.
        settings.hosts = vec![HostConfig {
            id: "cli".into(),
            label: server.clone(),
            endpoint: server.clone(),
        }];
        state.last_host = None;
        None
    } else {
        Some(path)
    };
    let save_state_path = options.server.is_none().then_some(state_path);
    if let Some(session) = options.session.clone() {
        state.last_session = Some(session);
    }

    let platform = gpui_platform::current_platform(false);
    let font_metrics = crate::ui::fonts::TerminalFontMetrics(platform.text_system());
    gpui::Application::with_platform(platform)
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            cx.set_global(Theme::resolve(&noctalia::load(), &settings.themes));
            gpui_wgpu::set_backdrop_blur_style(crate::compositor_blur::detect());
            cx.set_global(font_metrics);
            // rexia quits when its last window closes.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let opened = open_workspace(
                settings,
                save_path,
                state,
                save_state_path,
                cx,
                |workspace, window, cx| {
                    // The first window sends desktop notifications for all of them.
                    let (notifier, clicks) = Notifier::spawn(None);
                    workspace.set_notifier(notifier, clicks, window, cx);
                },
            );
            if let Err(error) = opened {
                eprintln!("rexia: couldn't open a window: {error:#}");
                cx.quit();
            }
        });
    Ok(())
}

/// Open a workspace window, letting `setup` finish the workspace before it first draws.
pub fn open_workspace(
    settings: Settings,
    save_path: Option<PathBuf>,
    state: settings::State,
    save_state_path: Option<PathBuf>,
    cx: &mut App,
    setup: impl FnOnce(&mut Workspace, &mut gpui::Window, &mut gpui::Context<Workspace>) + 'static,
) -> anyhow::Result<gpui::WindowHandle<Workspace>> {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let window_background = if settings.interface.translucent() {
        gpui::WindowBackgroundAppearance::Blurred
    } else {
        gpui::WindowBackgroundAppearance::Opaque
    };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_background,
            titlebar: Some(TitlebarOptions {
                title: Some("Rexia".into()),
                ..Default::default()
            }),
            app_id: Some("dev.hackr.rexia".into()),
            window_decorations: Some(WindowDecorations::Server),
            window_min_size: Some(size(px(480.), px(320.))),
            ..Default::default()
        },
        |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(
                    settings,
                    save_path,
                    state,
                    save_state_path,
                    true,
                    window,
                    cx,
                );
                setup(&mut workspace, window, cx);
                workspace
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_display_needs_a_socket() {
        let runtime = tempfile::tempdir().unwrap();
        assert_eq!(default_display(runtime.path()), None);
        let path = runtime.path().join("wayland-0");
        std::fs::write(&path, "").unwrap();
        assert_eq!(default_display(runtime.path()), None);
        std::fs::remove_file(&path).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert_eq!(default_display(runtime.path()), Some("wayland-0"));
    }
}
