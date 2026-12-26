//! The General page of Preferences: settings of the whole app.

use super::here::{BACKGROUND, COLORS, color_scheme};
use super::{Window, ask};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::path::Path;
use std::rc::Rc;

/// The bytes in the files under `folder`.
fn size_of(folder: &Path) -> u64 {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size_of(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}

/// Delete what is in the cache `folder` and can be fetched again. An opened
/// message file's attachments can't: they are its window's working copy.
fn clear(folder: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        if ["_eml", "avatars", "wallpapers", "outgoing"]
            .iter()
            .any(|kept| entry.file_name() == *kept)
        {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl Window {
    /// Filled in as the settings are read.
    pub fn general_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title("General")
            .name("general")
            .icon_name("preferences-system-symbolic")
            .build();
        page.add(&self.here_group());
        page.add(&self.hotkeys_group());
        let (w, weak) = (self.clone(), page.downgrade());
        glib::spawn_future_local(async move {
            let wanted = json!({ "keys": ["proxy"] });
            let read = w.core.call("app.prefsGet", wanted).await;
            let Some(page) = weak.upgrade() else { return };
            match read {
                // The server reaches the mail servers by itself.
                Ok(_) if w.server().is_some() => {}
                Ok(prefs) => page.add(&w.app_proxy_group(&prefs["prefs"]["proxy"])),
                // Shown without values, a change would replace unseen ones.
                Err(err) => w.say_in_front(&format!("Couldn't read the settings: {err}")),
            }
            page.add(&w.translation_group());
            if w.server().is_none() {
                page.add(&w.assistants_group());
                page.add(&w.backup_group());
            }
            page.add(&w.storage_group());
            page.add(&w.log_group());
        });
        page
    }

    /// The settings of this computer alone.
    fn here_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        // feature: app.appearance
        const SCHEMES: [&str; 3] = ["system", "light", "dark"];
        let chosen = self.here.get(COLORS);
        let at = SCHEMES
            .iter()
            .position(|scheme| chosen == *scheme)
            .unwrap_or(0);
        let w = Rc::downgrade(self);
        group.add(&ask::combo(
            "Appearance",
            "",
            &["Same as the System".into(), "Light".into(), "Dark".into()],
            at,
            move |at| {
                if let Some(w) = w.upgrade() {
                    let scheme = json!(SCHEMES[at]);
                    adw::StyleManager::default().set_color_scheme(color_scheme(&scheme));
                    w.keep_here(COLORS, scheme);
                }
                async { true }
            },
        ));
        // feature: app.close-to-tray
        // Also without a tray, as in GNOME: the app is brought back by starting
        // it again or from a notification.
        let background = adw::SwitchRow::builder()
            .title("Run in the Background")
            .subtitle(if self.tray.is_hosted() {
                "Go on getting mail and reminding you once the window is closed, in the tray. \
                 Quit in the tray's menu stops it."
            } else {
                "Go on getting mail and reminding you once the window is closed. Quit in the \
                 main menu stops it."
            })
            .active(self.keeps_running())
            .build();
        let w = Rc::downgrade(self);
        background.connect_active_notify(move |row| {
            if let Some(w) = w.upgrade() {
                w.keep_here(BACKGROUND, json!(row.is_active()));
            }
        });
        group.add(&background);
        if let Some(monochrome) = self.monochrome_tray_row() {
            group.add(&monochrome);
        }
        if let Some(checks) = self.update_checks_row() {
            group.add(&checks);
        }
        group
    }

    pub fn keep_here(&self, key: &str, value: Value) {
        if let Err(err) = self.here.set(key, value) {
            self.say_in_front(&format!("The setting lasts only until you quit: {err}"));
        }
    }

    // feature: app.storage
    fn storage_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title("Storage").build();
        let row = |title: &str| {
            let row = adw::ActionRow::builder().title(title).build();
            group.add(&row);
            row
        };
        let (cache, mail, local) = (row("Cache"), row("Mail and Settings"), row("Local Folders"));
        local.set_visible(false);
        let empty = gtk::Button::builder()
            .label("Clear")
            .tooltip_text("Delete the downloaded attachments and pictures; your mail stays")
            .valign(gtk::Align::Center)
            .sensitive(false)
            .build();
        cache.add_suffix(&empty);
        let measure = {
            let (w, rows) = (
                Rc::downgrade(self),
                [&cache, &mail, &local].map(|row| row.downgrade()),
            );
            let empty = empty.downgrade();
            move || {
                let Some(w) = w.upgrade() else { return };
                let (folders, data) = (w.core.profile.caches(), w.core.profile.folder().to_owned());
                let (rows, empty) = (rows.clone(), empty.clone());
                glib::spawn_future_local(async move {
                    let sizes = gio::spawn_blocking(move || {
                        let file = |name: &str| {
                            let names = [name.to_string(), format!("{name}-wal")];
                            let sizes = names.iter().map(|name| {
                                std::fs::metadata(data.join(name)).map_or(0, |meta| meta.len())
                            });
                            sizes.sum::<u64>()
                        };
                        let cache = folders.iter().map(|folder| size_of(folder)).sum::<u64>();
                        [cache, file("meron.db"), file("archive.db")]
                    });
                    let Ok(sizes) = sizes.await else { return };
                    for (row, size) in rows.iter().zip(sizes) {
                        if let Some(row) = row.upgrade() {
                            row.set_subtitle(&glib::format_size(size));
                        }
                    }
                    if let Some(local) = rows[2].upgrade() {
                        local.set_visible(sizes[2] > 0);
                    }
                    if let Some(empty) = empty.upgrade() {
                        empty.set_sensitive(sizes[0] > 0);
                    }
                });
            }
        };
        measure();
        let w = Rc::downgrade(self);
        empty.connect_clicked(move |empty| {
            let Some(w) = w.upgrade() else { return };
            empty.set_sensitive(false);
            let (folders, measure) = (w.core.profile.caches(), measure.clone());
            glib::spawn_future_local(async move {
                let cleared = gio::spawn_blocking(move || {
                    folders.iter().try_for_each(|folder| clear(folder))
                });
                match cleared.await {
                    Ok(Ok(())) => w.say_in_front("Cache cleared"),
                    Ok(Err(err)) => w.say_in_front(&format!("Couldn't clear the cache: {err}")),
                    Err(_) => {}
                }
                measure();
            });
        });
        group
    }

    fn log_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Troubleshooting")
            .build();
        let row = adw::ActionRow::builder()
            .title("Log")
            .subtitle("What went on while syncing. It stays here unless you share it.")
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let w = Rc::downgrade(self);
        row.connect_activated(move |_| {
            if let Some(w) = w.upgrade() {
                w.show_log();
            }
        });
        group.add(&row);
        group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_leaves_an_opened_files_attachments() {
        let dir = std::env::temp_dir().join(format!("meron-gnome-cache-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("_eml/1")).unwrap();
        std::fs::create_dir_all(dir.join("acc/INBOX")).unwrap();
        std::fs::write(dir.join("_eml/1/a"), "12").unwrap();
        std::fs::write(dir.join("acc/INBOX/b"), "345").unwrap();
        std::fs::write(dir.join("c"), "6").unwrap();
        assert_eq!(size_of(&dir), 6);
        clear(&dir).unwrap();
        assert_eq!(size_of(&dir), 2);
        assert!(dir.join("_eml/1/a").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(clear(&dir).is_ok());
        assert_eq!(size_of(&dir), 0);
    }
}
