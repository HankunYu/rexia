//! Updating an AppImage from a signed release, against a real Rex server named by
//! REXIA_TEST_SERVER and a release served from this test. The release is signed with a
//! throwaway key that development builds accept through $REXIA_UPDATE_TEST_KEY.
mod common;

use common::{Harness, Sessions};
use rexia::{
    settings::{Settings, State},
    ui::workspace::updates::{Stage, Updater},
    update::download::Progress,
};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const TEST_KEY: &str = "RWR50q9vOAVFnGWgw9uzUE1+EFxr4/U3cUntcYhsae0YJr+1/Q+/BGId";
const SUMS: &str = include_str!("fixtures/update/SHA256SUMS");
const SIGNATURE: &str = include_str!("fixtures/update/SHA256SUMS.minisig");

/// The AppImage SHA256SUMS vouches for: 1 MiB of a fixed pattern.
fn new_appimage() -> Vec<u8> {
    (0..1usize << 20)
        .map(|i| ((i * 31 + 7) % 251) as u8)
        .collect()
}

/// Serves the release over HTTP. The AppImage trickles out so the progress shows, and
/// `corrupt` serves a changed one instead.
fn serve(corrupt: Arc<AtomicBool>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let corrupt = corrupt.clone();
            std::thread::spawn(move || respond(stream, &corrupt));
        }
    });
    address
}

fn respond(mut stream: TcpStream, corrupt: &AtomicBool) {
    let mut request = String::new();
    if BufReader::new(&stream).read_line(&mut request).is_err() {
        return;
    }
    let path = request.split_whitespace().nth(1).unwrap_or_default();
    let appimage = format!("rexia-9.9.9-{}.AppImage", std::env::consts::ARCH);
    let body = match path {
        "/latest/download/SHA256SUMS" => SUMS.as_bytes().to_vec(),
        "/latest/download/SHA256SUMS.minisig" => SIGNATURE.as_bytes().to_vec(),
        path if path == format!("/download/v9.9.9/{appimage}") => {
            let mut body = new_appimage();
            if corrupt.load(Ordering::SeqCst) {
                body[0] ^= 1;
            }
            body
        }
        _ => {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    for chunk in body.chunks(32 * 1024) {
        if stream.write_all(chunk).is_err() {
            return;
        }
        if body.len() > 1024 {
            std::thread::sleep(Duration::from_millis(60));
        }
    }
}

fn state(h: &mut Harness, updater: &gpui::Entity<Updater>) -> Value {
    h.cx.update(|cx| updater.read(cx).status())
}

fn wait_for(h: &mut Harness, updater: &gpui::Entity<Updater>, wanted: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        h.pump();
        let status = state(h, updater);
        if status["updater"]["state"] == wanted {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {wanted}: {status}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shot(h: &mut Harness, name: &str) {
    h.pump();
    let image = h.cx.capture_screenshot(h.window.into()).unwrap();
    let path = common::shot_dir().join(format!("update-{name}.png"));
    image.save(&path).unwrap();
    println!("wrote {}", path.display());
}

/// One test, so the environment it sets is never read by another at the same time.
#[test]
fn appimages_update_from_signed_releases() {
    let Some(address) = common::server() else {
        return;
    };
    let corrupt = Arc::new(AtomicBool::new(false));
    let releases = serve(corrupt.clone());
    let directory = tempfile::tempdir().unwrap();
    let appimage = directory.path().join("rexia.AppImage");
    std::fs::write(&appimage, "old rexia").unwrap();
    // SAFETY: set before the test starts any thread that reads the environment.
    unsafe {
        std::env::set_var("REXIA_UPDATE_URL", &releases);
        std::env::set_var("REXIA_UPDATE_TEST_KEY", TEST_KEY);
        std::env::set_var("APPIMAGE", &appimage);
    }
    let control = common::connect(&address);
    let sessions = Sessions::create(&control, "rexia-update");
    let settings = common::test_settings(&address);
    let local = common::test_state(&sessions.ids[0]);

    dismissed_updates_are_not_offered_again(settings.clone(), local.clone());
    an_appimage_updates(settings, local, &appimage, directory.path(), &corrupt);
}

fn dismissed_updates_are_not_offered_again(settings: Settings, mut local: State) {
    local.dismissed_update = Some("9.9.9".into());
    let mut h = Harness::open_with(settings.clone(), local.clone(), 1280., 800.);
    let updater = h.cx.update(|cx| Updater::global(&settings, &local, cx));
    h.run("client.update.check", Value::Null);
    let deadline = Instant::now() + Duration::from_secs(20);
    while state(&mut h, &updater)["latest"] != "9.9.9" {
        h.pump();
        assert!(Instant::now() < deadline, "the check never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(state(&mut h, &updater)["updater"]["state"], "idle");
}

fn an_appimage_updates(
    settings: Settings,
    local: State,
    appimage: &Path,
    directory: &Path,
    corrupt: &AtomicBool,
) {
    let mut h = Harness::open_with(settings.clone(), local.clone(), 1280., 800.);
    let updater = h.cx.update(|cx| Updater::global(&settings, &local, cx));
    assert_eq!(state(&mut h, &updater)["install"], "appimage");

    // A corrupted download fails its signed checksum and leaves the AppImage alone.
    corrupt.store(true, Ordering::SeqCst);
    h.run("client.update.check", Value::Null);
    wait_for(&mut h, &updater, "available");
    shot(&mut h, "available");
    h.run("client.update.accept", Value::Null);
    let failed = wait_for(&mut h, &updater, "failed");
    assert!(
        failed["updater"]["error"]
            .as_str()
            .unwrap()
            .contains("doesn't match its signed checksum"),
        "{failed}"
    );
    assert_eq!(std::fs::read_to_string(appimage).unwrap(), "old rexia");
    assert_eq!(std::fs::read_dir(directory).unwrap().count(), 1);
    shot(&mut h, "failed");

    // Retry downloads it again and replaces the AppImage. The harness waits for the
    // download, so the states it passes through are shown on their own below.
    corrupt.store(false, Ordering::SeqCst);
    h.run("client.update.accept", Value::Null);
    wait_for(&mut h, &updater, "installed");
    shot(&mut h, "installed");
    assert_eq!(std::fs::read(appimage).unwrap(), new_appimage());
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(appimage).unwrap().permissions(),
    );
    assert_eq!(mode & 0o100, 0o100, "the new AppImage runs");
    assert_eq!(std::fs::read_dir(directory).unwrap().count(), 1);

    let release =
        h.cx.update(|cx| updater.read(cx).release().cloned().unwrap());
    let progress = Arc::new(Progress::default());
    progress.total.store(100, Ordering::SeqCst);
    progress.received.store(62, Ordering::SeqCst);
    for (name, stage) in [
        ("downloading", Stage::Downloading(progress)),
        ("preparing", Stage::Preparing),
    ] {
        h.cx.update(|cx| updater.update(cx, |u, cx| u.show(release.clone(), stage, cx)));
        shot(&mut h, name);
    }
}
