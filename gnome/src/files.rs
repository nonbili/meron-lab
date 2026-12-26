//! Files from mail handed on: opened in their app, or kept beside a draft
//! while it is edited. Both work on copies under the file's own name, as the
//! core keeps them by number and may drop them.

use super::Window;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// The types a click opens, as in Meron's desktop app: handing any mailed
/// file to its app is how a program or a macro ends up one click from
/// running, so anything else is only saved.
const OPENABLE: &[&str] = &[
    "pdf", "txt", "md", "csv", "log", "json", "xml", "ics", "vcf", "docx", "xlsx", "pptx", "png",
    "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "avif", "mp3", "m4a", "wav",
    "flac", "ogg", "opus", "aac", "mp4", "m4v", "mov", "webm", "mkv",
];

/// How long a copy opened in another app is kept: the app may hold on to it
/// long after the click.
const KEPT_OPEN: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether a click may open a file of this name: only its last extension
/// counts, so "invoice.pdf.exe" is a program.
pub fn openable(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| OPENABLE.contains(&ext.to_lowercase().as_str()))
}

/// A mailed file's name as one of a file here: no folders, nothing hidden,
/// and short enough for any file system.
fn plain_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim().trim_start_matches('.');
    if name.is_empty() {
        return "attachment".to_string();
    }
    if name.len() <= 200 {
        return name.to_string();
    }
    // Shortened before the extension, which picks the app.
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.len() <= 16)
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let mut end = 200 - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &name[..end])
}

/// Copies `source` into a folder of its own under `root`, named `name`, for
/// this user only.
pub fn copy_out(source: &Path, root: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = root.join(glib::uuid_string_random().as_str());
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let path = dir.join(plain_name(name));
    let mut from = std::fs::File::open(source)?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    io::copy(&mut from, &mut to)?;
    Ok(path)
}

/// Removes the copies under `root` made before `cutoff`.
fn prune(root: &Path, cutoff: SystemTime) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let made = entry.metadata().and_then(|info| info.modified());
        if made.is_ok_and(|made| made < cutoff) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Window {
    // feature: mail.drag-attachment
    /// Let `button` be dragged to another app or folder as the file it
    /// stands for.
    pub fn drag_attachment(self: &Rc<Self>, button: &gtk::Button, key: &str, name: &str) {
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::COPY)
            .build();
        let (w, key, name) = (Rc::downgrade(self), key.to_string(), name.to_string());
        drag.connect_prepare(move |_, _, _| {
            let w = w.upgrade()?;
            let source = w.core.media_file(&key)?;
            if w.core.is_elsewhere(&key) {
                // A drag can't wait for it.
                let (w, key) = (w.clone(), key.clone());
                glib::spawn_future_local(async move {
                    w.say("Downloading the file. Drag it again in a moment.");
                    if let Err(err) = w.core.fetch_media(&key).await {
                        w.say(&err);
                    }
                });
                return None;
            }
            // Under its own name, for this one drag.
            let root = w.core.profile.opened_files(&key);
            let copy = copy_out(&source, &root, &name).ok()?;
            let files = gdk::FileList::from_array(&[gio::File::for_path(copy)]);
            Some(gdk::ContentProvider::for_value(&files.to_value()))
        });
        button.add_controller(drag);
    }

    // feature: mail.open-attachment
    /// Open an attachment in its app, or offer to save one of a type that
    /// isn't safe to open from mail.
    pub fn open_attachment(self: &Rc<Self>, key: &str, name: &str) {
        // The key's extension is the one the core took from the mail.
        if !openable(name) || !openable(key) {
            self.save_attachment(key, name);
            return;
        }
        let root = self.core.profile.opened_files(key);
        let (w, key, name) = (self.clone(), key.to_string(), name.to_string());
        glib::spawn_future_local(async move {
            let source = match w.core.fetch_media(&key).await {
                Ok(source) => source,
                Err(err) => return w.say(&err),
            };
            let copied = gio::spawn_blocking(move || {
                if let Some(cutoff) = SystemTime::now().checked_sub(KEPT_OPEN) {
                    prune(&root, cutoff);
                }
                copy_out(&source, &root, &name)
            })
            .await;
            let failed = match copied {
                Ok(Ok(path)) => gtk::FileLauncher::new(Some(&gio::File::for_path(path)))
                    .launch_future(Some(&w.window))
                    .await
                    .err()
                    // Dismissed in the app chooser.
                    .filter(|err| !err.matches(gtk::DialogError::Dismissed))
                    .map(|err| err.message().to_string()),
                Ok(Err(err)) if err.kind() == io::ErrorKind::NotFound => {
                    Some("it isn't on this computer anymore".to_string())
                }
                Ok(Err(err)) => Some(err.to_string()),
                Err(_) => Some("something went wrong".to_string()),
            };
            if let Some(err) = failed {
                let toast = adw::Toast::new(&format!("Couldn't open the attachment: {err}"));
                toast.set_use_markup(false);
                w.toasts.add_toast(toast);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_extension_counts() {
        assert!(openable("Report.PDF"));
        assert!(!openable("invoice.pdf.exe"));
        assert!(!openable("run.desktop"));
        assert!(!openable("macro.odt"));
        assert!(!openable("pdf"));
    }

    #[test]
    fn a_mailed_name_stays_in_its_folder() {
        assert_eq!(plain_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(plain_name(".."), "attachment");
        assert_eq!(plain_name("plan.pdf"), "plan.pdf");
        let long = plain_name(&format!("{}.pdf", "é".repeat(300)));
        assert!(long.len() <= 200 && long.ends_with(".pdf"));
    }

    #[test]
    fn copies_are_private_and_pruned() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("meron-gnome-files-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("0.txt");
        std::fs::write(&source, "hello").unwrap();
        let copies = root.join("copies");
        let copy = copy_out(&source, &copies, "note.txt").unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "hello");
        let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        prune(&copies, SystemTime::now() - KEPT_OPEN);
        assert!(copy.exists());
        prune(&copies, SystemTime::now() + KEPT_OPEN);
        assert!(!copy.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
