//! Which calendars there are and which are shown: the calendars synced from
//! elsewhere, in their own colours, and the button that shows and hides them
//! and brings calendar files in and out, as in Meron.

use super::i18n::{because, t};
use super::{Window, label, str_of};
use adw::prelude::*;
use chrono::NaiveDate;
use gtk::{gdk, glib, pango};
use serde_json::{Value, json};
use std::rc::Rc;

/// How settings name this computer's own calendar.
pub const LOCAL: &str = "local";

/// Where Meron's apps keep which calendars are hidden.
const HIDDEN_PREF: &str = "session_calendar_hidden";
/// And the calendar the last new event went in.
const LAST_PREF: &str = "session_calendar_last";

fn key_of(id: &str) -> &str {
    if id.is_empty() { LOCAL } else { id }
}

/// The calendar a new event starts in: the one the last went in while it
/// takes events and is shown, else this computer's, else the first shown
/// that takes them. With this computer's off (`local`), it is always one that
/// takes them.
fn for_new(last: &str, calendars: &[Value], hidden: &[String], local: bool) -> String {
    let shown = |id: &str| (local || !id.is_empty()) && !hidden.iter().any(|key| key == key_of(id));
    let writable: Vec<String> = calendars
        .iter()
        .filter(|calendar| calendar["writable"] == true)
        .map(|calendar| str_of(calendar, "id"))
        .collect();
    if !last.is_empty() && shown(last) && writable.iter().any(|id| id == last) {
        return last.to_string();
    }
    if shown("") {
        return String::new();
    }
    let first = writable.iter().find(|id| shown(id));
    first
        .or(writable.first().filter(|_| !local))
        .cloned()
        .unwrap_or_default()
}

/// A dot in a calendar's colour. None for a colour that isn't one.
pub fn dot(color: &str) -> Option<gtk::Label> {
    let color = gdk::RGBA::parse(color).ok()?;
    let part = |part: f32| (part * f32::from(u16::MAX)) as u16;
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrColor::new_foreground(
        part(color.red()),
        part(color.green()),
        part(color.blue()),
    ));
    let dot = gtk::Label::builder()
        .label("●")
        .attributes(&attributes)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    Some(dot)
}

/// The style class that makes a calendar's colour an event's; `color_rule`
/// is what it says. None for a colour that isn't one.
pub fn color_class(color: &str) -> Option<String> {
    let color = gdk::RGBA::parse(color).ok()?;
    let part = |part: f32| (part * 255.0).round() as u8;
    Some(format!(
        "calendar-{:02x}{:02x}{:02x}",
        part(color.red()),
        part(color.green()),
        part(color.blue())
    ))
}

fn color_rule(color: &str) -> Option<String> {
    let class = color_class(color)?;
    let hex = class.trim_start_matches("calendar-");
    Some(format!(".{class} {{ --calendar-color: #{hex}; }}\n"))
}

impl Window {
    /// Read which synced calendars there are, and, the first time, which are
    /// hidden. On failure the calendar still shows, without their colours.
    pub async fn read_calendars(&self) {
        if self.panels.hidden.borrow().is_none() {
            let wanted = json!({ "keys": [HIDDEN_PREF, LAST_PREF] });
            if let Ok(prefs) = self.core.call("app.prefsGet", wanted).await {
                let hidden = prefs["prefs"][HIDDEN_PREF]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect();
                self.panels.hidden.replace(Some(hidden));
                let last = str_of(&prefs["prefs"], LAST_PREF);
                self.panels.last_calendar.replace(last);
            }
        }
        match self.core.call("caldav.calendars", json!({})).await {
            Ok(answer) => {
                let calendars = answer["calendars"].as_array().cloned();
                let calendars = calendars.unwrap_or_default();
                if *self.panels.calendars.borrow() != calendars {
                    let rules: String = calendars
                        .iter()
                        .filter_map(|calendar| color_rule(&str_of(calendar, "color")))
                        .collect();
                    self.panels.colors.load_from_string(&rules);
                    self.panels.calendars.replace(calendars);
                }
            }
            Err(err) => eprintln!("meron-gnome: caldav.calendars: {err}"),
        }
    }

    /// The hidden calendars as the core names them.
    pub fn hidden_calendars(&self) -> Vec<String> {
        let hidden = self.panels.hidden.borrow().clone().unwrap_or_default();
        hidden
            .into_iter()
            .map(|key| if key == LOCAL { String::new() } else { key })
            .collect()
    }

    /// The calendar a new event opens in: the default chosen, shown or not,
    /// else as `calendar_to_fill` has it. One since removed or made read-only
    /// is still named, for another to be asked for.
    pub fn calendar_for_new(&self) -> String {
        match self.prefs.default_calendar().as_str() {
            "" => self.calendar_to_fill(),
            LOCAL => String::new(),
            chosen => chosen.to_string(),
        }
    }

    /// Whether a new event can go in the calendar the core knows by `id`.
    pub fn takes_new_events(&self, id: &str) -> bool {
        self.calendars_to_write().0.iter().any(|known| known == id)
    }

    /// Keep which calendar a new event went in, for the next to start there.
    pub async fn remember_calendar(self: &Rc<Self>, id: String) {
        if self.panels.last_calendar.replace(id.clone()) != id {
            self.set_pref(LAST_PREF, json!(id)).await;
        }
    }

    fn calendar_to_fill(&self) -> String {
        for_new(
            &self.panels.last_calendar.borrow(),
            &self.panels.calendars.borrow(),
            self.panels.hidden.borrow().as_deref().unwrap_or_default(),
            self.uses_local_calendar(),
        )
    }

    /// Whether this computer's own calendar is offered: unless turned off, and
    /// always while no synced one takes events, as the core has it.
    pub fn uses_local_calendar(&self) -> bool {
        self.prefs.local_calendar() || !self.writes_elsewhere()
    }

    /// Whether a synced calendar takes events.
    pub fn writes_elsewhere(&self) -> bool {
        let calendars = self.panels.calendars.borrow();
        calendars
            .iter()
            .any(|calendar| calendar["writable"] == true)
    }

    /// The calendars that take events, by id and name.
    pub fn calendars_to_write(&self) -> (Vec<String>, Vec<String>) {
        let mut ids = Vec::new();
        let mut names = Vec::new();
        if self.uses_local_calendar() {
            ids.push(String::new());
            names.push(self.kept_here().to_string());
        }
        for calendar in self.panels.calendars.borrow().iter() {
            if calendar["writable"] == true {
                ids.push(str_of(calendar, "id"));
                names.push(super::events::calendar_label(calendar));
            }
        }
        (ids, names)
    }

    /// This computer's calendar was turned on or off. The core leaves its
    /// events out, so they are read again.
    pub fn local_calendar_changed(self: &Rc<Self>) {
        self.panels.calendars_listed.take();
        // Left hidden where it is no longer listed, the invitations only this
        // computer keeps couldn't be shown.
        if !self.uses_local_calendar() && !self.is_shown("") {
            self.show_calendar(LOCAL, true);
        } else {
            self.calendar_changed();
        }
        self.dav_changed();
    }

    /// The colour of the calendar an item is in; none for this computer's.
    pub fn color_of(&self, item: &Value) -> Option<String> {
        let id = str_of(item, "calendar");
        let calendars = self.panels.calendars.borrow();
        let calendar = calendars
            .iter()
            .find(|calendar| str_of(calendar, "id") == id)?;
        Some(str_of(calendar, "color")).filter(|color| !color.is_empty())
    }

    /// The day a new event goes on: the one picked in the side panel, or
    /// beside the month in full.
    pub fn picked_day(&self) -> NaiveDate {
        let mini = if self.on_calendar() {
            &self.panels.full_mini
        } else {
            &self.panels.mini
        };
        super::panels::date_of(&mini.date())
    }

    /// The button with the calendars to show, and what goes in and out of
    /// them. Its popover is made anew each time it opens.
    pub fn calendars_button(self: &Rc<Self>) -> gtk::MenuButton {
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(t("calendar.calendars"))
            .css_classes(["flat"])
            .build();
        let popover = gtk::Popover::new();
        button.set_popover(Some(&popover));
        let weak = Rc::downgrade(self);
        popover.connect_show(move |popover| {
            let (Some(w), popover) = (weak.upgrade(), popover.downgrade()) else {
                return;
            };
            glib::spawn_future_local(async move {
                w.read_calendars().await;
                if let Some(popover) = popover.upgrade() {
                    popover.set_child(Some(&w.calendars_menu(&popover)));
                }
            });
        });
        button
    }

    fn calendars_menu(self: &Rc<Self>, popover: &gtk::Popover) -> gtk::Box {
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Beside the full calendar they are listed already, where there is
        // room.
        if !(self.on_calendar() && self.panels.full_side.is_visible()) {
            let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
            self.fill_calendars(&list);
            let scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(320)
                .child(&list)
                .build();
            menu.append(&scroll);
            menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let item = |text: &str, run: fn(&Rc<Window>)| {
            let button = gtk::Button::builder()
                .child(&label(text, &[]))
                .css_classes(["flat"])
                .build();
            let (w, popover) = (Rc::downgrade(self), popover.downgrade());
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            });
            menu.append(&button);
        };
        if !self.panels.calendars.borrow().is_empty() {
            item(t("settings.calendars.syncNow"), |w| w.sync_calendars());
        }
        if self.core.offers("calendar.importIcs") {
            item(t("common.import"), |w| w.import_calendar());
        }
        if self.core.offers("calendar.exportIcs") {
            item(t("common.export"), |w| w.export_some_calendar());
        }
        item(t("calendar.manageCalendars"), |w| {
            w.preferences_on("calendars")
        });
        menu
    }

    /// Whether the calendar the core knows by `id` is shown.
    fn is_shown(&self, id: &str) -> bool {
        let hidden = self.panels.hidden.borrow();
        !hidden.iter().flatten().any(|key| key == key_of(id))
    }

    /// Fills `list` with the calendars to show or hide: this computer's own,
    /// then each account's under its name. Returns their boxes to tick.
    fn fill_calendars(self: &Rc<Self>, list: &gtk::Box) -> Vec<(String, gtk::CheckButton)> {
        let mut checks = Vec::new();
        let mut add = |id: String, name: &str, color: &str| {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let dot = gtk::Label::builder()
                .label("●")
                .css_classes(["event-dot"])
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            if let Some(class) = color_class(color) {
                dot.add_css_class(&class);
            }
            line.append(&dot);
            line.append(&label(name, &[]));
            let check = gtk::CheckButton::builder()
                .child(&line)
                .active(self.is_shown(&id))
                .tooltip_text(name)
                .css_classes(["calendar-choice"])
                .build();
            let (w, key) = (Rc::downgrade(self), key_of(&id).to_string());
            check.connect_toggled(move |check| {
                if let Some(w) = w.upgrade() {
                    w.show_calendar(&key, check.is_active());
                }
            });
            list.append(&check);
            checks.push((id, check));
        };
        if self.uses_local_calendar() {
            add(String::new(), self.kept_here(), "");
        }
        let calendars = self.panels.calendars.borrow();
        let mut accounts: Vec<String> = Vec::new();
        let (subscribed, others): (Vec<&Value>, Vec<&Value>) = calendars
            .iter()
            .partition(|calendar| calendar["account_subscription"] == true);
        // Each its own account, whose name would only say the calendar's again.
        for calendar in subscribed {
            add(
                str_of(calendar, "id"),
                &str_of(calendar, "name"),
                &str_of(calendar, "color"),
            );
        }
        for calendar in &others {
            let account = str_of(calendar, "account_id");
            if !accounts.contains(&account) {
                accounts.push(account);
            }
        }
        for account in accounts {
            let of_account = others
                .iter()
                .filter(|calendar| str_of(calendar, "account_id") == account);
            for (index, calendar) in of_account.enumerate() {
                if index == 0 {
                    list.append(&label(
                        &str_of(calendar, "account_name"),
                        &["caption-heading", "dim-label", "calendar-account"],
                    ));
                }
                add(
                    str_of(calendar, "id"),
                    &str_of(calendar, "name"),
                    &str_of(calendar, "color"),
                );
            }
        }
        checks
    }

    /// Brings the list beside the full calendar up to date. It is only made
    /// anew for other calendars, so ticking one keeps the focus on it.
    pub fn list_calendars(self: &Rc<Self>) {
        let panels = &self.panels;
        if panels.calendars_listed.borrow().as_ref() == Some(&*panels.calendars.borrow()) {
            let checks = panels.calendar_checks.borrow().clone();
            for (id, check) in checks {
                check.set_active(self.is_shown(&id));
            }
            return;
        }
        let list = &panels.full_calendars;
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let checks = self.fill_calendars(list);
        panels.calendar_checks.replace(checks);
        let listed = panels.calendars.borrow().clone();
        panels.calendars_listed.replace(Some(listed));
    }

    fn show_calendar(self: &Rc<Self>, key: &str, shown: bool) {
        let mut hidden = self.panels.hidden.borrow().clone().unwrap_or_default();
        // Said already, by the other list of them.
        if shown != hidden.iter().any(|hidden| hidden == key) {
            return;
        }
        hidden.retain(|hidden| hidden != key);
        if !shown {
            hidden.push(key.to_string());
        }
        self.panels.hidden.replace(Some(hidden.clone()));
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.set_pref(HIDDEN_PREF, json!(hidden)).await;
        });
        self.calendar_changed();
    }

    fn sync_calendars(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let error = match w.core.call("caldav.sync", json!({})).await {
                Ok(done) => str_of(&done, "error"),
                Err(err) => err,
            };
            if error.is_empty() {
                w.say(t("mail.toast.synced"));
            } else {
                w.say(&because(t("mail.toast.syncFailed"), &error));
            }
            w.calendar_changed();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_colour_is_a_style_class() {
        assert_eq!(color_class("#0F0").as_deref(), Some("calendar-00ff00"));
        assert_eq!(color_class("nonsense"), None);
        assert_eq!(
            color_rule("#1a73e8").as_deref(),
            Some(".calendar-1a73e8 { --calendar-color: #1a73e8; }\n")
        );
    }

    #[test]
    fn a_new_event_goes_in_a_calendar_that_shows() {
        let calendars = [
            json!({ "id": "holidays", "writable": false }),
            json!({ "id": "work", "writable": true }),
            json!({ "id": "home", "writable": true }),
        ];
        let hidden = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        assert_eq!(for_new("home", &calendars, &hidden(&[]), true), "home");
        assert_eq!(for_new("home", &calendars, &hidden(&["home"]), true), "");
        assert_eq!(for_new("holidays", &calendars, &hidden(&[]), true), "");
        assert_eq!(
            for_new("", &calendars, &hidden(&["local", "work"]), true),
            "home"
        );
        assert_eq!(for_new("", &[], &hidden(&["local"]), true), "");
        // Never this computer's while that is off.
        assert_eq!(for_new("", &calendars, &hidden(&[]), false), "work");
        let all = hidden(&["work", "home"]);
        assert_eq!(for_new("", &calendars, &all, false), "work");
    }
}
