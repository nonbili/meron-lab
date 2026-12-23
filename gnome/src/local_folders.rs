//! Local Folders: mail kept only on this computer. Adding them, how much they
//! hold, and backing them up to a file of their own.

use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::path::Path;
use std::rc::Rc;

/// What the core says when a backup's passphrase is wrong.
const WRONG_PASSPHRASE: &str = "wrong passphrase";

/// "3 messages, 2.1 MB", as the core counted them.
fn holds(stats: &Value) -> String {
    let count = stats["messages"].as_u64().unwrap_or(0);
    let size = glib::format_size(stats["file_bytes"].as_u64().unwrap_or(0));
    match count {
        1 => format!("1 message, {size}"),
        n => format!("{n} messages, {size}"),
    }
}

/// Whether `path` is one of the databases Meron has open in `dir`, which a
/// backup written over it would break.
pub fn is_live_database(dir: &Path, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let same = |live: &Path| match (std::fs::metadata(live), std::fs::metadata(path)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => live == path,
    };
    ["meron.db", "archive.db"].iter().any(|name| {
        ["", "-wal", "-shm"]
            .iter()
            .any(|end| same(&dir.join(format!("{name}{end}"))))
    })
}

impl Window {
    pub fn has_local_folders(&self) -> bool {
        self.account("local").is_some()
    }

    pub fn add_local_folders(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let params = json!({ "name": "Local Folders", "folder": "Archive" });
            match w.core.call("account.addLocal", params).await {
                Ok(_) => {
                    w.clone().load_accounts();
                    w.say_in_front("Local Folders added. Move messages there to keep them here.");
                }
                Err(err) => w.say_in_front(&format!("Couldn't add Local Folders: {err}")),
            }
        });
    }

    /// What Local Folders hold, and their backup.
    pub fn local_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Backup")
            .description("These messages are only on this computer")
            .build();
        let stats = adw::ActionRow::builder()
            .title("On This Computer")
            .use_markup(false)
            .build();
        let refresh = {
            let (w, stats) = (Rc::downgrade(self), stats.downgrade());
            Rc::new(move || {
                let (w, stats) = (w.clone(), stats.clone());
                glib::spawn_future_local(async move {
                    let Some(w) = w.upgrade() else { return };
                    let counted = w.core.call("account.localStats", json!({})).await;
                    if let (Ok(counted), Some(stats)) = (counted, stats.upgrade()) {
                        stats.set_subtitle(&holds(&counted));
                        stats.set_tooltip_text(Some(&str_of(&counted, "path")));
                    }
                });
            })
        };
        refresh();
        group.add(&stats);
        let backup = adw::ButtonRow::builder().title("Back Up…").build();
        let w = Rc::downgrade(self);
        backup.connect_activated(move |_| {
            if let Some(w) = w.upgrade() {
                glib::spawn_future_local(async move { w.back_up_local().await });
            }
        });
        group.add(&backup);
        let restore = adw::ButtonRow::builder().title("Restore a Backup…").build();
        let w = Rc::downgrade(self);
        restore.connect_activated(move |_| {
            let (Some(w), refresh) = (w.upgrade(), refresh.clone()) else {
                return;
            };
            glib::spawn_future_local(async move {
                w.restore_local().await;
                refresh();
            });
        });
        group.add(&restore);
        group
    }

    async fn back_up_local(self: &Rc<Self>) {
        let Some(passphrase) = ask::new_passphrase(
            &self.front(),
            "Back Up Local Folders",
            "The backup is encrypted. Without this passphrase it can't be opened again.",
            "Continue",
        )
        .await
        else {
            return;
        };
        let Some(path) = ask::save_as(&self.window, "Save Backup", "meron-local-folders.db").await
        else {
            return;
        };
        if is_live_database(self.core.profile.folder(), &path) {
            self.say_in_front("Meron is using this file. Choose another name.");
            return;
        }
        // Written beside it first, so a failure keeps an older backup.
        let part = path.with_extension("part");
        let params = json!({ "path": part, "passphrase": passphrase });
        let done = match self.core.call("account.localBackup", params).await {
            Ok(_) => std::fs::rename(&part, &path).map_err(|err| err.to_string()),
            Err(err) => Err(err),
        };
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        self.say_in_front(&match done {
            Ok(()) => "Local Folders backed up".to_string(),
            Err(err) => format!("Couldn't back up Local Folders: {err}"),
        });
    }

    pub async fn restore_local(self: &Rc<Self>) {
        let Some(path) =
            ask::open_file(&self.window, "Restore Local Folders", "Backups", &["db"]).await
        else {
            return;
        };
        if is_live_database(self.core.profile.folder(), &path) {
            self.say_in_front("Choose a backup: Meron is using this file.");
            return;
        }
        let Some(passphrase) = ask::secret(
            &self.front(),
            "Restore Local Folders",
            "Its messages are added to the ones here.",
            "Passphrase of the Backup",
            "Restore",
            true,
        )
        .await
        else {
            return;
        };
        // A copy: the core opens it as a database, writing beside it.
        let root = self.core.profile.opened_files("");
        let copied = gtk::gio::spawn_blocking(move || {
            crate::files::copy_out(&path, &root, "archive.db").map_err(|err| err.to_string())
        })
        .await
        .unwrap_or_else(|_| Err("something went wrong".into()));
        let restored = match &copied {
            Ok(copy) => {
                let params = json!({ "path": copy, "passphrase": passphrase });
                self.core.call("account.localRestore", params).await
            }
            Err(err) => Err(err.clone()),
        };
        if let Ok(copy) = &copied
            && let Some(dir) = copy.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
        match restored {
            Ok(result) => {
                self.clone().load_accounts();
                self.say_in_front(&match result["restored"].as_u64().unwrap_or(0) {
                    0 => "Everything in this backup is here already".to_string(),
                    1 => "1 message restored".to_string(),
                    n => format!("{n} messages restored"),
                });
            }
            Err(err) if err.to_lowercase().contains(WRONG_PASSPHRASE) => {
                self.say_in_front("The passphrase doesn't open this backup");
            }
            Err(err) => self.say_in_front(&format!("Couldn't restore the backup: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_holds_in_words() {
        assert_eq!(
            holds(&json!({ "messages": 1, "file_bytes": 1000 })),
            format!("1 message, {}", glib::format_size(1000))
        );
        assert!(holds(&json!({ "messages": 3, "file_bytes": 0 })).starts_with("3 messages"));
    }

    #[test]
    fn a_backup_never_replaces_an_open_database() {
        let dir = std::env::temp_dir().join(format!("meron-gnome-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("archive.db"), "x").unwrap();
        std::os::unix::fs::symlink(dir.join("archive.db"), dir.join("link.db")).unwrap();
        assert!(is_live_database(&dir, &dir.join("archive.db")));
        assert!(is_live_database(&dir, &dir.join("link.db")));
        assert!(is_live_database(&dir, &dir.join("meron.db-wal")));
        assert!(!is_live_database(&dir, &dir.join("backup.db")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
