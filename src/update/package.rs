//! Installing an update from a system package. The package manager needs root, which
//! /usr/libexec/rexia-install-update gets through polkit. rexia streams it the release's
//! SHA256SUMS, its signature and the package on stdin; the helper trusts none of them
//! until the signature checks against the keys built into it, and installs only a newer
//! rexia in the format the installed package names.
use super::{
    Format, VERSION,
    keys::{self, Verified},
    release::{newer, package_name, sum_of},
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const HELPER: &str = "/usr/libexec/rexia-install-update";
const POLICY: &str = "/usr/share/polkit-1/actions/dev.hackr.rexia.install-update.policy";

/// The largest SHA256SUMS or signature, and the largest package, the helper reads.
pub const SMALL_FRAME: u64 = 64 * 1024;
pub const PACKAGE_FRAME: u64 = 512 * 1024 * 1024;

/// pkexec's exit status when the person dismisses the password prompt, and when polkit
/// says no.
const DISMISSED: i32 = 126;
const NOT_AUTHORIZED: i32 = 127;

fn pkexec() -> Option<&'static str> {
    ["/run/wrappers/bin/pkexec", "/usr/bin/pkexec"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

/// Whether this system has the helper, its polkit policy and pkexec, as the packages
/// install them.
pub fn available() -> bool {
    Path::new(HELPER).is_file() && Path::new(POLICY).is_file() && pkexec().is_some()
}

fn write_frame(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    out.write_all(&(bytes.len() as u64).to_be_bytes())?;
    out.write_all(bytes)
}

/// Read a frame's length, refusing one larger than `limit`.
pub fn read_length(input: &mut impl Read, limit: u64) -> io::Result<u64> {
    let mut length = [0; 8];
    input.read_exact(&mut length)?;
    let length = u64::from_be_bytes(length);
    if length > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "A part of the update is larger than allowed",
        ));
    }
    Ok(length)
}

pub fn read_small_frame(input: &mut impl Read) -> io::Result<String> {
    let length = read_length(input, SMALL_FRAME)?;
    let mut text = String::new();
    input.take(length).read_to_string(&mut text)?;
    if text.len() as u64 != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(text)
}

/// Install the downloaded `package` through the helper, after the password prompt.
/// Blocks until the package manager finishes.
pub fn install(sums: &str, signature: &str, package: &Path) -> Result<(), String> {
    let pkexec = pkexec().ok_or("Polkit's pkexec isn't installed.")?;
    let mut file = std::fs::File::open(package)
        .map_err(|error| format!("Couldn't read the update: {error}."))?;
    let length = file
        .metadata()
        .map_err(|error| format!("Couldn't read the update: {error}."))?
        .len();
    // Not killed with rexia: a package manager stopped partway leaves the system broken.
    let mut child = Command::new(pkexec)
        .env_remove("SHELL")
        .args(["--disable-internal-agent", HELPER])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Couldn't start pkexec: {error}."))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let sent = (|| {
        write_frame(&mut stdin, sums.as_bytes())?;
        write_frame(&mut stdin, signature.as_bytes())?;
        stdin.write_all(&length.to_be_bytes())?;
        io::copy(&mut file, &mut stdin)?;
        stdin.flush()
    })();
    drop(stdin);
    let output = child
        .wait_with_output()
        .map_err(|error| format!("The installer stopped: {error}."))?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(DISMISSED) => {
            Err("The update wasn't installed: the password prompt was closed.".into())
        }
        Some(NOT_AUTHORIZED) => Err("The system didn't allow installing the update.".into()),
        _ => {
            let said = String::from_utf8_lossy(&output.stderr);
            let line = said.lines().rev().find(|line| !line.trim().is_empty());
            Err(match (line, sent) {
                (Some(line), _) => line.trim().to_owned(),
                (None, Err(error)) => format!("Couldn't hand the update over: {error}."),
                (None, Ok(())) => "The update couldn't be installed.".into(),
            })
        }
    }
}

/// What the helper checked before installing: the signed release, and the package file
/// it will hand to the package manager.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub version: String,
    pub name: String,
    pub sha256: String,
}

/// The helper's checks on the signed part of its input. `current` is the installed
/// version, which is the helper's own, since it ships in the same package.
pub fn check(
    format: Format,
    current: &str,
    sums: &str,
    signature: &str,
    keys: impl Fn(&str, &str) -> Result<Verified, String>,
) -> Result<Checked, String> {
    let Verified { version, sums } = keys(sums, signature)?;
    if !newer(&version, current) {
        return Err(format!(
            "Rexia {version} isn't newer than the installed {current}."
        ));
    }
    let name = package_name(format, &version);
    let sha256 =
        sum_of(&sums, &name).ok_or_else(|| format!("The signed release doesn't list {name}."))?;
    Ok(Checked {
        version,
        name,
        sha256,
    })
}

/// The checks with rexia's own keys and version, as the helper runs them.
pub fn check_release(format: Format, sums: &str, signature: &str) -> Result<Checked, String> {
    check(format, VERSION, sums, signature, keys::verify)
}

/// The package manager command that installs `package`, with absolute paths, or why this
/// system can't.
pub fn command(format: Format, package: &Path) -> Result<Command, String> {
    let exists = |path: &str| Path::new(path).is_file();
    if Path::new("/run/ostree-booted").exists() {
        return Err("This system's image can't install packages directly.".into());
    }
    let (program, args): (&str, Vec<&str>) = match format {
        Format::Deb => (
            "/usr/bin/apt-get",
            vec!["install", "--yes", "-o", "DPkg::Lock::Timeout=60"],
        ),
        Format::Rpm if exists("/usr/bin/dnf") => ("/usr/bin/dnf", vec!["install", "--assumeyes"]),
        Format::Rpm if exists("/usr/bin/zypper") => (
            "/usr/bin/zypper",
            vec!["--non-interactive", "install", "--allow-unsigned-rpm"],
        ),
        Format::Rpm => return Err("Neither dnf nor zypper is installed.".into()),
        Format::Pacman => ("/usr/bin/pacman", vec!["--upgrade", "--noconfirm"]),
    };
    if !exists(program) {
        return Err(format!("{program} isn't installed."));
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .arg(package)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .current_dir("/")
        .stdin(Stdio::null());
    Ok(command)
}

/// Where the helper keeps a download while it checks and installs it. Root owns it, so
/// nothing else can change the file between the check and the install.
pub const WORK: &str = "/var/cache/rexia-update";

/// A fresh directory for one install, removed when dropped.
pub struct WorkDir(pub PathBuf);

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(version: &str) -> impl Fn(&str, &str) -> Result<Verified, String> {
        let version = version.to_owned();
        move |sums: &str, _: &str| {
            Ok(Verified {
                version: version.clone(),
                sums: sums.to_owned(),
            })
        }
    }

    #[test]
    fn the_helper_installs_only_a_signed_newer_package_it_names() {
        if std::env::consts::ARCH != "x86_64" {
            return;
        }
        let sums = include_str!("testdata/SHA256SUMS");
        let checked = check(Format::Deb, "0.1.1", sums, "", signed("0.2.0")).unwrap();
        assert_eq!(checked.name, "rexia_0.2.0-1_amd64.deb");
        assert_eq!(checked.sha256, "a".repeat(64));

        // The same or an older version is a replay, not an update.
        assert!(check(Format::Deb, "0.2.0", sums, "", signed("0.2.0")).is_err());
        assert!(check(Format::Deb, "0.3.0", sums, "", signed("0.2.0")).is_err());
        // The release has no rpm, and an unsigned release goes no further.
        assert!(check(Format::Rpm, "0.1.1", sums, "", signed("0.2.0")).is_err());
        assert!(
            check(Format::Deb, "0.1.1", sums, "", |_: &str, _: &str| Err(
                "unsigned".to_owned()
            ))
            .is_err()
        );
        // The real keys don't vouch for test data.
        assert!(
            check_release(
                Format::Deb,
                sums,
                include_str!("testdata/SHA256SUMS.minisig")
            )
            .is_err()
        );
    }

    #[test]
    fn frames_round_trip_and_refuse_oversized_parts() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, b"sums").unwrap();
        write_frame(&mut bytes, b"sig").unwrap();
        let mut input = bytes.as_slice();
        assert_eq!(read_small_frame(&mut input).unwrap(), "sums");
        assert_eq!(read_small_frame(&mut input).unwrap(), "sig");

        let huge = (SMALL_FRAME + 1).to_be_bytes();
        assert!(read_small_frame(&mut huge.as_slice()).is_err());
        let short = [&5u64.to_be_bytes()[..], b"abc"].concat();
        assert!(read_small_frame(&mut short.as_slice()).is_err());
    }
}
