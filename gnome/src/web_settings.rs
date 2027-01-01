//! The settings of the web pages on the boards: their profiles, which sites
//! may notify, and what they keep on this computer.

use super::i18n::{t, tf};
use super::web_page::origin;
use super::{Window, ask};
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

/// The rows of the profiles as listed, to list them again.
type Rows = Rc<RefCell<Vec<glib::WeakRef<gtk::Widget>>>>;

impl Window {
    pub fn web_settings_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::builder()
            .title(t("gnome.web.profiles"))
            .description(t("gnome.web.profileHint"))
            .build();
        self.list_web_profiles(&group, &Rows::default());
        page.add(&group);
        page.add(&self.web_notifiers_group());

        let clear = gtk::Button::builder()
            .label(t("settings.storage.clearButton"))
            .valign(gtk::Align::Center)
            .css_classes(["destructive-action"])
            .build();
        let w = Rc::downgrade(self);
        clear.connect_clicked(move |clear| {
            let Some(w) = w.upgrade() else { return };
            let clear = clear.clone();
            glib::spawn_future_local(async move {
                let (title, hint) = (t("gnome.web.clearData"), t("gnome.web.clearAllHint"));
                let action = t("settings.storage.clearButton");
                if ask::confirm(&clear, title, hint, action, true).await {
                    clear.set_sensitive(false);
                    w.clear_web_folders(w.web_folders()).await;
                    clear.set_sensitive(true);
                }
            });
        });
        let row = adw::ActionRow::builder()
            .title(t("gnome.web.clearData"))
            .subtitle(t("gnome.web.clearAllHint"))
            .build();
        row.add_suffix(&clear);
        let data = adw::PreferencesGroup::builder()
            .title(t("settings.sections.data"))
            .build();
        data.add(&row);
        page.add(&data);
        page
    }

    /// The folders there are, of columns taken off the boards too.
    fn web_folders(&self) -> Vec<String> {
        let there = std::fs::read_dir(self.web_folder());
        there
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect()
    }

    /// Every profile, to change or delete, and a way to add one.
    fn list_web_profiles(self: &Rc<Self>, group: &adw::PreferencesGroup, listed: &Rows) {
        for row in listed.take().iter().filter_map(|row| row.upgrade()) {
            group.remove(&row);
        }
        let again: Rc<dyn Fn()> = {
            let (w, group, listed) = (Rc::downgrade(self), group.downgrade(), listed.clone());
            Rc::new(move || {
                if let (Some(w), Some(group)) = (w.upgrade(), group.upgrade()) {
                    w.list_web_profiles(&group, &listed);
                }
            })
        };
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build()
        };
        let mut rows: Vec<gtk::Widget> = Vec::new();
        for profile in self.board.web.profiles.borrow().iter() {
            let row = adw::ActionRow::builder()
                .title(&profile.name)
                .use_markup(false)
                .build();
            row.add_css_class(crate::settings::USERS_OWN);
            row.add_prefix(&profile.image());
            let edit = button("document-edit-symbolic", t("buttons.edit"));
            let (w, shown, done) = (Rc::downgrade(self), profile.clone(), again.clone());
            edit.connect_clicked(move |edit| {
                if let Some(w) = w.upgrade() {
                    w.web_profile_form(edit, Some(&shown), done.clone());
                }
            });
            let delete = button("user-trash-symbolic", t("buttons.delete"));
            let (w, shown, done) = (Rc::downgrade(self), profile.clone(), again.clone());
            delete.connect_clicked(move |delete| {
                let Some(w) = w.upgrade() else { return };
                let (over, shown, done) = (delete.clone(), shown.clone(), done.clone());
                glib::spawn_future_local(async move {
                    let title = tf("folders.delete.confirmTitle", &[("folder", &shown.name)]);
                    let hint = t("gnome.web.deleteProfileHint");
                    if ask::confirm(&over, &title, hint, t("buttons.delete"), true).await {
                        w.delete_web_profile(&shown.id).await;
                        done();
                    }
                });
            });
            row.add_suffix(&edit);
            row.add_suffix(&delete);
            rows.push(row.upcast());
        }
        let add = adw::ButtonRow::builder()
            .title(t("gnome.web.newProfile"))
            .start_icon_name("list-add-symbolic")
            .build();
        let w = Rc::downgrade(self);
        add.connect_activated(move |add| {
            if let Some(w) = w.upgrade() {
                w.web_profile_form(add, None, again.clone());
            }
        });
        rows.push(add.upcast());
        rows.iter().for_each(|row| group.add(row));
        listed.replace(rows.iter().map(|row| row.downgrade()).collect());
    }

    /// The sites that asked to notify, each to turn off or on.
    fn web_notifiers_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.notifications"))
            .description(t("gnome.web.notifiersHint"))
            .build();
        for notifier in self.web_notifiers() {
            let from = notifier.origin;
            let row = adw::SwitchRow::builder()
                .title(from.strip_prefix("https://").unwrap_or(&from))
                .use_markup(false)
                .active(notifier.allowed)
                .build();
            let w = Rc::downgrade(self);
            row.connect_active_notify(move |row| {
                let Some(w) = w.upgrade() else { return };
                w.let_notify(&from, row.is_active());
                if row.is_active() {
                    w.reload_web_pages_of(&from);
                }
            });
            group.add(&row);
        }
        group
    }

    /// Load the pages of `from` anew: those there were told they may not
    /// notify.
    fn reload_web_pages_of(self: &Rc<Self>, from: &str) {
        let columns = self.board.web.columns.borrow().clone();
        for column in columns {
            if column.is_loaded() && origin(&column.at()).as_deref() == Some(from) {
                column.unload();
                if column.widget.is_mapped() {
                    self.load_web_column(&column);
                }
            }
        }
        self.reload_web_windows_of(from);
    }
}
