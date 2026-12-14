//! Updating rexia from its GitHub releases. How depends on how this copy was installed:
//! an AppImage replaces its own file, a system package installs through its package
//! manager, and a Nix install only hears that a newer release is out.
pub mod appimage;
pub mod download;
pub mod keys;
pub mod package;
pub mod release;

use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The package formats rexia's releases ship.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Deb,
    Rpm,
    Pacman,
}

/// Each package installs this file, naming its own format, so rexia knows which package
/// manager installed it. A package someone else built has none, and only notifies.
pub const FORMAT_MARKER: &str = "/usr/share/rexia/package-format";

impl Format {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "deb" => Some(Self::Deb),
            "rpm" => Some(Self::Rpm),
            "pacman" => Some(Self::Pacman),
            _ => None,
        }
    }

    /// The format of the package rexia was installed from, if the marker says.
    pub fn installed() -> Option<Self> {
        Self::parse(&std::fs::read_to_string(FORMAT_MARKER).ok()?)
    }
}

/// How this copy of rexia was installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An AppImage, at this path.
    AppImage(PathBuf),
    /// A system package that this package manager installed.
    Package(Format),
    Nix,
    /// A build from source, or a copy put somewhere by hand.
    Other,
}

impl Kind {
    /// Work out how rexia was installed.
    pub fn detect() -> Self {
        if let Some(appimage) = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
        {
            return Self::AppImage(appimage);
        }
        let Some(exe) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.canonicalize().ok())
        else {
            return Self::Other;
        };
        if exe.starts_with("/nix/store") {
            Self::Nix
        } else if exe == Path::new("/usr/bin/rexia") {
            Format::installed().map_or(Self::Other, Self::Package)
        } else {
            Self::Other
        }
    }

    /// Whether rexia can install an update itself, rather than only say there is one.
    pub fn installs(&self) -> bool {
        matches!(self, Self::AppImage(_) | Self::Package(_))
    }
}

/// Start the updated rexia apart from this process, with this one's arguments; the caller
/// quits after. An AppImage's runtime variables describe the old mount, so they go.
pub fn relaunch(program: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new(program);
    command.args(std::env::args_os().skip(1));
    for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        command.env_remove(name);
    }
    command
        .stdin(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|error| format!("Couldn't start the new Rexia: {error}."))
}
