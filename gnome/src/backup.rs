//! The accounts, feeds and settings in one file, and back, as in Meron.
//! Mail isn't in it: it comes from the servers again.

use super::{Window, ask, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// What bringing a backup back did, in words.
fn outcome(summary: &Value, missing: &[String]) -> String {
    let count = |key: &str| summary[key].as_u64().unwrap_or(0);
    let some = |count: u64, one: &str| match count {
        1 => format!("Restored 1 {one}"),
        count => format!("Restored {count} {one}s"),
    };
    if !missing.is_empty() {
        // Before any count: mail there stays unreadable until it is brought in.
        return format!(
            "Restored, but the backup has no encryption key for {}: import it in the account's \
             settings to read encrypted mail",
            missing.join(", ")
        );
    }
    match (count("accounts"), count("contacts"), count("skipped")) {
        (0, contacts, _) if contacts > 0 => some(contacts, "contact"),
        (0, _, skipped) if skipped > 0 => "Everything in this backup is here already".into(),
        (accounts, ..) => some(accounts, "account"),
    }
}

impl Window {
    pub fn backup_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Backup")
            .description(
                "Your accounts, feeds and settings in a file. Mail isn't included: it comes from \
                 the servers again.",
            )
            .build();
        for (title, run) in [
            ("Back Up…", Window::back_up as fn(&Rc<Window>, &gtk::Widget)),
            ("Restore…", Window::restore),
        ] {
            let row = adw::ButtonRow::builder().title(title).build();
            let w = Rc::downgrade(self);
            row.connect_activated(move |row| {
                if let Some(w) = w.upgrade() {
                    run(&w, row.upcast_ref());
                }
            });
            group.add(&row);
        }
        group
    }

    fn back_up(self: &Rc<Self>, over: &gtk::Widget) {
        let with = adw::SwitchRow::builder()
            .title("Include Passwords")
            .subtitle("Restored accounts then connect without signing in again")
            .build();
        let first = adw::PasswordEntryRow::builder().title("Passphrase").build();
        let again = adw::PasswordEntryRow::builder()
            .title("Passphrase Again")
            .build();
        let what = adw::PreferencesGroup::new();
        what.add(&with);
        let secret = adw::PreferencesGroup::builder()
            .description("Encrypts the file. Without it, nobody can open the backup, you included.")
            .build();
        secret.add(&first);
        secret.add(&again);
        let (w, on, typed) = (self.clone(), with.clone(), first.clone());
        let (form, done) = feeds::form("Back Up", "Save…", &[&what, &secret], move || {
            let (w, secrets, passphrase) = (w.clone(), on.is_active(), typed.text().to_string());
            async move {
                let day = glib::DateTime::now_local()
                    .and_then(|now| now.format("%Y-%m-%d"))
                    .map(|day| day.to_string())
                    .unwrap_or_default();
                let name = format!("meron-backup-{day}.json");
                let Some(path) = ask::save_as(&w.window, "Save Backup", &name).await else {
                    return Err(String::new());
                };
                let params = json!({
                    "include_secrets": secrets,
                    "passphrase": passphrase,
                    "platform": "desktop",
                    "app_version": super::app_version(),
                });
                let answer = w.core.call("backup.export", params).await?;
                let data = str_of(&answer, "backup");
                if data.is_empty() {
                    return Err("There is nothing to back up".into());
                }
                ask::write_file(&path, data.into_bytes(), true)
                    .await
                    .map_err(|err| format!("Couldn't write the file: {err}"))?;
                w.say_in_front("Backup saved");
                Ok(())
            }
        });
        let ready = {
            // The rows run this themselves: held here, they and the
            // passphrase typed would outlive the form.
            let (with, first, again) = (with.downgrade(), first.downgrade(), again.downgrade());
            let done = done.downgrade();
            move || {
                let (Some(with), Some(first), Some(again)) =
                    (with.upgrade(), first.upgrade(), again.upgrade())
                else {
                    return;
                };
                // Passwords never go into a file anyone can read.
                let needed = with.is_active() && first.text().is_empty();
                if let Some(done) = done.upgrade() {
                    done.set_sensitive(!needed && first.text() == again.text());
                }
                first.set_title(if with.is_active() {
                    "Passphrase"
                } else {
                    "Passphrase (Optional)"
                });
            }
        };
        ready();
        let on_switch = ready.clone();
        with.connect_active_notify(move |_| on_switch());
        for entry in [&first, &again] {
            let ready = ready.clone();
            entry.connect_changed(move |_| ready());
        }
        form.present(Some(over));
    }

    fn restore(self: &Rc<Self>, _over: &gtk::Widget) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let picked = ask::open_file(&w.window, "Open Backup", "Meron Backups", &["json"]);
            let Some(path) = picked.await else { return };
            let text = match ask::read_text(&path).await {
                Ok(text) => text,
                Err(err) => return w.say_in_front(&format!("Couldn't read the file: {err}")),
            };
            let mut hint = "This backup is encrypted.";
            let mut passphrase = String::new();
            let summary = loop {
                let params = json!({ "backup": text, "passphrase": passphrase });
                match w.core.call("backup.import", params).await {
                    Ok(answer) if answer["needs_passphrase"] == true => {}
                    Ok(summary) => break summary,
                    Err(err) if err.contains("wrong passphrase") => {
                        hint = "That passphrase didn't open the backup.";
                    }
                    Err(err) => return w.say_in_front(&format!("Couldn't restore: {err}")),
                }
                let front = w.front();
                let typed =
                    ask::secret(&front, "Passphrase", hint, "Passphrase", "_Restore", false);
                match typed.await {
                    Some(typed) => passphrase = typed,
                    None => return,
                }
            };
            w.everything_changed().await;
            let missing: Vec<String> = summary["openpgp_missing_secret"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|id| match w.account(id) {
                    Some(account) => str_of(&account, "email"),
                    None => id.to_string(),
                })
                .collect();
            w.say_in_front(&outcome(&summary, &missing));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_says_what_matters() {
        let said = |summary: Value| outcome(&summary, &[]);
        assert_eq!(said(json!({ "accounts": 1 })), "Restored 1 account");
        assert_eq!(
            said(json!({ "accounts": 2, "contacts": 5 })),
            "Restored 2 accounts"
        );
        assert_eq!(
            said(json!({ "accounts": 0, "contacts": 5, "skipped": 1 })),
            "Restored 5 contacts"
        );
        assert_eq!(
            said(json!({ "accounts": 0, "skipped": 1 })),
            "Everything in this backup is here already"
        );
        let missing = outcome(&json!({ "accounts": 1 }), &["a@example.org".into()]);
        assert!(missing.contains("no encryption key for a@example.org"));
    }
}
