//! A pane that closes while a program in it waits on the user leaves the activity list, and
//! what a pane reports right after its tab's layout changes still arrives. Runs against a
//! real Rex server named by REXIA_TEST_SERVER.
mod common;

use common::{Harness, Sessions, focused_text};
use rexia::rex::{activity::ProgramState, host::HostCommand};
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

/// Split `anchor` and return the new pane once it shows a prompt.
fn split(
    h: &mut Harness,
    control: &rexia::rex::host::HostHandle,
    session: &str,
    anchor: &str,
) -> String {
    let before: Vec<String> = h.wait("the tab's panes", |m| {
        Some(
            m.view()?
                .active_window()?
                .blocks()
                .filter_map(|b| b.block_id.clone())
                .collect(),
        )
    });
    common::request(
        control,
        "session.new_split",
        json!({"session_id": session, "anchor_id": anchor, "direction": "horizontal",
            "side": "after", "layout": rexia::rex::host::shell_layout()}),
    )
    .unwrap();
    let added = h.wait("the new pane", move |m| {
        m.view()?
            .active_window()?
            .blocks()
            .filter_map(|b| b.block_id.clone())
            .find(|b| !before.contains(b))
    });
    let read = added.clone();
    h.wait("the new pane read", move |m| {
        m.blocks.get(&read)?.status_read.then_some(())
    });
    added
}

#[test]
fn a_closed_pane_leaves_the_activity_list() {
    let Some(address) = common::server() else {
        return;
    };
    let control = common::connect(&address);
    let sessions = Sessions::create(&control, "rexia-closed-pane-activity");
    let session = sessions.ids[0].clone();
    let mut settings = common::test_settings(&address);
    settings.interface.activity_view = true;
    let mut h = Harness::open_with(settings, common::test_state(&session), 1280., 800.);
    h.activate();
    let first = h.wait("a prompt", |m| {
        let block = m.view()?.active_window()?.focused_block_id.clone()?;
        (!focused_text(m).trim().is_empty()).then_some(block)
    });

    // A program in a second pane asks for approval under a record of its own, as Codex
    // does while it starts, and the pane closes before it's answered.
    for round in 0..3 {
        let pane = split(&mut h, &control, &session, &first);
        paste_and_run(
            &mut h,
            &session,
            &pane,
            "sh -c 'printf \"\\033]7501;state=idle:app=codex\\033\\\\\\\\\\033]7501;state=blocked:kind=permission:app=codex:id=startup/hooks\\033\\\\\\\\\"; sleep 120'",
        );
        let row = format!("activity:0:{pane}:startup/hooks");
        let key = row.clone();
        h.wait_ui("the waiting row", move |ws| ws.element_bounds(&key));

        common::request(
            &control,
            "block.close",
            json!({"session_id": session, "block_id": pane}),
        )
        .unwrap();
        let closed = pane.clone();
        h.wait("the pane gone from the tab", move |m| {
            m.view()?
                .active_window()?
                .blocks()
                .all(|b| b.block_id.as_deref() != Some(&closed))
                .then_some(())
        });
        let closed = pane.clone();
        h.wait("its reports forgotten", move |m| {
            (!m.blocks.contains_key(&closed)).then_some(())
        });
        let key = row.clone();
        h.wait_ui("the row gone", move |ws| {
            ws.element_bounds(&key).is_none().then_some(())
        });
        println!("round {round}: {pane} closed and forgotten");
    }

    // Reports that follow a layout change at once aren't taken for part of the new layout.
    for round in 0..5 {
        let pane = split(&mut h, &control, &session, &first);
        paste_and_run(
            &mut h,
            &session,
            &pane,
            "sh -c 'printf \"\\033]7501;state=blocked:kind=permission:app=codex:id=startup/hooks\\033\\\\\\\\\"; sleep 3; printf \"\\033]2;retitled\\007\\033]7501;state=clear:id=startup/hooks\\033\\\\\\\\\\033]7501;state=idle:app=codex\\033\\\\\\\\\"; sleep 120'",
        );
        let block = pane.clone();
        h.wait("the approval asked for", move |m| {
            (m.blocks.get(&block)?.records.get("startup/hooks")?.state == ProgramState::Blocked)
                .then_some(())
        });
        let block = pane.clone();
        h.wait("the approval withdrawn", move |m| {
            let records = &m.blocks.get(&block)?.records;
            (!records.contains_key("startup/hooks") && records.get("")?.state == ProgramState::Idle)
                .then_some(())
        });
        common::request(
            &control,
            "block.close",
            json!({"session_id": session, "block_id": pane}),
        )
        .unwrap();
        let closed = pane.clone();
        h.wait("its reports forgotten", move |m| {
            (!m.blocks.contains_key(&closed)).then_some(())
        });
        println!("round {round}: {pane} withdrew its request");
    }
}
