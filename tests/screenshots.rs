//! Renders rexia's views headlessly against a real Rex server and saves PNGs, so the
//! interface can be checked without a display. Set REXIA_TEST_SERVER to a disposable
//! server; images go to REXIA_SHOT_DIR (default target/screenshots). REXIA_SHOT_THEMES,
//! a comma-separated list of theme names, also renders the workspace in each theme and
//! Settings › Themes.
use gpui::{AppContext as _, HeadlessAppContext, px, size};
use rexia::{
    noctalia,
    rex::{
        client::Identity,
        endpoint::Endpoint,
        host::{Connection, HostCommand, HostHandle, HostModel},
    },
    settings::{HostConfig, Settings},
    themes::ThemeChoice,
    ui::{
        fonts,
        icons::Assets,
        terminal::TerminalPane,
        theme::Theme,
        workspace::{SettingsSection, Workspace},
    },
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

fn wait_for<T>(host: &HostHandle, what: &str, mut check: impl FnMut(&HostModel) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = check(&host.snapshot()) {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        let _ = host.wake.recv_timeout(Duration::from_millis(50));
    }
}

fn shot_dir() -> PathBuf {
    let dir = std::env::var_os("REXIA_SHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/screenshots"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn headless() -> HeadlessAppContext {
    HeadlessAppContext::with_platform(
        Arc::new(gpui_wgpu::CosmicTextSystem::new("DM Sans")),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    )
}

/// Destroys the test's session even when an assertion fails partway.
struct Cleanup {
    host: HostHandle,
    session: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.host.send(HostCommand::Call {
            method: "session.destroy".into(),
            payload: json!({"session_id": self.session}),
            reply: Some(reply),
        });
        let _ = answer.blocking_recv();
    }
}

#[test]
fn terminal_pane_renders_a_live_session() {
    let Ok(address) = std::env::var("REXIA_TEST_SERVER") else {
        eprintln!("skipped: set REXIA_TEST_SERVER to a disposable Rex server");
        return;
    };
    let theme = Theme::from_noctalia(&noctalia::load());
    let host = HostHandle::spawn(
        Endpoint::parse(&address).unwrap(),
        Identity::default(),
        None,
    );
    host.send(HostCommand::TerminalTheme(Some(theme.terminal_theme())));
    wait_for(&host, "connection", |m| {
        (m.connection == Connection::Connected).then_some(())
    });
    let (reply, answer) = tokio::sync::oneshot::channel();
    host.send(HostCommand::CreateSession {
        label: Some("rexia-shot".into()),
        reply: Some(reply),
    });
    let session = answer.blocking_recv().unwrap().unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _cleanup = Cleanup {
        host: host.clone(),
        session: session.clone(),
    };
    let block = wait_for(&host, "terminal", |m| {
        m.view()?
            .active_window()?
            .panes()
            .first()
            .map(|p| p.block_id.clone())
    });

    let mut cx = headless();
    cx.update(|cx| cx.set_global(theme.clone()));
    let font = fonts::default_terminal_font();
    println!("terminal font: {} {}pt", font.family, font.size);
    let window = cx
        .open_window(size(px(960.), px(440.)), |_, cx| {
            cx.new(|cx| TerminalPane::new(host.clone(), session.clone(), block.clone(), font, cx))
        })
        .unwrap();
    cx.run_until_parked();

    let script = concat!(
        "printf '\\033[1mrexia\\033[0m on \\033[38;5;2mRex\\033[0m · ",
        "\\033[31mred\\033[0m \\033[32mgreen\\033[0m \\033[33myellow\\033[0m \\033[34mblue\\033[0m ",
        "\\033[35mmagenta\\033[0m \\033[36mcyan\\033[0m \\033[4munderline\\033[0m \\033[7minverse\\033[0m 界\\n'"
    );
    host.send(HostCommand::Input {
        session_id: session.clone(),
        block_id: block.clone(),
        method: "block.event",
        payload: json!({"session_id": session, "block_id": block,
            "event": {"type": "paste", "payload": {"text": script}}}),
        claim: true,
    });
    host.send(HostCommand::Input {
        session_id: session.clone(),
        block_id: block.clone(),
        method: "client.key",
        payload: json!({"session_id": session, "block_id": block,
            "key": {"key": "enter", "mods": "", "text": "\r", "unshifted_codepoint": 13, "action": "press"}}),
        claim: true,
    });
    let frame = wait_for(&host, "rendered output", |m| {
        let pane = m.panes.get(&block)?.snapshot();
        let frame = pane.frame?;
        let text: Vec<String> = (0..frame.rows as usize)
            .map(|r| frame.line_text(r))
            .collect();
        text.iter()
            .any(|l| l.starts_with("rexia on Rex"))
            .then_some(frame)
    });
    println!(
        "server grid after fitting the pane: {}x{}",
        frame.cols, frame.rows
    );
    // Let the last frames arrive, then draw them.
    std::thread::sleep(Duration::from_millis(300));
    cx.update_window(window.into(), |_, window, _| window.refresh())
        .unwrap();
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).unwrap();
    let path = shot_dir().join("terminal-pane.png");
    image.save(&path).unwrap();
    println!("saved {}", path.display());
    assert!(frame.cols > 80, "the pane asked for its own width");

    drop(_cleanup);
    wait_for(&host, "cleanup", |m| {
        m.session(&session).is_none().then_some(())
    });
}

fn paste_and_run(host: &HostHandle, session: &str, block: &str, line: &str) {
    host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "block.event",
        payload: json!({"session_id": session, "block_id": block,
            "event": {"type": "paste", "payload": {"text": line}}}),
        claim: true,
    });
    host.send(HostCommand::Input {
        session_id: session.into(),
        block_id: block.into(),
        method: "client.key",
        payload: json!({"session_id": session, "block_id": block,
            "key": {"key": "enter", "mods": "", "text": "\r", "unshifted_codepoint": 13, "action": "press"}}),
        claim: true,
    });
}

fn request(host: &HostHandle, method: &str, payload: serde_json::Value) -> serde_json::Value {
    let (reply, answer) = tokio::sync::oneshot::channel();
    host.send(HostCommand::Call {
        method: method.into(),
        payload,
        reply: Some(reply),
    });
    answer.blocking_recv().unwrap().unwrap()
}

#[test]
fn workspace_shows_sessions_tabs_splits_and_floating_panes() {
    let Ok(address) = std::env::var("REXIA_TEST_SERVER") else {
        eprintln!("skipped: set REXIA_TEST_SERVER to a disposable Rex server");
        return;
    };
    let theme = Theme::from_noctalia(&noctalia::load());
    // REXIA_SHOT_SHELL runs that shell in every terminal instead of the login shell.
    if let Ok(shell) = std::env::var("REXIA_SHOT_SHELL") {
        rexia::rex::host::set_startup_command(Some(vec![shell]));
    }
    // Build the scene with a separate connection, as another client would.
    let setup = HostHandle::spawn(
        Endpoint::parse(&address).unwrap(),
        Identity::default(),
        None,
    );
    wait_for(&setup, "connection", |m| {
        (m.connection == Connection::Connected).then_some(())
    });
    let mut sessions = Vec::new();
    for label in ["dotfiles", "website", "rexia"] {
        let (reply, answer) = tokio::sync::oneshot::channel();
        setup.send(HostCommand::CreateSession {
            label: Some(label.into()),
            reply: Some(reply),
        });
        sessions.push(
            answer.blocking_recv().unwrap().unwrap()["session_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    let _cleanup: Vec<Cleanup> = sessions
        .iter()
        .map(|s| Cleanup {
            host: setup.clone(),
            session: s.clone(),
        })
        .collect();
    let session = sessions[2].clone();
    let first = wait_for(&setup, "terminal", |m| {
        (m.selected.as_deref() == Some(&session)).then_some(())?;
        m.view()?
            .active_window()?
            .panes()
            .first()
            .map(|p| p.block_id.clone())
    });
    request(
        &setup,
        "session.new_window",
        json!({"session_id": session, "window_label": "logs",
        "layout": rexia::rex::host::shell_layout_for(true, None), "focus": false}),
    );
    let right = request(
        &setup,
        "session.new_split",
        json!({"session_id": session, "anchor_id": first,
        "direction": "horizontal", "side": "after", "ratio": 0.55, "layout": rexia::rex::host::shell_layout_for(true, None)}),
    );
    let right = right["block_ids"][0].as_str().unwrap().to_owned();
    let below = request(
        &setup,
        "session.new_split",
        json!({"session_id": session, "anchor_id": right,
        "direction": "vertical", "side": "after", "layout": rexia::rex::host::shell_layout_for(true, None)}),
    );
    let below = below["block_ids"][0].as_str().unwrap().to_owned();
    request(
        &setup,
        "session.new_layer",
        json!({"session_id": session, "bounds": [0.56, 0.08, 0.38, 0.36],
        "layout": rexia::rex::host::shell_layout_for(true, None)}),
    );
    request(
        &setup,
        "session.focus_block",
        json!({"session_id": session, "block_id": first}),
    );
    for block in [&first, &right, &below] {
        wait_for(&setup, "a shell prompt", |m| {
            let frame = m.panes.get(block)?.snapshot().frame?;
            (0..frame.rows as usize)
                .any(|r| !frame.line_text(r).trim().is_empty())
                .then_some(())
        });
    }
    // REXIA_SHOT_LOG_REPO puts a repository's recent history in the first pane, from
    // REXIA_SHOT_LOG_REV or HEAD.
    let first_line = match std::env::var("REXIA_SHOT_LOG_REPO") {
        Ok(repo) => {
            let rev = std::env::var("REXIA_SHOT_LOG_REV").unwrap_or_else(|_| "HEAD".into());
            format!(
                "printf '\\033[H\\033[2J'; git -C '{repo}' --no-pager log -n 22 --format='%C(yellow)%h%C(reset) %<(44,trunc)%s' {rev}"
            )
        }
        Err(_) => "printf '\\033[1;32mrexia\\033[0m · a Rex client for Linux\\n'".into(),
    };
    paste_and_run(&setup, &session, &first, &first_line);
    // Status records belong to the process that reported them, so the reporters stay alive.
    // REXIA_SHOT_PROGRAMS runs `claude` and `cargo` from the server's PATH instead, such as
    // stand-ins that report the same way and print something to look at.
    let (asking, working) = if std::env::var_os("REXIA_SHOT_PROGRAMS").is_some() {
        ("claude".to_owned(), "cargo".to_owned())
    } else {
        (
            "sh -c 'printf \"\\033]7501;state=blocked:kind=question:app=claude\\033\\\\\\\\\"; sleep 120'".to_owned(),
            "sh -c 'printf \"\\033]7501;state=working:app=cargo\\033\\\\\\\\\"; sleep 120'".to_owned(),
        )
    };
    paste_and_run(&setup, &session, &right, &asking);
    paste_and_run(&setup, &session, &below, &working);
    let settings = Settings {
        hosts: vec![HostConfig {
            id: "test".into(),
            label: "workstation".into(),
            endpoint: address.clone(),
        }],
        ..Default::default()
    };
    let state = rexia::settings::State {
        last_host: Some("test".into()),
        last_session: Some(session.clone()),
        ..Default::default()
    };
    let mut cx = headless();
    cx.update(|cx| cx.set_global(theme.clone()));
    let window = cx
        .open_window(size(px(1440.), px(860.)), |window, cx| {
            cx.new(|cx| Workspace::new(settings, None, state, None, false, window, cx))
        })
        .unwrap();
    let workspace = window;
    let host = cx.update(|cx| workspace.read(cx).unwrap().host().handle.clone());
    // Wait until every pane of the shown tab streams and the program reports have arrived.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.update(|cx| {
            workspace
                .update(cx, |ws, window, cx| {
                    ws.sync(window, cx);
                    window.refresh();
                })
                .unwrap()
        });
        cx.run_until_parked();
        let model = host.snapshot();
        let ready = model
            .view()
            .and_then(|v| v.active_window())
            .is_some_and(|w| {
                let panes = w.panes();
                panes.len() == 4
                    && panes.iter().all(|p| {
                        model
                            .panes
                            .get(&p.block_id)
                            .is_some_and(|h| h.snapshot().frame.is_some())
                    })
            })
            && model.blocks.get(&right).and_then(|b| b.status()).is_some()
            && model.blocks.get(&below).and_then(|b| b.status()).is_some();
        if ready {
            break;
        }
        if Instant::now() >= deadline {
            let window = model.view().and_then(|v| v.active_window());
            panic!(
                "the workspace never showed all panes: selected={:?} wanted={session} connection={:?} panes={:?} streaming={:?} right={:?} below={:?}",
                model.selected,
                model.connection,
                window.map(|w| w.panes().len()),
                window.map(|w| w
                    .panes()
                    .iter()
                    .map(|p| model
                        .panes
                        .get(&p.block_id)
                        .map(|h| (h.snapshot().status, h.snapshot().frame.is_some())))
                    .collect::<Vec<_>>()),
                model.blocks.get(&right).map(|b| b.records.clone()),
                model.blocks.get(&below).map(|b| b.records.clone()),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(400));
    cx.update(|cx| {
        workspace
            .update(cx, |ws, window, cx| {
                ws.sync(window, cx);
                window.refresh();
            })
            .unwrap()
    });
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).unwrap();
    let path = shot_dir().join("workspace.png");
    image.save(&path).unwrap();
    println!("saved {}", path.display());

    let themes = std::env::var("REXIA_SHOT_THEMES").unwrap_or_default();
    let themes: Vec<&str> = themes
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let capture = |cx: &mut HeadlessAppContext, name: &str| {
        // Panes take a new theme from their stream, so give them a moment to redraw.
        for _ in 0..6 {
            cx.update(|cx| {
                workspace
                    .update(cx, |ws, window, cx| {
                        ws.sync(window, cx);
                        window.refresh();
                    })
                    .unwrap()
            });
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(150));
        }
        let image = cx.capture_screenshot(window.into()).unwrap();
        let path = shot_dir().join(format!("{name}.png"));
        image.save(&path).unwrap();
        println!("saved {}", path.display());
    };
    let choose = |cx: &mut HeadlessAppContext, choice: ThemeChoice| {
        cx.update(|cx| {
            workspace
                .update(cx, |ws, _, cx| {
                    ws.update_settings(|s| s.themes = choice, cx)
                })
                .unwrap()
        });
    };
    for name in &themes {
        assert!(
            rexia::themes::find(name).is_some(),
            "no theme called {name}"
        );
        choose(
            &mut cx,
            ThemeChoice {
                interface: Some((*name).into()),
                terminal: Some((*name).into()),
                ..Default::default()
            },
        );
        let file = name.to_lowercase().replace(' ', "-");
        capture(&mut cx, &format!("workspace-{file}"));
    }
    if let Some(first) = themes.first() {
        // Settings › Themes with the terminal on a theme and the interface on Noctalia.
        choose(
            &mut cx,
            ThemeChoice {
                interface: None,
                terminal: Some((*first).into()),
                ..Default::default()
            },
        );
        cx.update(|cx| {
            workspace
                .update(cx, |ws, window, cx| {
                    ws.open_settings(window, cx);
                    ws.show_settings_section(SettingsSection::Themes, window, cx);
                })
                .unwrap()
        });
        capture(&mut cx, "settings-themes");
    }
}
