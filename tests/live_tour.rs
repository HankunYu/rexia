//! Renders the main surfaces against a scene with several sessions, tabs, splits and a
//! floating pane, for reviewing the interface's look. Set REXIA_TEST_SERVER to a disposable
//! server; images go to REXIA_SHOT_DIR (default target/screenshots).
mod common;

use common::{Harness, Sessions};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
use rexia::ui::workspace::SettingsSection;
use rexia::{
    rex::host::{HostCommand, shell_layout},
    settings::{PaneHeaders, Settings, SidebarBehavior, SidebarEdge},
};
use serde_json::{Value, json};

fn run_in(h: &mut Harness, session: &str, block: &str, line: &str) {
    h.host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "block.event",
        payload: json!({"session_id": session, "block_id": block,
            "event": {"type": "paste", "payload": {"text": line}}}),
        claim: true,
    });
    h.host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "client.key",
        payload: json!({"session_id": session, "block_id": block,
            "key": {"key": "enter", "mods": "", "text": "\r", "unshifted_codepoint": 13, "action": "press"}}),
        claim: true,
    });
}

/// Sessions with a few tabs each; the last one has splits and a floating pane.
fn build_scene(sessions: &mut Sessions) -> String {
    let host = sessions.host.clone();
    for (label, tabs) in [("api", &["server", "logs"][..]), ("docs", &["notes"][..])] {
        let session = sessions.add(label);
        for tab in tabs {
            common::request(
                &host,
                "session.new_window",
                json!({"session_id": session, "window_label": tab,
                    "layout": shell_layout(), "focus": false}),
            )
            .unwrap();
        }
    }
    let session = sessions.add("rexia-build");
    common::request(
        &host,
        "session.new_window",
        json!({"session_id": session, "window_label": "logs",
            "layout": shell_layout(), "focus": false}),
    )
    .unwrap();
    session
}

fn split_scene(h: &mut Harness, session: &str) -> Vec<String> {
    let first = h.wait("the first pane", |m| {
        (m.selected.as_deref() == Some(session)).then_some(())?;
        m.view()?
            .active_window()?
            .panes()
            .first()
            .map(|p| p.block_id.clone())
    });
    let split = |h: &mut Harness, anchor: &str, direction: &str, ratio: f64| {
        common::request(
            &h.host,
            "session.new_split",
            json!({"session_id": session, "anchor_id": anchor, "direction": direction,
                "side": "after", "ratio": ratio, "layout": shell_layout()}),
        )
        .unwrap()["block_ids"][0]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let right = split(h, &first, "horizontal", 0.55);
    let below = split(h, &right, "vertical", 0.5);
    common::request(
        &h.host,
        "session.new_layer",
        json!({"session_id": session, "bounds": [0.56, 0.08, 0.38, 0.36],
            "layout": shell_layout()}),
    )
    .unwrap();
    common::request(
        &h.host,
        "session.focus_block",
        json!({"session_id": session, "block_id": first}),
    )
    .unwrap();
    let blocks = vec![first, right, below];
    for block in &blocks {
        h.wait("a shell prompt", |m| {
            let frame = m.panes.get(block)?.snapshot().frame?;
            (0..frame.rows as usize)
                .any(|r| !frame.line_text(r).trim().is_empty())
                .then_some(())
        });
    }
    run_in(
        h,
        session,
        &blocks[0],
        "printf '\\033[1;32mrexia\\033[0m · a Rex client for Linux\\n'",
    );
    run_in(
        h,
        session,
        &blocks[1],
        "sh -c 'printf \"\\033]7501;state=blocked:kind=question:app=claude\\033\\\\\\\\\"; sleep 120'",
    );
    run_in(
        h,
        session,
        &blocks[2],
        "sh -c 'printf \"\\033]7501;state=working:app=cargo\\033\\\\\\\\\"; sleep 120'",
    );
    blocks
}

fn click(h: &mut Harness, key: &str) {
    let at = h.wait_ui(key, |ws| ws.element_bounds(key)).center();
    h.input(PlatformInput::MouseDown(MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }));
    h.input(PlatformInput::MouseUp(MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 1,
    }));
}

fn open(address: &str, session: &str, minimal: bool) -> Harness {
    let mut settings: Settings = common::test_settings(address);
    if minimal {
        let interface = &mut settings.interface;
        interface.sidebar_edge = SidebarEdge::Left;
        interface.sidebar_behavior = SidebarBehavior::Always;
        interface.pane_headers = PaneHeaders::Hidden;
    }
    Harness::open_with(settings, common::test_state(session), 1280., 800.)
}

#[test]
fn tour_of_the_main_surfaces() {
    let Some(address) = common::server() else {
        return;
    };
    let control = common::connect(&address);
    let mut sessions = Sessions {
        host: control,
        ids: Vec::new(),
    };
    let session = build_scene(&mut sessions);

    let mut h = open(&address, &session, false);
    let blocks = split_scene(&mut h, &session);
    h.wait("program reports", |m| {
        (m.blocks.get(&blocks[1])?.status().is_some()
            && m.blocks.get(&blocks[2])?.status().is_some())
        .then_some(())
    });
    h.screenshot("tour-main");
    let tab = h.wait("the shown tab", |m| {
        Some(m.view()?.active_window()?.id().to_owned())
    });
    let at = h.wait_ui("its sidebar row", |ws| {
        ws.element_bounds(&format!("side-tab:{tab}"))
    });
    let window = h.window;
    h.cx.update(|cx| {
        window
            .update(cx, |ws, _, cx| {
                ws.open_tab_menu(tab.clone(), at.center(), cx)
            })
            .unwrap()
    });
    h.screenshot("tour-menu");
    h.press("escape");
    h.run("client.palette.toggle", Value::Null);
    h.screenshot("tour-palette");
    h.press("escape");
    h.run("client.settings", Value::Null);
    h.screenshot("tour-settings");
    // A slider jumps where it's pressed and follows a drag to its stops.
    let track = h.wait_ui("the sidebar text slider", |ws| {
        ws.element_bounds("slider:sidebar-text-size")
    });
    let y = track.center().y;
    let at = |x| gpui::point(x, y);
    h.input(PlatformInput::MouseDown(MouseDownEvent {
        position: at(track.left() + gpui::px(2.)),
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }));
    assert_eq!(
        h.workspace(|ws| ws.settings.interface.sidebar_text_size),
        rexia::settings::SidebarTextSize::Small
    );
    h.input(PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position: at(track.right() + gpui::px(40.)),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    }));
    h.input(PlatformInput::MouseUp(MouseUpEvent {
        position: at(track.right() + gpui::px(40.)),
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 1,
    }));
    assert_eq!(
        h.workspace(|ws| ws.settings.interface.sidebar_text_size),
        rexia::settings::SidebarTextSize::Large
    );
    click(&mut h, "setting-choice:tab-icon-color");
    h.screenshot("tour-settings-choice");
    h.press("escape");
    for (section, name) in [
        (SettingsSection::Notifications, "notifications"),
        (SettingsSection::Terminal, "terminal"),
        (SettingsSection::Hosts, "hosts"),
    ] {
        h.run("client.settings", Value::Null);
        let window = h.window;
        h.cx.update(|cx| {
            window
                .update(cx, |ws, window, cx| {
                    ws.show_settings_section(section, window, cx)
                })
                .unwrap()
        });
        h.screenshot(&format!("tour-settings-{name}"));
        h.press("escape");
    }
    drop(h);

    let mut h = open(&address, &session, true);
    h.wait("the scene", |m| {
        (m.view()?.active_window()?.panes().len() == 4).then_some(())
    });
    h.screenshot("tour-minimal");

    // The sidebar's foot adds a host and a session, as Rex's does.
    click(&mut h, "sidebar-add-host");
    h.wait_ui("the Add Host dialog", |ws| ws.has_dialog().then_some(()));
    h.press("escape");
    let before = h.host.snapshot().sessions.len();
    click(&mut h, "sidebar-new-session");
    let created = h.wait("a new session", |m| {
        (m.sessions.len() > before).then(|| m.selected.clone())?
    });
    sessions.track(created);
}
