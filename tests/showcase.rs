//! Renders randomized screenshots for rexia.app. Each draws its own theme, corner radius,
//! borders, fonts, sidebar edge, pane style and layout, and runs different programs on a
//! sample project, so the gallery shows what the settings can do.
//!
//! REXIA_TEST_SERVER names a disposable Rex server. The panes get this test's PATH, which
//! must hold bash with readline and the programs: btop, nvim, bat, eza, fastfetch, cbonsai,
//! glow, hexyl, jq, yazi, python3 and git. `nix run .#showcase` provides all of this.
//! REXIA_SHOWCASE_SEED picks the draw (default: the clock) and REXIA_SHOWCASE_COUNT how
//! many shots (default 6). Writes showcase-N.png and showcase.json, the choices behind each
//! shot, to REXIA_SHOT_DIR (default target/screenshots). Fonts that fontconfig can't find
//! are left out of the draw.
use gpui::{AppContext as _, HeadlessAppContext, px, size};
use rexia::{
    noctalia::NoctaliaTheme,
    rex::{
        client::Identity,
        endpoint::Endpoint,
        host::{Connection, HostCommand, HostHandle, HostModel, shell_layout_for},
        stream::CursorShape,
    },
    settings::{
        FadeInactive, HostConfig, InterfaceSettings, PaneHeaders, PaneStyle, Settings, SidebarEdge,
        SidebarTextSize, TerminalSettings,
    },
    themes::ThemeChoice,
    ui::{fonts, icons::Assets, theme::Theme, workspace::Workspace},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const WIDTH: f32 = 1440.;
const HEIGHT: f32 = 860.;

const DARK_THEMES: &[&str] = &[
    "Everforest Dark Med",
    "Nord",
    "Oxocarbon",
    "Poimandres",
    "Vesper",
    "Melange Dark",
    "Kanso Ink",
    "Flexoki Dark",
    "Night Owl",
    "Ayu Mirage",
    "Nightfox",
    "Carbonfox",
    "Moonfly",
    "Monokai Pro Spectrum",
    "Rose Pine",
    "Catppuccin Macchiato",
    "Kanagawa Dragon",
    "Gruvbox Material Dark",
    "Iceberg Dark",
    "TokyoNight Moon",
];
const LIGHT_THEMES: &[&str] = &[
    "Rose Pine Dawn",
    "Everforest Light Med",
    "Flexoki Light",
    "Kanso Pearl",
    "Ayu Light",
    "Dawnfox",
];
const RADII: &[f32] = &[0.0, 0.6, 1.0, 1.6, 2.2, 3.0];
const UI_FONTS: &[&str] = &["Inter", "Geist", "IBM Plex Sans", "Rubik", "DM Sans"];
const MONO_FONTS: &[&str] = &[
    "JetBrains Mono",
    "Iosevka",
    "Geist Mono",
    "IBM Plex Mono",
    "Maple Mono",
    "Monaspace Neon",
    "Monaspace Argon",
    "Victor Mono",
    "CommitMono",
    "Lilex",
];
/// What each pane runs: bash with the showcase prompt, this test's PATH, and its own home.
const LAUNCHER: &str = r#"#!/bin/sh
export PATH='{path}' SHOWCASE_PATH='{path}' HOME='{home}' GLAMOUR_STYLE='{glamour}'
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache"
export XDG_DATA_HOME="$HOME/.local/share" XDG_STATE_HOME="$HOME/.local/state"
exec bash --rcfile '{rc}' -i
"#;
const SESSIONS: &[&str] = &[
    "tidepool", "homelab", "notes", "infra", "garden", "research", "dotfiles", "blog",
];

const TAB_LABELS: &[&str] = &["dev", "sensors", "review", "monitor", "tide", "main"];

/// A program a pane runs: the line typed at the prompt, lines typed into it afterwards,
/// whether it needs a large pane, and how long it takes to finish drawing. The fixture's
/// bashrc and configs keep the lines short.
struct Program {
    name: &'static str,
    run: &'static str,
    then: &'static [&'static str],
    large: bool,
    settle_ms: u64,
}

const fn program(name: &'static str, run: &'static str, large: bool, settle_ms: u64) -> Program {
    Program {
        name,
        run,
        then: &[],
        large,
        settle_ms,
    }
}

const PROGRAMS: &[Program] = &[
    program("btop", "btop", true, 2500),
    program("nvim", "nvim tidepool/sensors.py", false, 1200),
    program("bat", "bat src/reading.rs", false, 400),
    program("eza", "eza --tree --git", false, 400),
    program("git log", "git lg", false, 400),
    program("git diff", "git diff -U1", false, 400),
    program("fastfetch", "fastfetch", false, 800),
    program("cbonsai", "cbonsai -p -s 3 -M 8", false, 600),
    program("glow", "glow README.md", false, 800),
    program("hexyl", "hexyl -n 160 assets/icon.png", false, 400),
    program("jq", "jq .tide data/readings.json", false, 400),
    program("yazi", "yazi", true, 1500),
    Program {
        name: "python",
        run: "python3 -q",
        then: &[
            "import json, statistics",
            "data = json.load(open('data/readings.json'))",
            "levels = [r['value'] for r in data['readings']][:4]",
            "levels",
            "round(statistics.mean(levels), 2)",
        ],
        large: false,
        settle_ms: 600,
    },
];

/// How a tab's panes are arranged, as splits off the first pane.
#[derive(Clone, Copy, Debug)]
enum Layout {
    /// Two panes side by side, the first wider.
    Pair,
    /// A wide pane on the left, two stacked on the right.
    MainStack,
    /// Four panes in a grid.
    Grid,
    /// One pane with a floating pane over it.
    Floating,
    /// A tall pane above two.
    TopTwo,
}

impl Layout {
    /// Whether the first pane is large enough for programs that need room.
    fn roomy_first_pane(self) -> bool {
        !matches!(self, Layout::Grid)
    }
}

const LAYOUTS: &[Layout] = &[
    Layout::Pair,
    Layout::MainStack,
    Layout::Grid,
    Layout::Floating,
    Layout::TopTwo,
];

/// SplitMix64: small, seedable, and the same draw on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn shuffled<T: Clone>(&mut self, items: &[T]) -> Vec<T> {
        let mut items = items.to_vec();
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
        items
    }
}

/// Hands out items in shuffled rounds, so shots repeat one only after using them all.
struct Deck<T: Clone> {
    items: Vec<T>,
    left: Vec<T>,
}

impl<T: Clone> Deck<T> {
    fn new(items: &[T]) -> Self {
        Self {
            items: items.to_vec(),
            left: Vec::new(),
        }
    }

    fn draw(&mut self, rng: &mut Rng) -> T {
        self.draw_where(rng, |_| true)
    }

    /// The next item that fits, leaving the ones that don't for later draws. Something in
    /// the deck must fit.
    fn draw_where(&mut self, rng: &mut Rng, fits: impl Fn(&T) -> bool) -> T {
        loop {
            if let Some(i) = self.left.iter().rposition(&fits) {
                return self.left.remove(i);
            }
            let mut round = rng.shuffled(&self.items);
            round.append(&mut self.left);
            self.left = round;
        }
    }
}

/// Everything a shot draws, in rounds so the gallery varies before it repeats.
struct Draws {
    rng: Rng,
    dark: Deck<&'static str>,
    light: Deck<&'static str>,
    radii: Deck<f32>,
    ui_fonts: Deck<&'static str>,
    mono_fonts: Deck<&'static str>,
    edges: Deck<SidebarEdge>,
    layouts: Deck<Layout>,
    programs: Deck<usize>,
    large_turns: Deck<bool>,
}

impl Draws {
    fn new(seed: u64, ui_fonts: &[&'static str], mono_fonts: &[&'static str]) -> Self {
        Self {
            rng: Rng(seed),
            dark: Deck::new(DARK_THEMES),
            light: Deck::new(LIGHT_THEMES),
            radii: Deck::new(RADII),
            ui_fonts: Deck::new(ui_fonts),
            mono_fonts: Deck::new(mono_fonts),
            edges: Deck::new(&[
                SidebarEdge::Left,
                SidebarEdge::Top,
                SidebarEdge::Right,
                SidebarEdge::Bottom,
            ]),
            layouts: Deck::new(LAYOUTS),
            programs: Deck::new(&(0..PROGRAMS.len()).collect::<Vec<_>>()),
            large_turns: Deck::new(&[true, false]),
        }
    }

    fn look(&mut self, light: bool) -> Look {
        let rng = &mut self.rng;
        Look {
            theme: if light {
                self.light.draw(rng)
            } else {
                self.dark.draw(rng)
            },
            radius: self.radii.draw(rng),
            borders: rng.chance(60),
            border_width: if rng.chance(30) { 2. } else { 1. },
            ui_font: self.ui_fonts.draw(rng),
            mono_font: self.mono_fonts.draw(rng),
            font_size: *rng.pick(&[10.5, 11., 11.5, 12.]),
            line_height: *rng.pick(&[1.0, 1.1, 1.2]),
            padding: *rng.pick(&[8., 12., 16., 20.]),
            edge: self.edges.draw(rng),
            pane_style: *rng.pick(&[PaneStyle::Comfortable, PaneStyle::Compact]),
            pane_headers: if rng.chance(25) {
                PaneHeaders::Hidden
            } else {
                PaneHeaders::Always
            },
            fade: *rng.pick(&[
                FadeInactive::Off,
                FadeInactive::Surface,
                FadeInactive::Content,
            ]),
            cursor: *rng.pick(&[CursorShape::Block, CursorShape::Bar, CursorShape::Underline]),
            sidebar_text: *rng.pick(&[
                SidebarTextSize::Small,
                SidebarTextSize::Medium,
                SidebarTextSize::Large,
            ]),
        }
    }

    fn program(&mut self) -> &'static Program {
        &PROGRAMS[self.programs.draw(&mut self.rng)]
    }

    /// Different programs for each pane. Programs that need room go in a roomy first pane,
    /// which gets one every other time.
    fn programs_for(&mut self, layout: Layout, panes: usize) -> Vec<&'static Program> {
        let roomy = layout.roomy_first_pane();
        let want_large = roomy && self.large_turns.draw(&mut self.rng);
        let mut chosen: Vec<usize> = Vec::new();
        for pane in 0..panes {
            let large_ok = pane == 0 && roomy;
            let must_be_large = pane == 0 && want_large;
            chosen.push(self.programs.draw_where(&mut self.rng, |&i| {
                let large = PROGRAMS[i].large;
                !chosen.contains(&i) && (!large || large_ok) && (large || !must_be_large)
            }));
        }
        chosen.iter().map(|&i| &PROGRAMS[i]).collect()
    }
}

fn installed(families: &[&'static str]) -> Vec<&'static str> {
    families
        .iter()
        .copied()
        .filter(|family| !fonts::faces(family).is_empty())
        .collect()
}

fn wait_for<T>(host: &HostHandle, what: &str, mut check: impl FnMut(&HostModel) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = check(&host.snapshot()) {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        let _ = host.wake.recv_timeout(Duration::from_millis(50));
    }
}

fn request(host: &HostHandle, method: &str, payload: Value) -> Value {
    let (reply, answer) = tokio::sync::oneshot::channel();
    host.send(HostCommand::Call {
        method: method.into(),
        payload,
        reply: Some(reply),
    });
    answer.blocking_recv().unwrap().unwrap()
}

fn type_line(host: &HostHandle, session: &str, block: &str, line: &str) {
    host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "block.event",
        payload: json!({"session_id": session, "block_id": block,
            "event": {"type": "paste", "payload": {"text": line}}}),
        claim: false,
    });
    host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "client.key",
        payload: json!({"session_id": session, "block_id": block,
            "key": {"key": "enter", "mods": "", "text": "\r", "unshifted_codepoint": 13, "action": "press"}}),
        claim: false,
    });
}

fn screen_text(model: &HostModel, block: &str) -> Option<String> {
    let frame = model.panes.get(block)?.snapshot().frame?;
    Some(
        (0..frame.rows as usize)
            .map(|r| frame.line_text(r))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Waits for the shell's prompt, then starts the program.
fn run(host: &HostHandle, session: &str, block: &str, program: &Program) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !screen_text(&host.snapshot(), block).is_some_and(|text| text.contains('❯')) {
        assert!(
            Instant::now() < deadline,
            "no prompt in {block}; it shows:\n{:?}",
            screen_text(&host.snapshot(), block)
        );
        let _ = host.wake.recv_timeout(Duration::from_millis(50));
    }
    type_line(host, session, block, program.run);
    for line in program.then {
        std::thread::sleep(Duration::from_millis(250));
        type_line(host, session, block, line);
    }
}

fn label_tab(host: &HostHandle, session: &str, window: &str, label: &str) {
    request(
        host,
        "session.set_window_label",
        json!({"session_id": session, "window_id": window, "label": label}),
    );
}

fn split(host: &HostHandle, session: &str, anchor: &str, direction: &str, ratio: f32) -> String {
    let reply = request(
        host,
        "session.new_split",
        json!({"session_id": session, "anchor_id": anchor, "direction": direction,
            "side": "after", "ratio": ratio, "layout": shell_layout_for(true, None)}),
    );
    reply["block_ids"][0].as_str().unwrap().to_owned()
}

/// Arranges the tab whose only pane is `first` and returns every pane, first included.
fn arrange(host: &HostHandle, session: &str, first: &str, layout: Layout) -> Vec<String> {
    let first = first.to_owned();
    match layout {
        Layout::Pair => {
            let right = split(host, session, &first, "horizontal", 0.4);
            vec![first, right]
        }
        Layout::MainStack => {
            let right = split(host, session, &first, "horizontal", 0.4);
            let below = split(host, session, &right, "vertical", 0.5);
            vec![first, right, below]
        }
        Layout::Grid => {
            let right = split(host, session, &first, "horizontal", 0.5);
            let below_left = split(host, session, &first, "vertical", 0.5);
            let below_right = split(host, session, &right, "vertical", 0.5);
            vec![first, right, below_left, below_right]
        }
        Layout::Floating => {
            // Floating panes made directly start the login shell, so float a split instead.
            let floating = split(host, session, &first, "horizontal", 0.5);
            request(
                host,
                "session.float_block",
                json!({"session_id": session, "block_id": floating, "bounds": [0.5, 0.1, 0.44, 0.5]}),
            );
            vec![first, floating]
        }
        Layout::TopTwo => {
            let below = split(host, session, &first, "vertical", 0.4);
            let below_right = split(host, session, &below, "horizontal", 0.5);
            vec![first, below, below_right]
        }
    }
}

struct Look {
    theme: &'static str,
    radius: f32,
    borders: bool,
    border_width: f32,
    ui_font: &'static str,
    mono_font: &'static str,
    font_size: f32,
    line_height: f32,
    padding: f32,
    edge: SidebarEdge,
    pane_style: PaneStyle,
    pane_headers: PaneHeaders,
    fade: FadeInactive,
    cursor: CursorShape,
    sidebar_text: SidebarTextSize,
}

impl Look {
    fn noctalia(&self) -> NoctaliaTheme {
        let mut noctalia = NoctaliaTheme::default();
        let shell = &mut noctalia.shell;
        shell.font_family = self.ui_font.into();
        shell.corner_radius_scale = self.radius;
        shell.panel_borders = self.borders;
        shell.panel_border_width = self.border_width;
        shell.card_borders = self.borders;
        shell.button_borders = self.borders;
        shell.input_borders = self.borders;
        shell.popup_borders = self.borders;
        noctalia
    }

    fn settings(&self, address: &str, session: &str, shell: &str) -> Settings {
        Settings {
            hosts: vec![HostConfig {
                id: "showcase".into(),
                label: "workstation".into(),
                endpoint: address.into(),
            }],
            themes: ThemeChoice {
                interface: Some(self.theme.into()),
                terminal: Some(self.theme.into()),
                ..Default::default()
            },
            interface: InterfaceSettings {
                sidebar_edge: self.edge,
                pane_style: self.pane_style,
                pane_headers: self.pane_headers,
                fade_inactive: self.fade,
                sidebar_text_size: self.sidebar_text,
                ..Default::default()
            },
            terminal: TerminalSettings {
                font_family: Some(self.mono_font.into()),
                font_size: Some(self.font_size),
                line_height: self.line_height,
                padding_x: self.padding,
                padding_y: (self.padding * 0.75).round(),
                cursor_style: self.cursor,
                // The workspace applies this to every terminal it or Rex starts from now on.
                startup_command: shell.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn describe(&self) -> Value {
        json!({
            "theme": self.theme,
            "corner_radius_scale": self.radius,
            "borders": self.borders,
            "border_width": self.border_width,
            "interface_font": self.ui_font,
            "terminal_font": self.mono_font,
            "terminal_font_size": self.font_size,
            "line_height": self.line_height,
            "padding": self.padding,
            "sidebar_edge": format!("{:?}", self.edge),
            "pane_style": format!("{:?}", self.pane_style),
            "pane_headers": format!("{:?}", self.pane_headers),
            "fade_inactive": format!("{:?}", self.fade),
            "cursor": format!("{:?}", self.cursor),
        })
    }
}

/// Destroys a shot's sessions even when an assertion fails partway.
struct Cleanup {
    host: HostHandle,
    sessions: Vec<String>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for session in &self.sessions {
            let (reply, answer) = tokio::sync::oneshot::channel();
            self.host.send(HostCommand::Call {
                method: "session.destroy".into(),
                payload: json!({"session_id": session}),
                reply: Some(reply),
            });
            let _ = answer.blocking_recv();
        }
    }
}

fn shot_dir() -> PathBuf {
    let dir = std::env::var_os("REXIA_SHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/screenshots"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn showcase_renders_randomized_looks() {
    let Ok(address) = std::env::var("REXIA_TEST_SERVER") else {
        eprintln!("skipped: set REXIA_TEST_SERVER to a disposable Rex server");
        return;
    };
    let seed = std::env::var("REXIA_SHOWCASE_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        });
    let count: usize = std::env::var("REXIA_SHOWCASE_COUNT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6);
    println!("showcase seed {seed}");

    // Shells start with the server's login environment, so a launcher gives them this PATH
    // and a home of their own for the sample project and the programs' settings.
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/showcase/bashrc");
    let home = shot_dir().join("showcase-home");
    std::fs::create_dir_all(&home).unwrap();
    let launcher = shot_dir().join("showcase-shell");
    let write_launcher = |light: bool| {
        let script = LAUNCHER
            .replace("{path}", &std::env::var("PATH").unwrap_or_default())
            .replace("{home}", &home.display().to_string())
            .replace("{rc}", &fixture.display().to_string())
            .replace("{glamour}", if light { "light" } else { "dark" });
        std::fs::write(&launcher, script).unwrap();
        std::fs::set_permissions(
            &launcher,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        rexia::rex::host::set_startup_command(Some(vec![launcher.display().to_string()]));
    };

    let ui_fonts = installed(UI_FONTS);
    let mono_fonts = installed(MONO_FONTS);
    assert!(
        !ui_fonts.is_empty() && !mono_fonts.is_empty(),
        "no showcase fonts installed"
    );

    let mut draws = Draws::new(seed, &ui_fonts, &mono_fonts);
    // One shot in four is light.
    let light_shot = draws.rng.below(count.clamp(1, 4));

    let setup = HostHandle::spawn(
        Endpoint::parse(&address).unwrap(),
        Identity::default(),
        None,
    );
    wait_for(&setup, "connection", |m| {
        (m.connection == Connection::Connected).then_some(())
    });

    let mut manifest = Vec::new();
    for index in 0..count {
        let is_light = index % 4 == light_shot;
        write_launcher(is_light);
        let look = draws.look(is_light);
        let layout = draws.layouts.draw(&mut draws.rng);
        println!("shot {}: {}, {layout:?}", index + 1, look.theme);

        // Two or three sessions in the sidebar; the last is shown.
        let names = draws.rng.shuffled(SESSIONS);
        let names = &names[..2 + draws.rng.below(2)];
        let mut cleanup = Cleanup {
            host: setup.clone(),
            sessions: Vec::new(),
        };
        let mut firsts = Vec::new();
        for name in names {
            let (reply, answer) = tokio::sync::oneshot::channel();
            setup.send(HostCommand::CreateSession {
                label: Some((*name).into()),
                reply: Some(reply),
            });
            let id = answer.blocking_recv().unwrap().unwrap()["session_id"]
                .as_str()
                .unwrap()
                .to_owned();
            cleanup.sessions.push(id.clone());
            let (first, window) = wait_for(&setup, "the session's first pane", |m| {
                let window = m.views.get(&id)?.windows.first()?;
                let pane = window.panes().first()?.block_id.clone();
                Some((pane, window.window_id.clone()?))
            });
            firsts.push((id, first, window));
        }
        let (session, first, first_window) = firsts.last().unwrap().clone();

        // A second tab running something else, so the tab bar has company.
        let other_tab = request(
            &setup,
            "session.new_window",
            json!({"session_id": session, "window_label": *draws.rng.pick(&["build", "logs", "docs", "scratch"]),
                "layout": shell_layout_for(true, None), "focus": false}),
        );
        let panes = arrange(&setup, &session, &first, layout);
        request(
            &setup,
            "session.focus_block",
            json!({"session_id": session, "block_id": first}),
        );

        let chosen = draws.programs_for(layout, panes.len());
        // The other sessions run something too, and their tabs are named after it. This
        // client doesn't stream their screens, so type without waiting for a prompt: the shell
        // reads the line once it starts.
        for (other_session, block, window) in &firsts[..firsts.len() - 1] {
            let program = draws.program();
            label_tab(&setup, other_session, window, program.name);
            type_line(&setup, other_session, block, program.run);
        }
        label_tab(&setup, &session, &first_window, draws.rng.pick(TAB_LABELS));
        if let Some(block) = other_tab["block_ids"][0].as_str() {
            let program = draws.program();
            type_line(&setup, &session, block, program.run);
        }

        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui_wgpu::CosmicTextSystem::new(look.ui_font)),
            Arc::new(Assets),
            gpui_platform::current_headless_renderer,
        );
        let theme = Theme::resolve(
            &look.noctalia(),
            &ThemeChoice {
                interface: Some(look.theme.into()),
                terminal: Some(look.theme.into()),
                ..Default::default()
            },
        );
        cx.update(|cx| cx.set_global(theme));
        let settings = look.settings(&address, &session, &launcher.display().to_string());
        let window = cx
            .open_window(size(px(WIDTH), px(HEIGHT)), |window, cx| {
                cx.new(|cx| {
                    let state = rexia::settings::State {
                        last_host: Some("test".into()),
                        last_session: Some(session.clone()),
                        ..Default::default()
                    };
                    Workspace::new(settings, None, state, None, false, window, cx)
                })
            })
            .unwrap();
        let host = cx.update(|cx| window.read(cx).unwrap().host().handle.clone());
        let pump = |cx: &mut HeadlessAppContext| {
            cx.update(|cx| {
                window
                    .update(cx, |ws, window, cx| {
                        ws.sync(window, cx);
                        window.refresh();
                    })
                    .unwrap()
            });
            cx.run_until_parked();
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            pump(&mut cx);
            let model = host.snapshot();
            let ready = model
                .view()
                .and_then(|v| v.active_window())
                .is_some_and(|w| {
                    w.panes().len() == panes.len()
                        && panes
                            .iter()
                            .all(|p| screen_text(&model, p).is_some_and(|t| !t.trim().is_empty()))
                });
            if ready {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shot {index} never showed its panes"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        // Start the programs once the panes have their final sizes, so they draw for them.
        let mut shown = Vec::new();
        let mut settle = 0;
        for (pane, program) in panes.iter().zip(&chosen) {
            run(&setup, &session, pane, program);
            shown.push(program.name);
            settle = settle.max(program.settle_ms);
        }
        let until = Instant::now() + Duration::from_millis(settle + 800);
        while Instant::now() < until {
            pump(&mut cx);
            std::thread::sleep(Duration::from_millis(150));
        }
        let image = cx.capture_screenshot(window.into()).unwrap();
        let file = format!("showcase-{}.png", index + 1);
        let path = shot_dir().join(&file);
        image.save(&path).unwrap();
        println!(
            "saved {} ({}, {layout:?}, {shown:?})",
            path.display(),
            look.theme
        );

        let mut entry = look.describe();
        entry["file"] = json!(file);
        entry["layout"] = json!(format!("{layout:?}"));
        entry["programs"] = json!(shown);
        manifest.push(entry);
        cx.update(|cx| cx.quit());
        drop(cleanup);
    }

    let manifest = json!({"seed": seed, "shots": manifest});
    let path = shot_dir().join("showcase.json");
    std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    println!("saved {}", path.display());
}
