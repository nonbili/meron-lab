//! The General page of Preferences: settings of the whole app.

use super::here::{BACKGROUND, COLORS, color_scheme};
use super::i18n::{because, t, tf};
use super::settings::SettingsDialog;
use super::{Window, ask, pictures, prefs};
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
    /// Preferences, "General": organized to match Meron's General settings
    /// (Appearance, Notifications, Sidebar, Proxy, App, Data).
    pub fn general_page(self: &Rc<Self>, dialog: &SettingsDialog) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("settings.sections.general"))
            .name("general")
            .icon_name("preferences-system-symbolic")
            .build();
        page.add(&self.appearance_group());
        page.add(&self.quiet_hours_group());
        page.add(&self.sidebar_group());
        let (w, weak, dialog) = (self.clone(), page.downgrade(), dialog.clone());
        glib::spawn_future_local(async move {
            let wanted = json!({ "keys": ["proxy"] });
            let read = w.core.call("app.prefsGet", wanted).await;
            let Some(page) = weak.upgrade() else { return };
            match read {
                // The server reaches the mail servers by itself.
                Ok(_) if w.server().is_some() => {}
                Ok(prefs) => page.add(&w.app_proxy_group(&prefs["prefs"]["proxy"])),
                // Shown without values, a change would replace unseen ones.
                Err(err) => w.say_in_front(&because(t("mobile.status.loadFailed"), &err)),
            }
            page.add(&w.app_group(&dialog));
            if w.server().is_none() {
                page.add(&w.backup_group());
            }
            page.add(&w.data_group());
        });
        page
    }

    /// Appearance: theme, sender avatars, message list rows, tray icon.
    fn appearance_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.pages.appearance"))
            .build();
        // feature: app.appearance
        const SCHEMES: [&str; 3] = ["system", "light", "dark"];
        let chosen = self.here.get(COLORS);
        let at = SCHEMES
            .iter()
            .position(|scheme| chosen == *scheme)
            .unwrap_or(0);
        let w = Rc::downgrade(self);
        group.add(&ask::combo(
            t("common.theme"),
            "",
            &[
                t("settings.language.system").into(),
                t("theme.light").into(),
                t("theme.dark").into(),
            ],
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
        group.add(&self.language_row());
        for row in self.format_rows() {
            group.add(&row);
        }
        let sender_avatars = adw::SwitchRow::builder()
            .title(t("settings.appearance.showSenderImages"))
            .subtitle(t("settings.appearance.showSenderImagesHint"))
            .active(self.show_pictures())
            .build();
        let w = Rc::downgrade(self);
        sender_avatars.connect_active_notify(move |row| {
            let (w, on) = (w.upgrade(), row.is_active());
            glib::spawn_future_local(async move {
                if let Some(w) = w
                    && w.set_pref(pictures::PREF, json!(on)).await
                {
                    w.set_show_pictures(on);
                }
            });
        });
        group.add(&sender_avatars);
        group.add(&self.pref_switch(
            t("settings.appearance.showThreadAvatars"),
            t("settings.appearance.showThreadAvatarsHint"),
            prefs::AVATARS,
            self.prefs.avatars(),
        ));
        group.add(&self.pref_switch(
            t("settings.appearance.threadPreviewLine"),
            t("settings.appearance.threadPreviewLineHint"),
            prefs::PREVIEW,
            self.prefs.preview_line(),
        ));
        if let Some(monochrome) = self.monochrome_tray_row() {
            group.add(&monochrome);
        }
        group
    }

    /// App behavior on this computer: shortcuts, background running, updates.
    fn app_group(self: &Rc<Self>, dialog: &SettingsDialog) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.app"))
            .build();
        group.add(&self.hotkeys_row(dialog));
        // feature: app.close-to-tray
        // Also without a tray, as in GNOME: the app is brought back by starting
        // it again or from a notification.
        let background = adw::SwitchRow::builder()
            .title(t("settings.window.closeToTray"))
            .subtitle(if self.tray.is_hosted() {
                tf(
                    "settings.window.closeToTrayHint",
                    &[("quit", &t("store.newer.quit"))],
                )
            } else {
                t("gnome.settings.keepRunningHint").to_string()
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
        if let Some(checks) = self.update_checks_row() {
            group.add(&checks);
        }
        group
    }

    pub fn keep_here(&self, key: &str, value: Value) {
        if let Err(err) = self.here.set(key, value) {
            self.say_in_front(&because(t("accounts.toast.failedToUpdateSetting"), &err));
        }
    }

    // feature: app.storage
    fn data_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.data"))
            .build();
        let row = |title: &str| {
            let row = adw::ActionRow::builder().title(title).build();
            group.add(&row);
            row
        };
        let (cache, mail, local) = (
            row(t("settings.storage.cacheLabel")),
            row(t("mobile.tabs.mail")),
            row(t("accounts.local.name")),
        );
        local.set_visible(false);
        let empty = gtk::Button::builder()
            .label(t("settings.storage.clearButton"))
            .tooltip_text(t("settings.storage.clearHint"))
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
                    Ok(Ok(())) => w.say_in_front(t("settings.storage.clearedToast")),
                    Ok(Err(err)) => {
                        w.say_in_front(&because(t("mobile.status.clearCacheFailed"), &err))
                    }
                    Err(_) => {}
                }
                measure();
            });
        });
        let log = adw::ActionRow::builder()
            .title(t("settings.sections.logs"))
            .subtitle(t("settings.syncDiagnosticLogHint"))
            .activatable(true)
            .build();
        log.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let w = Rc::downgrade(self);
        log.connect_activated(move |_| {
            if let Some(w) = w.upgrade() {
                w.show_log();
            }
        });
        group.add(&log);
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
