//! Telling when an event starts or a task is due, while the app runs. The
//! core plans the reminders, and keeps which were given across restarts and
//! among Meron's apps.

use super::outbox::{ask_time, presets};
use super::when::on_day;
use super::{ICON_NAME, Target, Window, long_date, notifies_by_freedesktop, str_of};
use adw::prelude::*;
use chrono::{Local, NaiveDateTime, Timelike};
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

/// The quick times to be reminded of mail at, as in Meron: a few hours from
/// now while that is still today, tomorrow morning and Monday morning.
fn quick_times(now: NaiveDateTime) -> Vec<(&'static str, NaiveDateTime)> {
    let mut times = presets(now);
    times.retain(|(name, _)| *name != "Tomorrow Afternoon");
    let later = now.hour() + 3;
    if later < 24 {
        times.insert(0, ("Later Today", on_day(now.date(), 0, later)));
    }
    times
}

/// What a click on a reminder is about: the mail its task was made from, or
/// else its kind.
fn target_of(reminder: &Value) -> String {
    Some(str_of(reminder, "thread_id"))
        .filter(|thread| thread.contains('#'))
        .unwrap_or_else(|| str_of(reminder, "kind"))
}

/// Where a reminder of mail goes among `lists`: the open one of its `tasks`
/// to move, or else the list for a new one. Only a list that can be changed
/// and keeps a time of day will do, which Google's don't.
fn place_for(lists: &Value, picked: &str, tasks: &Value) -> (Option<String>, String) {
    let timed: Vec<String> = lists["lists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|list| list["read_only"] != true && list["provider"] != "google")
        .map(|list| str_of(list, "id"))
        .collect();
    let task = tasks["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|task| task["done"] != true && timed.contains(&str_of(task, "list_id")))
        .map(|task| str_of(task, "id"));
    let shown = super::task_lists::shown_list(lists, picked);
    let list = if timed.contains(&shown) {
        shown
    } else {
        timed.first().cloned().unwrap_or_default()
    };
    (task, list)
}

impl Window {
    // feature: tasks.remind
    /// Ask when to be reminded of a conversation. The reminder is its task,
    /// due then: one it has already is moved there rather than copied.
    pub fn ask_to_remind(self: &Rc<Self>, title: &str, account: &str, thread: &str) {
        let w = self.clone();
        let (title, account) = (title.to_string(), account.to_string());
        let thread = thread.to_string();
        glib::spawn_future_local(async move {
            let quick = quick_times(Local::now().naive_local());
            let says = "Meron reminds you while it’s running.";
            let row = ("At", "_Remind Me");
            let Some(at) = ask_time(&w.front(), ("Remind Me", says), row, quick, None).await else {
                return;
            };
            match w.set_reminder(&title, &account, &thread, at).await {
                Ok(()) => w.say(&format!("Reminder set for {}", long_date(at))),
                Err(err) => w.say(&err),
            }
        });
    }

    async fn set_reminder(
        &self,
        title: &str,
        account: &str,
        thread: &str,
        at: i64,
    ) -> Result<(), String> {
        let lists = self.core.call("tasks.lists", json!({})).await?;
        let of = json!({ "thread_id": thread });
        let tasks = self.core.call("tasks.forThread", of).await?;
        let picked = self.panels.picked_list.borrow().clone();
        let (task, list) = place_for(&lists, &picked, &tasks);
        let (method, params) = match task {
            Some(id) => (
                "tasks.update",
                json!({ "task_id": id, "due_at": at, "due_has_time": true }),
            ),
            None => (
                "tasks.create",
                json!({
                    "list_id": list, "title": title, "account": account,
                    "thread_id": thread, "due_at": at, "due_has_time": true,
                }),
            ),
        };
        self.core.call(method, params).await.map(|_| ())
    }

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
        let target = target_of(reminder).to_variant();
        notification.set_default_action_and_target_value("app.show-reminder", Some(&target));
        app.send_notification(Some(&str_of(reminder, "key")), &notification);
    }

    /// Come forward showing what a reminder was about.
    pub fn show_reminder(self: &Rc<Self>, target: &str) {
        self.window.present();
        if target.contains('#') {
            if self.on_calendar() {
                self.leave_full_calendar();
            }
            let thread = json!({ "thread_id": target });
            self.clone().open_thread(thread, Target::NewTab);
        } else if target == "tasks" {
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
    fn mail_is_reminded_of_later_today_while_there_is_time() {
        let names = |now: &str| -> Vec<String> {
            let now = NaiveDateTime::parse_from_str(now, "%Y-%m-%d %H:%M").unwrap();
            quick_times(now)
                .iter()
                .map(|(name, at)| format!("{name} {}", at.format("%d %H:%M")))
                .collect()
        };
        // A Wednesday.
        let next = ["Tomorrow Morning 05 08:00", "Monday Morning 09 08:00"];
        assert_eq!(names("2026-03-04 21:10"), next);
        assert_eq!(
            names("2026-03-04 20:59"),
            ["Later Today 04 23:00", next[0], next[1]]
        );
    }

    #[test]
    fn a_reminder_of_mail_moves_its_open_task() {
        let lists = json!({ "default_list_id": "g", "lists": [
            { "id": "g", "provider": "google" },
            { "id": "shared", "read_only": true },
            { "id": "own" }, { "id": "work" },
        ] });
        let tasks = json!({ "tasks": [
            { "id": "1", "list_id": "own", "done": true },
            { "id": "2", "list_id": "g" },
            { "id": "3", "list_id": "work" },
        ] });
        let place = |picked: &str, tasks: &Value| place_for(&lists, picked, tasks);
        assert_eq!(place("", &tasks).0.as_deref(), Some("3"));
        assert_eq!(place("work", &Value::Null), (None, "work".into()));
        // The default one keeps no time of day.
        assert_eq!(place("", &Value::Null), (None, "own".into()));
    }

    #[test]
    fn a_reminder_of_mail_opens_it() {
        let mail = json!({ "kind": "tasks", "thread_id": "ann#INBOX#t.x" });
        assert_eq!(target_of(&mail), "ann#INBOX#t.x");
        assert_eq!(target_of(&json!({ "kind": "tasks" })), "tasks");
    }

    #[test]
    fn a_reminder_says_what_it_is_for() {
        assert_eq!(body(&json!({ "kind": "tasks", "body": "" })), "Tasks");
        assert_eq!(
            body(&json!({ "kind": "calendar", "body": "14:00 · Room 2" })),
            "Calendar · 14:00 · Room 2"
        );
    }
}
