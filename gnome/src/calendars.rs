//! Which calendars there are and which are shown: the calendars synced from
//! elsewhere, in their own colours, and the button that shows and hides them
//! and brings calendar files in and out, as in Meron.

use super::events::calendar_label;
use super::{Window, label, str_of};
use adw::prelude::*;
use chrono::{Local, NaiveDate};
use gtk::{gdk, glib, pango};
use serde_json::{Value, json};
use std::rc::Rc;

/// How the hidden calendars name this computer's own.
const LOCAL: &str = "local";

/// Where Meron's apps keep which calendars are hidden.
const HIDDEN_PREF: &str = "session_calendar_hidden";

fn key_of(id: &str) -> &str {
    if id.is_empty() { LOCAL } else { id }
}

/// The calendar a new event starts in: the one the last went in while it
/// takes events and is shown, else this computer's, else the first shown
/// that takes them.
fn for_new(last: &str, calendars: &[Value], hidden: &[String]) -> String {
    let shown = |id: &str| !hidden.iter().any(|key| key == key_of(id));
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
    writable
        .into_iter()
        .find(|id| shown(id))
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

impl Window {
    /// Read which synced calendars there are, and, the first time, which are
    /// hidden. On failure the calendar still shows, without their colours.
    pub async fn read_calendars(&self) {
        if self.panels.hidden.borrow().is_none() {
            let wanted = json!({ "keys": [HIDDEN_PREF] });
            if let Ok(prefs) = self.core.call("app.prefsGet", wanted).await {
                let hidden = prefs["prefs"][HIDDEN_PREF]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect();
                self.panels.hidden.replace(Some(hidden));
            }
        }
        match self.core.call("caldav.calendars", json!({})).await {
            Ok(answer) => {
                let calendars = answer["calendars"].as_array().cloned();
                self.panels.calendars.replace(calendars.unwrap_or_default());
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

    pub fn calendar_for_new(&self) -> String {
        for_new(
            &self.panels.last_calendar.borrow(),
            &self.panels.calendars.borrow(),
            self.panels.hidden.borrow().as_deref().unwrap_or_default(),
        )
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

    /// The day a new event goes on: the one picked in the side panel, or in
    /// the month in full, today if it is in it.
    pub fn picked_day(&self) -> NaiveDate {
        if !self.on_calendar() {
            return super::panels::date_of(&self.panels.mini.date());
        }
        let (today, month) = (Local::now().date_naive(), self.panels.month.get());
        if super::panels::first_of_month(today) == month {
            today
        } else {
            month
        }
    }

    /// The button with the calendars to show, and what goes in and out of
    /// them. Its popover is made anew each time it opens.
    pub fn calendars_button(self: &Rc<Self>) -> gtk::MenuButton {
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Calendars")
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
        let hidden = self.panels.hidden.borrow().clone().unwrap_or_default();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let add = |id: String, name: &str, color: &str| {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            if let Some(dot) = dot(color) {
                line.append(&dot);
            }
            line.append(&label(name, &[]));
            let check = gtk::CheckButton::builder()
                .child(&line)
                .active(!hidden.iter().any(|key| key == key_of(&id)))
                .css_classes(["calendar-choice"])
                .build();
            let w = Rc::downgrade(self);
            check.connect_toggled(move |check| {
                if let Some(w) = w.upgrade() {
                    w.show_calendar(key_of(&id), check.is_active());
                }
            });
            list.append(&check);
        };
        add(String::new(), self.kept_here(), "");
        for calendar in self.panels.calendars.borrow().iter() {
            add(
                str_of(calendar, "id"),
                &calendar_label(calendar),
                &str_of(calendar, "color"),
            );
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .child(&list)
            .build();
        menu.append(&scroll);
        menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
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
            item("Sync Now", |w| w.sync_calendars());
        }
        if self.core.offers("calendar.importIcs") {
            item("Import…", |w| w.import_calendar());
        }
        if self.core.offers("calendar.exportIcs") {
            item("Export…", |w| w.export_some_calendar());
        }
        item("Calendar Accounts…", |w| w.preferences_on("calendars"));
        menu
    }

    fn show_calendar(self: &Rc<Self>, key: &str, shown: bool) {
        let mut hidden = self.panels.hidden.borrow().clone().unwrap_or_default();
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
                w.say("Calendars synced");
            } else {
                w.say(&format!("Couldn't sync: {error}"));
            }
            w.calendar_changed();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_event_goes_in_a_calendar_that_shows() {
        let calendars = [
            json!({ "id": "holidays", "writable": false }),
            json!({ "id": "work", "writable": true }),
            json!({ "id": "home", "writable": true }),
        ];
        let hidden = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        assert_eq!(for_new("home", &calendars, &hidden(&[])), "home");
        assert_eq!(for_new("home", &calendars, &hidden(&["home"])), "");
        assert_eq!(for_new("holidays", &calendars, &hidden(&[])), "");
        assert_eq!(for_new("", &calendars, &hidden(&["local", "work"])), "home");
        assert_eq!(for_new("", &[], &hidden(&["local"])), "");
    }
}
