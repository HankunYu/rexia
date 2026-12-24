//! Typed text shows in the frame that follows it, without a full window refresh, against a
//! real Rex server named by REXIA_TEST_SERVER.
mod common;

use common::{Harness, Sessions, focused_text};
use std::time::{Duration, Instant};

/// Show new frames as the app does: no `window.refresh()`, which repaints everything.
fn pump_like_the_app(h: &mut Harness) {
    let workspace = h.window;
    h.cx.update(|cx| {
        workspace
            .update(cx, |ws, window, cx| ws.sync(window, cx))
            .unwrap()
    });
    h.cx.run_until_parked();
}

fn shot(h: &mut Harness, name: &str) -> image::RgbaImage {
    let image = h.cx.capture_screenshot(h.window.into()).unwrap();
    let path = common::shot_dir().join(format!("{name}.png"));
    image.save(&path).unwrap();
    println!("saved {}", path.display());
    image
}

fn differing_pixels(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
    a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count()
}

fn type_and_compare(h: &mut Harness, label: &str, text: &str, ime: bool) -> usize {
    let window = h.window;
    let typed = text.to_owned();
    if ime {
        h.cx.update(|cx| {
            window
                .update(cx, |ws, window, cx| {
                    ws.input_method(&typed, true, window, cx)
                })
                .unwrap()
        });
    } else {
        let handle: gpui::AnyWindowHandle = window.into();
        for c in text.chars() {
            let keystroke = gpui::Keystroke {
                modifiers: Default::default(),
                key: c.to_string(),
                key_char: Some(c.to_string()),
            };
            h.cx.update_window(handle, |_, window, cx| {
                window.dispatch_keystroke(keystroke, cx);
            })
            .unwrap();
        }
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    // Wait for the echo without drawing, so the window draws it exactly once.
    h.cx.run_until_parked();
    loop {
        if focused_text(&h.host.snapshot()).contains(text) {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    pump_like_the_app(h);
    let shown = shot(h, &format!("stale-{label}-shown"));
    h.pump();
    let refreshed = shot(h, &format!("stale-{label}-refreshed"));
    let differing = differing_pixels(&shown, &refreshed);
    println!("{label}: {differing} pixels differ between shown and refreshed");
    differing
}

#[test]
fn typed_text_shows_without_a_refresh() {
    let Some(address) = common::server() else {
        return;
    };
    let control = common::connect(&address);
    let sessions = Sessions::create(&control, "rexia-stale-rows");
    let session = sessions.ids[0].clone();
    let mut h = Harness::open(&address, &session, 1100., 700.);
    h.wait("a prompt", |m| {
        (!focused_text(m).trim().is_empty()).then_some(())
    });
    h.type_text("echo ");
    let _ = shot(&mut h, "stale-start");
    let ascii = type_and_compare(&mut h, "ascii", "abc", false);
    let wide = type_and_compare(&mut h, "wide", "\u{6709}\u{95ee}\u{9898}", true);
    let more = type_and_compare(&mut h, "wide-again", "\u{8fd8}\u{5728}", true);
    drop(sessions);
    assert_eq!((ascii, wide, more), (0, 0, 0));
}
