//! An event to read, as in Meron: what pressing one in the calendar opens.
//! Nothing in it is a field; Edit, where the event can be changed, opens its
//! form instead.

use super::events::{alert_label, calendar_label, link_rows, span};
use super::i18n::{t, tf};
use super::{Window, calendars, label, repeat, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// How an event repeats, in words.
fn repeat_text(item: &Value, rule: &str) -> String {
    if let Some((_, name)) = repeat::PLAIN
        .iter()
        .find(|(value, _)| !value.is_empty() && *value == rule)
    {
        return name.to_string();
    }
    if let Some(rule) = repeat::parse(rule) {
        return repeat::describe(&rule);
    }
    // One that can't be put in words here.
    t(if item["source"] == "invite" {
        "invite.recurring"
    } else if str_of(item, "calendar").is_empty() {
        "calendar.repeat.custom"
    } else {
        "calendar.repeat.serverRule"
    })
    .to_string()
}

/// What the user answered, in words.
fn own_answer(response: &str) -> Option<&'static str> {
    Some(match response {
        "accepted" => t("invite.youAccepted"),
        "tentative" => t("invite.youTentative"),
        "declined" => t("invite.youDeclined"),
        "needs-action" => t("invite.notAnswered"),
        _ => return None,
    })
}

/// What a participant answered: an icon, its colour, and the words.
fn answer(partstat: &str, name: &str) -> Option<(&'static str, &'static str, String)> {
    let (icon, class, key) = match partstat {
        "accepted" => ("object-select-symbolic", "success", "invite.replyAccepted"),
        "tentative" => (
            "dialog-question-symbolic",
            "dim-label",
            "invite.replyTentative",
        ),
        "declined" => ("window-close-symbolic", "error", "invite.replyDeclined"),
        _ => return None,
    };
    Some((icon, class, tf(key, &[("name", &name)])))
}

/// Someone's name, else their address.
fn name_of(person: &Value) -> String {
    match str_of(person, "name") {
        name if name.trim().is_empty() => str_of(person, "addr"),
        name => name,
    }
}

/// A row saying `value` under its `name`.
fn said(name: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(name)
        .subtitle(value)
        .use_markup(false)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build()
}

fn participant(attendee: &Value) -> adw::ActionRow {
    let (name, address) = (name_of(attendee), str_of(attendee, "addr"));
    let mut below = Vec::new();
    if name != address {
        below.push(address);
    }
    if attendee["optional"] == true {
        below.push(t("calendar.optional").to_string());
    }
    let row = adw::ActionRow::builder()
        .title(&name)
        .subtitle(below.join(" · "))
        .use_markup(false)
        .build();
    if let Some((icon, class, words)) = answer(&str_of(attendee, "partstat"), &name) {
        let icon = gtk::Image::from_icon_name(icon);
        icon.add_css_class(class);
        icon.set_tooltip_text(Some(&words));
        icon.update_property(&[gtk::accessible::Property::Label(&words)]);
        row.add_suffix(&icon);
    }
    row
}

impl Window {
    /// Show an event's details.
    pub fn show_event(self: &Rc<Self>, item: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_calendars().await;
            w.event_details(item).await;
        });
    }

    async fn event_details(self: Rc<Self>, item: Value) {
        let defaults = self.alert_defaults().await;
        let of_item = str_of(&item, "calendar");
        let calendar = self
            .panels
            .calendars
            .borrow()
            .iter()
            .find(|calendar| str_of(calendar, "id") == of_item)
            .cloned();
        let read_only = calendar
            .as_ref()
            .is_some_and(|calendar| calendar["writable"] != true);

        let title = match str_of(&item, "title") {
            title if title.trim().is_empty() => t("invite.untitled").to_string(),
            title => title,
        };
        let heading = label(&title, &["title-2"]);
        heading.set_wrap(true);
        heading.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        heading.set_ellipsize(gtk::pango::EllipsizeMode::None);
        heading.set_selectable(true);
        // Selectable, it would take the focus and show its text picked.
        heading.set_can_focus(false);
        let named = adw::PreferencesGroup::new();
        named.add(&heading);

        let facts = adw::PreferencesGroup::new();
        let all_day = item["all_day"] == true;
        let mut when = span(
            item["start"].as_i64().unwrap_or(0),
            item["end"].as_i64().unwrap_or(0),
            all_day,
        );
        if all_day {
            when = format!("{when} · {}", t("invite.allDay"));
        }
        facts.add(&said(t("calendar.fields.starts"), &when));
        let rule = str_of(&item, "repeat");
        let repeats = said(t("calendar.fields.repeat"), &repeat_text(&item, &rule));
        repeats.set_visible(item["recurring"] == true);
        facts.add(&repeats);
        let (location, notes) = (str_of(&item, "location"), str_of(&item, "notes"));
        // One that is only a link has a row for it below.
        let is_link = super::events::links(&location) == [location.trim()];
        if !location.trim().is_empty() && !is_link {
            facts.add(&said(t("calendar.fields.location"), location.trim()));
        }
        link_rows(&self, &facts, &format!("{location} {notes}"));
        let in_calendar = match &calendar {
            Some(calendar) if read_only => {
                let name = calendar_label(calendar);
                Some(format!("{name} · {}", t("calendar.readOnly")))
            }
            Some(calendar) => Some(calendar_label(calendar)),
            None => of_item.is_empty().then(|| self.kept_here().to_string()),
        };
        if let Some(name) = in_calendar {
            let row = said(t("calendar.fields.calendar"), &name);
            let color = calendar.as_ref().map(|calendar| str_of(calendar, "color"));
            if let Some(dot) = color.and_then(|color| calendars::dot(&color)) {
                row.add_suffix(&dot);
            }
            facts.add(&row);
        }
        let alerts_all_day = item["alerts_all_day"].as_bool().unwrap_or(all_day);
        facts.add(&said(
            t("calendar.alert.label"),
            &alerts_text(&item["alerts"], alerts_all_day, defaults),
        ));

        let people = adw::PreferencesGroup::builder()
            .title(t("calendar.participants"))
            .visible(false)
            .build();
        let noted = adw::PreferencesGroup::builder()
            .title(t("contacts.notes"))
            .visible(!notes.trim().is_empty())
            .build();
        let text = label(notes.trim(), &[]);
        text.set_wrap(true);
        text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        text.set_ellipsize(gtk::pango::EllipsizeMode::None);
        text.set_selectable(true);
        noted.add(&text);
        let more = adw::PreferencesGroup::new();

        let page = adw::PreferencesPage::new();
        for group in [&named, &facts, &people, &noted, &more] {
            page.add(group);
        }
        let header = adw::HeaderBar::new();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title(t("calendar.scope.this"))
            .content_width(460)
            .content_height(560)
            .child(&view)
            .build();
        if !read_only {
            let edit = gtk::Button::with_label(t("buttons.edit"));
            let (w, item, shown) = (Rc::downgrade(&self), item.clone(), dialog.downgrade());
            edit.connect_clicked(move |_| {
                if let Some(dialog) = shown.upgrade() {
                    dialog.force_close();
                }
                if let Some(w) = w.upgrade() {
                    w.edit_event(item.clone());
                }
            });
            header.pack_start(&edit);
            dialog.set_focus(Some(&edit));
        }
        self.event_actions(&more, &item, read_only, &dialog);
        show_people(&people, &item, &Value::Null);
        dialog.present(Some(&self.window));

        // Who it is between, and an invitation's repeat: what the calendar
        // leaves out. Without them, the rest still shows.
        let params = json!({ "event_id": item["id"], "occurrence": item["occurrence"] });
        let Ok(details) = self.core.call("calendar.get", params).await else {
            return;
        };
        let event = &details["event"];
        if event.is_null() {
            return;
        }
        if rule.is_empty() {
            repeats.set_subtitle(&repeat_text(&item, &str_of(event, "repeat")));
        }
        show_people(&people, &item, &details);
    }
}

/// When an event's alerts come, one to a line.
fn alerts_text(alerts: &Value, all_day: bool, defaults: (i64, i64)) -> String {
    let Some(leads) = alerts.as_array() else {
        let lead = if all_day { defaults.1 } else { defaults.0 };
        return tf(
            "calendar.alert.default",
            &[("value", &alert_label(lead, all_day))],
        );
    };
    let leads: Vec<String> = leads
        .iter()
        .filter_map(Value::as_i64)
        .map(|lead| alert_label(lead, all_day))
        .collect();
    if leads.is_empty() {
        alert_label(super::events::NO_ALERT, all_day)
    } else {
        leads.join("\n")
    }
}

/// Fill `group` with who an event is between, and what they answered. Called
/// once before they are known, for the user's own answer, and once after.
fn show_people(group: &adw::PreferencesGroup, item: &Value, details: &Value) {
    let response = match str_of(&details["event"], "response") {
        response if response.is_empty() => str_of(item, "response"),
        response => response,
    };
    let own = own_answer(&response);
    group.set_description(own);
    let organizer = name_of(&details["organizer"]);
    if !organizer.is_empty() {
        let address = str_of(&details["organizer"], "addr");
        let row = adw::ActionRow::builder()
            .title(tf("invite.organizer", &[("name", &organizer)]))
            .use_markup(false)
            .build();
        if address != organizer {
            row.set_subtitle(&address);
        }
        group.add(&row);
    }
    let attendees = details["attendees"].as_array();
    for attendee in attendees.into_iter().flatten() {
        group.add(&participant(attendee));
    }
    let none = attendees.is_none_or(Vec::is_empty);
    group.set_visible(own.is_some() || !organizer.is_empty() || !none);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeat_is_told_or_named() {
        let here = json!({ "source": "event", "calendar": "" });
        let synced = json!({ "source": "event", "calendar": "c" });
        let invite = json!({ "source": "invite", "calendar": "c" });
        assert_eq!(
            repeat_text(&here, "FREQ=MONTHLY;BYDAY=-1FR"),
            "Every month on the last Friday"
        );
        assert_eq!(
            repeat_text(&here, "weekly"),
            t("calendar.repeat.weekly").to_string()
        );
        assert_eq!(repeat_text(&here, ""), t("calendar.repeat.custom"));
        assert_eq!(repeat_text(&synced, ""), t("calendar.repeat.serverRule"));
        assert_eq!(repeat_text(&invite, ""), "Repeats");
    }

    #[test]
    fn answers_are_told() {
        let words = |partstat| answer(partstat, "Ann").map(|(_, _, words)| words);
        assert_eq!(words("accepted").as_deref(), Some("Ann accepted"));
        assert_eq!(words("needs-action"), None);
        assert_eq!(words("delegated"), None);
        assert_eq!(own_answer("needs-action"), Some("Not answered yet"));
        assert_eq!(own_answer(""), None);
    }

    #[test]
    fn alerts_are_told() {
        assert_eq!(
            alerts_text(&json!([60, 2880]), false, (10, 0)),
            "1 hour before\n2 days before"
        );
        assert_eq!(alerts_text(&json!([]), false, (10, 0)), "None");
        let default = alerts_text(&Value::Null, false, (60, 0));
        assert!(default.contains("1 hour before"), "{default}");
    }
}
