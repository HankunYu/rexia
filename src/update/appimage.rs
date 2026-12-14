//! Updating an AppImage: download the new one beside it, check it, then rename it over
//! the old one. The rename is atomic, so the AppImage is always one whole version.
use super::{
    download::{self, Progress},
    release::Asset,
};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// Removes the partial download unless the update finished with it.
struct Partial(Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn create_beside(appimage: &Path) -> Result<(PathBuf, File), String> {
    let directory = appimage
        .parent()
        .ok_or("The AppImage has no folder to update it in.")?;
    let name = appimage
        .file_name()
        .ok_or("The AppImage has no file name.")?
        .to_string_lossy();
    let path = directory.join(format!(".{name}.update-{}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::PermissionDenied => format!(
                "Rexia can't write to {}, so it can't update the AppImage there.",
                directory.display()
            ),
            _ => format!("Couldn't start the download: {error}."),
        })?;
    Ok((path, file))
}

/// Download `asset` beside the AppImage and check it; this is the step that shows
/// progress.
pub fn download(appimage: &Path, asset: &Asset, progress: &Progress) -> Result<PathBuf, String> {
    let (path, mut file) = create_beside(appimage)?;
    let mut partial = Partial(Some(path.clone()));
    download::fetch(asset, &mut file, progress)?;
    file.sync_all()
        .map_err(|error| format!("Couldn't save the download: {error}."))?;
    partial.0 = None;
    Ok(path)
}

/// Make the checked download executable and put it in the AppImage's place.
pub fn install(appimage: &Path, downloaded: &Path) -> Result<(), String> {
    let mut partial = Partial(Some(downloaded.to_path_buf()));
    let mode = std::fs::metadata(appimage)
        .map(|metadata| metadata.permissions().mode() & 0o777)
        .unwrap_or(0o755)
        | 0o100;
    std::fs::set_permissions(downloaded, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("Couldn't make the update executable: {error}."))?;
    std::fs::rename(downloaded, appimage)
        .map_err(|error| format!("Couldn't replace the AppImage: {error}."))?;
    partial.0 = None;
    if let Some(directory) = appimage.parent()
        && let Ok(directory) = File::open(directory)
    {
        let _ = directory.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installing_replaces_the_file_and_keeps_it_executable() {
        let directory = tempfile::tempdir().unwrap();
        let appimage = directory.path().join("rexia");
        std::fs::write(&appimage, "old").unwrap();
        std::fs::set_permissions(&appimage, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (downloaded, _) = create_beside(&appimage).unwrap();
        std::fs::write(&downloaded, "new").unwrap();
        install(&appimage, &downloaded).unwrap();

        assert_eq!(std::fs::read_to_string(&appimage).unwrap(), "new");
        let mode = std::fs::metadata(&appimage).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!downloaded.exists());
    }

    #[test]
    fn a_failed_install_leaves_no_partial_file() {
        let directory = tempfile::tempdir().unwrap();
        let appimage = directory.path().join("missing").join("rexia");
        let downloaded = directory.path().join("partial");
        std::fs::write(&downloaded, "new").unwrap();
        assert!(install(&appimage, &downloaded).is_err());
        assert!(!downloaded.exists());
    }
}
