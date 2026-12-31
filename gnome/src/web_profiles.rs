//! The profiles web pages keep their sign-ins in, each with a name, a color
//! and an icon to tell the accounts of one site apart by.

use super::here::WEB_PROFILES;
use super::i18n::{Msg, because, msg, t};
use super::web_page::clear;
use super::{Window, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

/// The colors a profile may have, with the style class `profile-…` of each.
const COLORS: [(&str, Msg); 8] = [
    ("blue", msg("colors.blue")),
    ("orange", msg("colors.orange")),
    ("green", msg("colors.green")),
    ("violet", msg("colors.violet")),
    ("red", msg("colors.red")),
    ("teal", msg("colors.teal")),
    ("amber", msg("colors.amber")),
    ("pink", msg("colors.pink")),
];

/// The icons, as they are kept and as the icon theme has them.
const ICONS: [(&str, &str, Msg); 8] = [
    (
        "person",
        "avatar-default-symbolic",
        msg("gnome.web.iconPerson"),
    ),
    (
        "work",
        "meron-briefcase-symbolic",
        msg("gnome.web.iconWork"),
    ),
    ("home", "go-home-symbolic", msg("gnome.web.iconHome")),
    ("star", "starred-symbolic", msg("gnome.web.iconStar")),
    ("heart", "meron-heart-symbolic", msg("gnome.web.iconHeart")),
    (
        "shopping",
        "meron-cart-symbolic",
        msg("gnome.web.iconShopping"),
    ),
    (
        "games",
        "applications-games-symbolic",
        msg("gnome.web.iconGames"),
    ),
    ("music", "folder-music-symbolic", msg("gnome.web.iconMusic")),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Which of COLORS and ICONS.
    color: usize,
    icon: usize,
}

/// The folder of a profile's cookies and storage.
pub fn folder(id: &str) -> String {
    format!("profile-{id}")
}

impl Profile {
    /// One to name, in a color none of `others` has while there is any.
    pub fn new(others: &[Profile]) -> Profile {
        let free = |color: &usize| others.iter().all(|other| other.color != *color);
        let color = (0..COLORS.len()).find(free);
        Profile {
            id: glib::uuid_string_random().to_string(),
            name: String::new(),
            color: color.unwrap_or(others.len() % COLORS.len()),
            icon: 0,
        }
    }

    fn read(value: &Value) -> Option<Profile> {
        let (color, icon) = (str_of(value, "color"), str_of(value, "icon"));
        let profile = Profile {
            id: str_of(value, "id"),
            name: str_of(value, "name"),
            color: COLORS.iter().position(|(id, _)| *id == color).unwrap_or(0),
            icon: ICONS.iter().position(|(id, ..)| *id == icon).unwrap_or(0),
        };
        // It names a folder.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        (!profile.id.is_empty() && profile.id.chars().all(plain)).then_some(profile)
    }

    fn value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "color": COLORS[self.color].0,
            "icon": ICONS[self.icon].0,
        })
    }

    /// Give `widget` its color, in place of another profile's.
    pub fn color_only(&self, widget: &impl IsA<gtk::Widget>) {
        for (index, (id, _)) in COLORS.iter().enumerate() {
            let class = format!("profile-{id}");
            match index == self.color {
                true => widget.add_css_class(&class),
                false => widget.remove_css_class(&class),
            }
        }
    }

    pub fn icon_name(&self) -> &'static str {
        ICONS[self.icon].1
    }

    pub fn show_in(&self, image: &gtk::Image) {
        image.set_icon_name(Some(self.icon_name()));
        image.set_tooltip_text(Some(&self.name));
        image.add_css_class("profile-icon");
        self.color_only(image);
    }

    /// Its icon in its color.
    pub fn image(&self) -> gtk::Image {
        let image = gtk::Image::new();
        self.show_in(&image);
        image
    }
}

/// The rows a profile's name, color and icon are chosen in.
pub struct Look {
    id: String,
    pub name: adw::EntryRow,
    color: (adw::ActionRow, Rc<Cell<usize>>),
    icon: (adw::ActionRow, Rc<Cell<usize>>),
}

/// A row of buttons, one of which is on.
fn choices(
    title: &str,
    at: usize,
    buttons: Vec<gtk::ToggleButton>,
) -> (adw::ActionRow, Rc<Cell<usize>>) {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    line.set_valign(gtk::Align::Center);
    let picked = Rc::new(Cell::new(at));
    for (index, button) in buttons.iter().enumerate() {
        button.set_group(buttons.first().filter(|_| index > 0));
        button.set_active(index == at);
        button.set_valign(gtk::Align::Center);
        let picked = picked.clone();
        button.connect_toggled(move |button| {
            if button.is_active() {
                picked.set(index);
            }
        });
        line.append(button);
    }
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(&line);
    (row, picked)
}

impl Look {
    pub fn new(profile: &Profile) -> Look {
        let button = |name: Msg, classes: &[&str]| {
            let button = gtk::ToggleButton::builder()
                .tooltip_text(name.t())
                .css_classes(["circular", "profile-choice"])
                .build();
            classes.iter().for_each(|class| button.add_css_class(class));
            button.update_property(&[gtk::accessible::Property::Label(name.t())]);
            button
        };
        let colors = COLORS
            .iter()
            .map(|(id, name)| button(*name, &["swatch", &format!("profile-{id}")]));
        let icons = ICONS.iter().map(|(_, icon, name)| {
            let button = button(*name, &["flat"]);
            button.set_icon_name(icon);
            button
        });
        Look {
            id: profile.id.clone(),
            name: adw::EntryRow::builder()
                .title(t("feeds.name"))
                .text(&profile.name)
                .build(),
            color: choices(t("settings.account.color"), profile.color, colors.collect()),
            icon: choices(t("gnome.web.icon"), profile.icon, icons.collect()),
        }
    }

    pub fn rows(&self) -> [gtk::Widget; 3] {
        [
            self.name.clone().upcast(),
            self.color.0.clone().upcast(),
            self.icon.0.clone().upcast(),
        ]
    }

    /// The profile as chosen.
    pub fn profile(&self) -> Profile {
        Profile {
            id: self.id.clone(),
            name: self.name.text().trim().to_string(),
            color: self.color.1.get(),
            icon: self.icon.1.get(),
        }
    }
}

impl Window {
    pub(super) fn read_web_profiles(&self) {
        let kept = self.here.get(WEB_PROFILES);
        let profiles = kept.as_array().into_iter().flatten();
        let profiles = profiles.filter_map(Profile::read).collect();
        self.board.web.profiles.replace(profiles);
    }

    fn save_web_profiles(&self) {
        let profiles = self.board.web.profiles.borrow();
        let profiles: Vec<Value> = profiles.iter().map(Profile::value).collect();
        if let Err(err) = self.here.set(WEB_PROFILES, json!(profiles)) {
            eprintln!("meron-gnome: cannot save the web profiles: {err}");
        }
    }

    pub(super) fn web_profile(&self, id: &str) -> Option<Profile> {
        let profiles = self.board.web.profiles.borrow();
        profiles.iter().find(|profile| profile.id == id).cloned()
    }

    /// Keep a profile, new or changed.
    pub(super) fn keep_web_profile(&self, profile: Profile) {
        let mut profiles = self.board.web.profiles.borrow_mut();
        match profiles.iter_mut().find(|other| other.id == profile.id) {
            Some(other) => *other = profile,
            None => profiles.push(profile),
        }
        drop(profiles);
        self.save_web_profiles();
    }

    /// Ask how a profile is to look: `profile`, or a new one.
    pub(super) fn web_profile_form(
        self: &Rc<Self>,
        over: &impl IsA<gtk::Widget>,
        profile: Option<&Profile>,
        after: Rc<dyn Fn()>,
    ) {
        let (title, action) = match profile {
            Some(_) => (t("buttons.edit"), t("buttons.save")),
            None => (t("gnome.web.newProfile"), t("common.add")),
        };
        let new = || Profile::new(&self.board.web.profiles.borrow());
        let look = Look::new(&profile.cloned().unwrap_or_else(new));
        let group = adw::PreferencesGroup::new();
        for row in look.rows() {
            group.add(&row);
        }
        let (w, name) = (self.clone(), look.name.clone());
        let (dialog, done) = feeds::form(title, action, &[&group], move || {
            let profile = look.profile();
            for column in w.board.web.columns.borrow().iter() {
                if column.spec.profile == profile.id {
                    column.follow_profile(&profile);
                }
            }
            w.keep_web_profile(profile);
            after();
            async { Ok(()) }
        });
        done.set_sensitive(!name.text().trim().is_empty());
        let ready = done.downgrade();
        name.connect_changed(move |name| {
            if let Some(done) = ready.upgrade() {
                done.set_sensitive(!name.text().trim().is_empty());
            }
        });
        let sent = done.downgrade();
        name.connect_entry_activated(move |_| {
            if let Some(done) = sent.upgrade().filter(|done| done.is_sensitive()) {
                done.emit_clicked();
            }
        });
        dialog.present(Some(over));
        name.grab_focus();
    }

    /// Delete a profile and all it keeps.
    pub(super) async fn delete_web_profile(self: &Rc<Self>, id: &str) {
        let web = &self.board.web;
        web.profiles.borrow_mut().retain(|other| other.id != id);
        self.save_web_profiles();
        for spec in web.specs.borrow_mut().iter_mut() {
            if spec.profile == id {
                spec.profile.clear();
            }
        }
        self.save_web_columns();
        // Its pages go with it, and load anew without it.
        self.place_web_columns();
        let folder = folder(id);
        self.close_web_windows(std::slice::from_ref(&folder));
        let session = web.sessions.borrow_mut().remove(&folder);
        let kept = session.and_then(|session| session.website_data_manager());
        let cleared = match kept {
            Some(kept) => clear(&kept).await,
            None => Ok(()),
        };
        if let Err(err) = cleared.and_then(|()| self.remove_web_folder(&folder)) {
            self.say_in_front(&because(t("gnome.web.clearData"), &err));
        }
    }

    /// Where the folders of profiles and sites are.
    pub(super) fn web_folder(&self) -> PathBuf {
        self.core.profile.folder().join("gnome-web")
    }

    /// Remove one of them, that no page uses.
    pub(super) fn remove_web_folder(&self, folder: &str) -> Result<(), String> {
        match std::fs::remove_dir_all(self.web_folder().join(folder)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_kept_as_it_was() {
        let mut profile = Profile::new(&[]);
        profile.name = "Work".into();
        (profile.color, profile.icon) = (3, 1);
        assert_eq!(Profile::read(&profile.value()), Some(profile));
        // From before they had a look.
        let plain = Profile::read(&json!({ "id": "p-1", "name": "Work" })).unwrap();
        assert_eq!((plain.color, plain.icon), (0, 0));
        assert_eq!(Profile::read(&json!({ "id": "../up", "name": "Up" })), None);
        assert_eq!(Profile::read(&json!({ "id": "", "name": "None" })), None);
    }

    #[test]
    fn a_new_profile_has_a_color_of_its_own() {
        let mut made: Vec<Profile> = Vec::new();
        for color in 0..COLORS.len() {
            let next = Profile::new(&made);
            assert_eq!(next.color, color);
            made.push(next);
        }
        made.remove(2);
        assert_eq!(Profile::new(&made).color, 2);
    }
}
