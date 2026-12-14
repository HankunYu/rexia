//! Privileged boundary: install a newer rexia package that rexia's release key vouches
//! for, and nothing else. Run by pkexec; see rexia::update::package for the input.
use rexia::update::{
    Format,
    download::hex,
    package::{self, PACKAGE_FRAME, WORK, WorkDir},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{ExitCode, Stdio},
};

/// One install at a time: hold an exclusive lock on WORK's lock file.
fn lock() -> Result<File, String> {
    DirBuilder::new()
        .mode(0o755)
        .recursive(true)
        .create(WORK)
        .map_err(|error| format!("Couldn't prepare {WORK}: {error}"))?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(Path::new(WORK).join("lock"))
        .map_err(|error| format!("Couldn't lock {WORK}: {error}"))?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| "Another rexia update is being installed.".to_owned())?;
    Ok(file)
}

fn work_dir() -> Result<WorkDir, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = Path::new(WORK).join(format!("{}-{stamp}", std::process::id()));
    // create, not create_all: it must be new, and WORK is root's alone.
    DirBuilder::new()
        .mode(0o755)
        .create(&path)
        .map_err(|error| format!("Couldn't prepare the update: {error}"))?;
    Ok(WorkDir(path))
}

/// Copy the package from stdin into `path`, and fail unless it hashes to `sha256`.
fn receive_package(input: &mut impl Read, path: &Path, sha256: &str) -> Result<(), String> {
    let length = package::read_length(input, PACKAGE_FRAME)
        .map_err(|error| format!("Couldn't read the update: {error}"))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
        .map_err(|error| format!("Couldn't save the update: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut body = input.take(length);
    let mut received = 0;
    loop {
        let read = body
            .read(&mut buffer)
            .map_err(|error| format!("Couldn't read the update: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .map_err(|error| format!("Couldn't save the update: {error}"))?;
        received += read as u64;
    }
    if received != length {
        return Err("The update arrived incomplete.".to_owned());
    }
    file.sync_all()
        .map_err(|error| format!("Couldn't save the update: {error}"))?;
    if hex(&hasher.finalize()) != sha256 {
        return Err("The package doesn't match the signed release.".to_owned());
    }
    Ok(())
}

fn install() -> Result<(), String> {
    if std::env::args_os().len() != 1 {
        return Err("rexia-install-update takes no arguments.".to_owned());
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    let format = Format::installed()
        .ok_or_else(|| "Rexia wasn't installed from one of its own packages.".to_owned())?;
    let _lock = lock()?;

    let mut input = io::stdin().lock();
    let sums = package::read_small_frame(&mut input)
        .map_err(|error| format!("Couldn't read the release: {error}"))?;
    let signature = package::read_small_frame(&mut input)
        .map_err(|error| format!("Couldn't read the signature: {error}"))?;
    let checked = package::check_release(format, &sums, &signature)?;

    let work = work_dir()?;
    let path = work.0.join(&checked.name);
    receive_package(&mut input, &path, &checked.sha256)?;
    drop(input);

    // Its own process group, with output in a log rather than rexia's pipe, so rexia
    // quitting partway can't interrupt the package manager.
    let log_path = work.0.join("log");
    let log =
        File::create(&log_path).map_err(|error| format!("Couldn't prepare the update: {error}"))?;
    let mut command = package::command(format, &path)?;
    let status = command
        .stdout(Stdio::from(log.try_clone().map_err(|error| {
            format!("Couldn't prepare the update: {error}")
        })?))
        .stderr(Stdio::from(log))
        .process_group(0)
        .status()
        .map_err(|error| format!("Couldn't run the package manager: {error}"))?;
    if status.success() {
        return Ok(());
    }
    let said = std::fs::read_to_string(&log_path).unwrap_or_default();
    let line = said
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("The package manager failed.");
    Err(format!(
        "Installing Rexia {} failed: {}",
        checked.version,
        line.trim()
    ))
}

fn main() -> ExitCode {
    match install() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
