//! Telling when an event starts or a task is due, while the app runs. The
//! core plans the reminders, and keeps which were given across restarts and
//! among Meron's apps.

use super::{ICON_NAME, Window, notifies_by_freedesktop, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::rc::Rc;
use std::time::Duration;

/// How often to look for reminders that have come due, as in Meron.
const EVERY: Duration = Duration::from_secs(30);

/// A reminder's text under its title.
fn body(reminder: &Value) -> String {
    let kind = if reminder["kind"] == "tasks" {
        "Tasks"
    } else {
        "Calendar"
    };
    match str_of(reminder, "body") {
        more if more.is_empty() => kind.to_string(),
        more => format!("{kind} · {more}"),
    }
}

impl Window {
    // feature: calendar.reminders
    pub fn start_reminders(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                match w.upgrade() {
                    Some(w) => w.give_reminders().await,
                    None => return,
                }
                glib::timeout_future(EVERY).await;
            }
        });
    }

    async fn give_reminders(self: &Rc<Self>) {
        let due = match self
            .core
            .call("reminders.list", json!({ "due_only": true }))
            .await
        {
            Ok(due) => due,
            // The core may be waiting for another app to quit.
            Err(_) => return,
        };
        let now = glib::real_time() / 1_000_000;
        for reminder in due["reminders"].as_array().into_iter().flatten() {
            if reminder["at"].as_i64().unwrap_or(0) > now {
                break;
            }
            // Claimed first, so it is given once: the event may have changed
            // meanwhile, or another app have given it.
            let params = json!({ "key": reminder["key"] });
            match self.core.call("reminders.claim", params).await {
                Ok(claim) if claim["reminder"].is_object() => self.remind(&claim["reminder"]),
                Ok(_) => {}
                Err(err) => eprintln!("meron-gnome: reminders.claim: {err}"),
            }
        }
    }

    pub fn remind(&self, reminder: &Value) {
        let Some(app) = self.window.application() else {
            return;
        };
        // GLib takes no NUL inside a string, and an invitation may carry one.
        let text = |text: String| text.replace('\0', "");
        let notification = gio::Notification::new(&text(str_of(reminder, "title")));
        let body = text(body(reminder));
        let body = if notifies_by_freedesktop() {
            glib::markup_escape_text(&body).to_string()
        } else {
            body
        };
        notification.set_body(Some(&body));
        notification.set_icon(&gio::ThemedIcon::new(ICON_NAME));
        notification.set_priority(gio::NotificationPriority::High);
        let kind = str_of(reminder, "kind");
        notification
            .set_default_action_and_target_value("app.show-reminder", Some(&kind.to_variant()));
        app.send_notification(Some(&str_of(reminder, "key")), &notification);
    }

    /// Come forward showing what a reminder was about.
    pub fn show_reminder(self: &Rc<Self>, kind: &str) {
        self.window.present();
        if kind == "tasks" {
            self.set_panel("tasks");
        } else if !self.on_calendar() {
            self.set_panel("calendar");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reminder_says_what_it_is_for() {
        assert_eq!(body(&json!({ "kind": "tasks", "body": "" })), "Tasks");
        assert_eq!(
            body(&json!({ "kind": "calendar", "body": "14:00 · Room 2" })),
            "Calendar · 14:00 · Room 2"
        );
    }
}
