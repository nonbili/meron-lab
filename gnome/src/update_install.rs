//! What an update is made of: how this copy was installed, what the release's
//! manifest has for it, and putting the new files in the old ones' place.

use super::str_of;
use gtk::glib;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// In the tarball only (see package.sh): a copy put there by install.sh or by
/// a distribution looks the same otherwise, and isn't ours to replace.
const TARBALL_MARK: &str = "share/meron-gnome/tarball";
const APP: &str = "bin/meron-gnome";
const CORE: &str = "libexec/meron-core";
/// More than any release takes, so a bad manifest can't fill the disk.
const MAX_SIZE: u64 = 512 * 1024 * 1024;

/// How this copy was installed, and what an update replaces.
#[derive(Clone, Debug, PartialEq)]
pub enum Channel {
    /// The image's file.
    AppImage(PathBuf),
    /// The folder the tarball was unpacked into.
    Tarball(PathBuf),
}

impl Channel {
    pub fn detect() -> Option<Channel> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        channel_of(&exe, |key| std::env::var_os(key))
    }

    /// The name the manifest has for it, as in Meron's.
    pub fn kind(&self) -> &'static str {
        match self {
            Channel::AppImage(_) => "appimage",
            Channel::Tarball(_) => "tarball",
        }
    }

    /// What starts the app again.
    pub fn program(&self) -> PathBuf {
        match self {
            Channel::AppImage(image) => image.clone(),
            Channel::Tarball(prefix) => prefix.join(APP),
        }
    }

    /// Put the downloaded `payload` in place. The running app keeps the files
    /// it has open.
    pub fn replace(&self, payload: &Path) -> Result<(), String> {
        let folder = match self {
            Channel::AppImage(image) => image.parent().unwrap_or(Path::new("/")),
            Channel::Tarball(prefix) => prefix,
        };
        // Beside what it replaces, so that files are moved and never half
        // written.
        let staging = folder.join(format!(".meron-gnome-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging)
            .map_err(|err| format!("Can't write to {}: {err}", folder.display()))?;
        let done = match self {
            Channel::AppImage(image) => replace_image(image, payload, &staging),
            Channel::Tarball(prefix) => replace_tree(prefix, payload, &staging),
        };
        let _ = std::fs::remove_dir_all(&staging);
        done
    }
}

fn channel_of(exe: &Path, env: impl Fn(&str) -> Option<OsString>) -> Option<Channel> {
    // Apps started from another AppImage inherit its variables: they count
    // only when this one runs from inside.
    if let (Some(image), Some(dir)) = (env("APPIMAGE"), env("APPDIR"))
        && let Ok(dir) = Path::new(&dir).canonicalize()
        && exe.starts_with(dir)
    {
        // A link to the image stays; what it leads to is replaced.
        return Path::new(&image).canonicalize().ok().map(Channel::AppImage);
    }
    let prefix = exe.parent()?.parent()?;
    let ours = exe == prefix.join(APP) && prefix.join(TARBALL_MARK).is_file();
    ours.then(|| Channel::Tarball(prefix.to_owned()))
}

fn replace_image(image: &Path, payload: &Path, staging: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let new = staging.join("new");
    std::fs::copy(payload, &new)
        .and_then(|_| std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&new, image))
        .map_err(|err| format!("Couldn't replace {}: {err}", image.display()))
}

/// Every file of the tarball takes its place under `prefix`, or none does:
/// the app and its core have to be of the same release.
fn replace_tree(prefix: &Path, payload: &Path, staging: &Path) -> Result<(), String> {
    let (new, old) = (staging.join("new"), staging.join("old"));
    std::fs::create_dir(&new).map_err(|err| err.to_string())?;
    let unpacked = Command::new("tar")
        .arg("-xzf")
        .arg(payload)
        .arg("-C")
        .arg(&new)
        .args(["--strip-components=1", "--no-same-owner"])
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("Couldn't run tar: {err}"))?;
    if !unpacked.status.success() {
        let said = String::from_utf8_lossy(&unpacked.stderr);
        return Err(format!("Couldn't unpack the update: {}", said.trim()));
    }
    let mut files = Vec::new();
    list_files(&new, Path::new(""), &mut files).map_err(|err| err.to_string())?;
    if ![APP, CORE]
        .iter()
        .all(|part| files.iter().any(|file| file == Path::new(part)))
    {
        return Err("The update lacks the app or its core".into());
    }
    let mut moved: Vec<(&PathBuf, bool)> = Vec::new();
    for file in &files {
        let had = prefix.join(file).symlink_metadata().is_ok();
        let step = (|| {
            if had {
                move_file(&prefix.join(file), &old.join(file))?;
            }
            moved.push((file, had));
            move_file(&new.join(file), &prefix.join(file))
        })();
        if let Err(err) = step {
            for (file, had) in moved.iter().rev() {
                let _ = if *had {
                    std::fs::rename(old.join(file), prefix.join(file))
                } else {
                    std::fs::remove_file(prefix.join(file))
                };
            }
            let file = prefix.join(file);
            return Err(format!("Couldn't replace {}: {err}", file.display()));
        }
    }
    Ok(())
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::rename(from, to)
}

/// The files under `root`, by their paths in it.
fn list_files(root: &Path, at: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(root.join(at))? {
        let entry = entry?;
        let path = at.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            list_files(root, &path, found)?;
        } else {
            found.push(path);
        }
    }
    Ok(())
}

/// Run `program` once this process has ended: started earlier, it would only
/// bring this one's window forward.
pub fn start_after_exit(program: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    // What an AppImage's runtime left open would keep the old image mounted.
    let script = "for fd in 3 4 5 6 7 8 9; do eval \"exec $fd<&-\"; done; \
                  while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\"";
    Command::new("/bin/sh")
        .args(["-c", script, "meron-gnome-restart"])
        .arg(std::process::id().to_string())
        .arg(program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// The release a manifest (latest.json, as Meron's) tells of, and its file
/// for a `kind` of installation.
pub fn offered(manifest: &[u8], kind: &str) -> Result<(String, Option<Asset>), String> {
    let manifest: Value = serde_json::from_slice(manifest)
        .map_err(|err| format!("The release's description can't be read: {err}"))?;
    let version = str_of(&manifest, "version");
    if parts(&version).is_none() {
        return Err("The release's description has no version".into());
    }
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let file = &manifest["platforms"][format!("linux-{arch}")][kind];
    let asset = Asset {
        url: str_of(file, "url"),
        sha256: str_of(file, "sha256").to_lowercase(),
        size: file["size"].as_u64().unwrap_or(0),
    };
    let usable =
        !asset.url.is_empty() && asset.sha256.len() == 64 && (1..=MAX_SIZE).contains(&asset.size);
    Ok((version, usable.then_some(asset)))
}

fn parts(version: &str) -> Option<[u64; 3]> {
    let mut numbers = version.split('.').map(|part| part.parse().ok());
    let parts = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(parts)
}

pub fn is_newer(version: &str, than: &str) -> bool {
    parts(version) > parts(than)
}

/// The address of the app's own proxy (see connection.rs), if it has one.
pub fn proxy_address(proxy: &Value) -> Option<String> {
    let scheme = match proxy["mode"].as_str()? {
        "http" => "http",
        "socks5" => "socks5",
        _ => return None,
    };
    let host = str_of(proxy, "host");
    let port = proxy["port"].as_u64()?;
    if host.is_empty() {
        return None;
    }
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    let escaped = |key: &str| glib::Uri::escape_string(&str_of(proxy, key), None, false);
    let user = escaped("username");
    let login = if user.is_empty() {
        String::new()
    } else {
        format!("{user}:{}@", escaped("password"))
    };
    Some(format!("{scheme}://{login}{host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("meron-gnome-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (file, text) in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn pack(dir: &Path) -> PathBuf {
        let archive = dir.join("new.tar.gz");
        let packed = Command::new("tar")
            .arg("-C")
            .arg(dir)
            .arg("-czf")
            .arg(&archive)
            .arg("release")
            .status();
        assert!(packed.unwrap().success());
        archive
    }

    #[test]
    fn only_our_own_packages_are_replaced() {
        let dir = folder("channel");
        write(
            &dir,
            &[("m/usr/bin/meron-gnome", ""), ("a.AppImage", ""), (APP, "")],
        );
        let inside = |key: &str| match key {
            "APPIMAGE" => Some(dir.join("a.AppImage").into()),
            "APPDIR" => Some(dir.join("m").into()),
            _ => None,
        };
        let image = Channel::AppImage(dir.join("a.AppImage"));
        assert_eq!(
            channel_of(&dir.join("m/usr/bin/meron-gnome"), inside),
            Some(image)
        );
        // From a terminal that itself is an AppImage, and built from source.
        assert_eq!(channel_of(&dir.join(APP), inside), None);
        write(&dir, &[(TARBALL_MARK, "")]);
        assert_eq!(
            channel_of(&dir.join(APP), inside),
            Some(Channel::Tarball(dir.clone()))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_image_is_replaced_whole() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("image");
        write(&dir, &[("a.AppImage", "old"), ("cache/new", "new")]);
        let image = dir.join("a.AppImage");
        let channel = Channel::AppImage(image.clone());
        channel.replace(&dir.join("cache/new")).unwrap();
        assert_eq!(std::fs::read_to_string(&image).unwrap(), "new");
        let mode = std::fs::metadata(&image).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(channel.replace(&dir.join("cache/none")).is_err());
        assert_eq!(std::fs::read_to_string(&image).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tarball_replaces_all_its_files_or_none() {
        let dir = folder("tree");
        let prefix = dir.join("prefix");
        let old = [(APP, "old"), (CORE, "old"), ("bin/other", "kept")];
        write(&prefix, &old);
        write(
            &dir.join("release"),
            &[(APP, "new"), (CORE, "new"), ("share/x/icon", "new")],
        );
        let read = |file: &str| std::fs::read_to_string(prefix.join(file)).unwrap();
        let channel = Channel::Tarball(prefix.clone());

        // A file stands where the release has a folder.
        write(&prefix, &[("share", "in the way")]);
        assert!(channel.replace(&pack(&dir)).is_err());
        assert_eq!([read(APP), read(CORE)], ["old", "old"]);
        assert_eq!(read("share"), "in the way");
        assert_eq!(std::fs::read_dir(&prefix).unwrap().count(), 3);

        std::fs::remove_file(prefix.join("share")).unwrap();
        channel.replace(&pack(&dir)).unwrap();
        assert_eq!([read(APP), read(CORE)], ["new", "new"]);
        assert_eq!([read("share/x/icon"), read("bin/other")], ["new", "kept"]);
        assert_eq!(std::fs::read_dir(&prefix).unwrap().count(), 3);

        std::fs::remove_file(dir.join("release").join(CORE)).unwrap();
        assert!(channel.replace(&pack(&dir)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_manifest_offers_what_was_installed() {
        if std::env::consts::ARCH != "x86_64" {
            return;
        }
        let file = json!({ "url": "https://x/a", "sha256": "AB".repeat(32), "size": 5 });
        let manifest = json!({
            "version": "0.6.1",
            "platforms": { "linux-amd64": { "appimage": file, "tarball": { "url": "x" } } },
        })
        .to_string();
        let (version, asset) = offered(manifest.as_bytes(), "appimage").unwrap();
        assert_eq!(version, "0.6.1");
        assert_eq!(asset.unwrap().sha256, "ab".repeat(32));
        assert_eq!(offered(manifest.as_bytes(), "tarball").unwrap().1, None);
        assert!(offered(b"<html>", "tarball").is_err());
        assert!(offered(br#"{"version":"../x"}"#, "tarball").is_err());
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.6.0", "0.6.0"));
        assert!(!is_newer("0.5.9", "0.6.0"));
        assert!(!is_newer("soon", "0.6.0"));
    }

    #[test]
    fn the_apps_proxy_is_an_address() {
        let of = |proxy: Value| proxy_address(&proxy);
        assert_eq!(of(json!({ "mode": "off", "host": "h", "port": 1 })), None);
        assert_eq!(of(Value::Null), None);
        let proxy = json!({
            "mode": "socks5", "host": "::1", "port": 1080, "username": "a@b", "password": "p:/",
        });
        assert_eq!(
            of(proxy).as_deref(),
            Some("socks5://a%40b:p%3A%2F@[::1]:1080")
        );
        let plain = json!({ "mode": "http", "host": "h.x", "port": 80 });
        assert_eq!(of(plain).as_deref(), Some("http://h.x:80"));
    }
}
