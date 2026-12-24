//! Finished programs in the activity list: they stay after their pane has been looked at,
//! go when cleared or too old, stay gone across a restart, and come back when the program
//! reports again. Runs against a real Rex server named by REXIA_TEST_SERVER.
mod common;

use common::{Harness, Sessions, focused_text};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
use rexia::{
    rex::{
        activity::{ProgramState, StatusRecord},
        host::HostCommand,
    },
    settings::DoneExpiry,
};
use serde_json::json;

fn paste_and_run(h: &mut Harness, session: &str, block: &str, line: &str) {
    for (method, payload) in [
        (
            "block.event",
            json!({"session_id": session, "block_id": block,
                "event": {"type": "paste", "payload": {"text": line}}}),
        ),
        (
            "client.key",
            json!({"session_id": session, "block_id": block,
                "key": {"key": "enter", "mods": "", "text": "\r", "unshifted_codepoint": 13, "action": "press"}}),
        ),
    ] {
        h.host.send(HostCommand::Input {
            session_id: session.into(),
            block_id: block.into(),
            method,
            payload,
            claim: true,
        });
    }
    h.pump();
}

fn click(h: &mut Harness, key: &str) {
    let key = key.to_owned();
    let position = h
        .wait_ui("the button drawn", move |ws| ws.element_bounds(&key))
        .center();
    h.input(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    }));
    h.input(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    }));
}

/// The block's finished report and the process that made it.
fn done_report(h: &mut Harness, block: &str, after: Option<&str>) -> (String, StatusRecord) {
    let block = block.to_owned();
    let after = after.map(str::to_owned);
    h.wait("a finished report", move |m| {
        m.blocks.get(&block)?.records.iter().find_map(|(id, r)| {
            (r.state == ProgramState::Done && r.updated_at != after && r.updated_at.is_some())
                .then(|| (id.clone(), r.clone()))
        })
    })
}

#[test]
fn finished_programs_stay_until_cleared_or_old() {
    let Some(address) = common::server() else {
        return;
    };
    let control = common::connect(&address);
    let sessions = Sessions::create(&control, "rexia-activity-done");
    let session = sessions.ids[0].clone();
    let directory = tempfile::tempdir().unwrap();
    let settings_path = directory.path().join("settings.toml");
    let mut settings = common::test_settings(&address);
    settings.interface.activity_view = true;
    let mut h = Harness::open_with_path(
        settings.clone(),
        common::test_state(&session),
        Some(settings_path.clone()),
        1280.,
        800.,
    );
    h.activate();
    h.wait("a prompt", |m| {
        (!focused_text(m).trim().is_empty()).then_some(())
    });
    let block = h.wait("the focused pane", |m| {
        m.view()?.active_window()?.focused_block_id.clone()
    });

    // The program finishes in the pane on screen, then finishes again a while later.
    paste_and_run(
        &mut h,
        &session,
        &block,
        "sh -c 'printf \"\\033]7501;state=done:app=claude\\033\\\\\\\\\"; sleep 8; printf \"\\033]7501;state=done:app=claude\\033\\\\\\\\\"; sleep 120'",
    );
    let (process, first) = done_report(&mut h, &block, None);
    let row = format!("activity:0:{block}:{process}");
    println!("row {row}, reported at {:?}", first.updated_at);

    // It's on screen in a focused window, so its tab has no mark, but the list keeps it.
    let key = row.clone();
    h.wait_ui("the finished row", move |ws| ws.element_bounds(&key));
    for _ in 0..10 {
        h.pump();
    }
    assert_eq!(h.workspace(|ws| ws.unseen_attention()), 0);
    assert!(h.workspace(|ws| ws.tab_marks().iter().all(Option::is_none)));
    assert!(h.workspace(|ws| ws.element_bounds(&row).is_some()));

    // Old enough, it leaves by itself; with Never it stays whatever its age.
    let at = first.updated_secs().expect("a report time");
    let day = 24 * 60 * 60;
    assert!(h.workspace(|ws| ws.done_waiting(0, &block, &process, &first, at + day - 1)));
    assert!(!h.workspace(|ws| ws.done_waiting(0, &block, &process, &first, at + day)));
    let window = h.window;
    h.cx.update(|cx| {
        window
            .update(cx, |ws, _, cx| {
                ws.update_settings(|s| s.notifications.done_expiry = DoneExpiry::Never, cx)
            })
            .unwrap();
    });
    assert!(h.workspace(|ws| ws.done_waiting(0, &block, &process, &first, at + 365 * day)));

    // Cleared, it goes, and that's saved.
    click(&mut h, &format!("{row}:clear"));
    let key = row.clone();
    h.wait_ui("the row cleared", move |ws| {
        ws.element_bounds(&key).is_none().then_some(())
    });
    let state = h.workspace(|ws| ws.state.clone());
    assert!(state.done_cleared("test", &block, &process, first.updated_at.as_deref()));
    let saved = std::fs::read_to_string(settings_path.with_file_name("state.toml")).unwrap();
    assert!(saved.contains("cleared_done"), "saved state: {saved}");

    // A rexia started afterwards reads the same report and doesn't list it again.
    {
        let mut again = Harness::open_with_path(settings.clone(), state.clone(), None, 1280., 800.);
        again.activate();
        let (_, read) = done_report(&mut again, &block, None);
        if read.updated_at == first.updated_at {
            for _ in 0..10 {
                again.pump();
            }
            assert!(again.workspace(|ws| ws.element_bounds(&row).is_none()));
        }
    }

    // The program's next report is a new one.
    let (_, second) = done_report(&mut h, &block, first.updated_at.as_deref());
    assert_ne!(second.updated_at, first.updated_at);
    let key = row.clone();
    h.wait_ui("the row back", move |ws| ws.element_bounds(&key));

    // Clearing the whole group takes it away again.
    click(&mut h, "activity-clear-done");
    let key = row.clone();
    h.wait_ui("the group cleared", move |ws| {
        ws.element_bounds(&key).is_none().then_some(())
    });
    assert!(h.workspace(|ws| {
        ws.state
            .done_cleared("test", &block, &process, second.updated_at.as_deref())
    }));
}
