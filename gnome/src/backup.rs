//! The accounts, feeds and settings in one file, and back, as in Meron.
//! Mail isn't in it: it comes from the servers again.

use super::i18n::{because, t, tf};
use super::{Window, ask, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// What a backup just saved lacks: passwords that were to be in it, and aren't
/// here.
fn lacking(answer: &Value) -> Option<String> {
    let missing = answer["missing_secret"].as_array().into_iter().flatten();
    let missing: Vec<&str> = missing.filter_map(Value::as_str).collect();
    (!missing.is_empty()).then(|| {
        tf(
            "settings.backup.exportedMissingPasswords",
            &[("accounts", &missing.join(", "))],
        )
    })
}

/// What is left to do after bringing a backup back: `missing` names the
/// accounts without their encryption key.
fn left_to_do(summary: &Value, missing: &[String]) -> Option<String> {
    let mut notices = Vec::new();
    if !missing.is_empty() {
        // Mail there stays unreadable until it is brought in.
        notices.push(tf(
            "settings.backup.missingEncryptionKey",
            &[("accounts", &missing.join(", "))],
        ));
    }
    if summary["forwarding_off"].as_u64().unwrap_or(0) > 0 {
        notices.push(t("settings.backup.forwardingOff").into());
    }
    (!notices.is_empty()).then(|| notices.join("\n\n"))
}

/// What bringing a backup back did, in words.
fn outcome(summary: &Value) -> String {
    let count = |key: &str| summary[key].as_u64().unwrap_or(0);
    match (count("accounts"), count("contacts"), count("skipped")) {
        (0, contacts, _) if contacts > 0 => {
            tf("settings.backup.restoredContacts", &[("count", &contacts)])
        }
        (0, _, skipped) if skipped > 0 => t("settings.backup.restoredNothingNew").into(),
        (accounts, ..) => tf("settings.backup.restored", &[("count", &accounts)]),
    }
}

impl Window {
    pub fn backup_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.backup.fileTitle"))
            .description(t("settings.backup.fileHint"))
            .build();
        for (title, run) in [
            (
                t("settings.backup.exportTitle"),
                Window::back_up as fn(&Rc<Window>, &gtk::Widget),
            ),
            (t("settings.backup.restoreAction"), Window::restore),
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
            .title(t("settings.backup.includeSecrets"))
            .subtitle(t("settings.backup.includeSecretsHint"))
            .build();
        let first = adw::PasswordEntryRow::builder()
            .title(t("crypto.enable.passphrase"))
            .build();
        let again = adw::PasswordEntryRow::builder()
            .title(t("settings.backup.passphraseConfirm"))
            .build();
        let what = adw::PreferencesGroup::new();
        what.add(&with);
        let secret = adw::PreferencesGroup::builder()
            .description(t("settings.backup.passphraseHint"))
            .build();
        secret.add(&first);
        secret.add(&again);
        let (w, on, typed) = (self.clone(), with.clone(), first.clone());
        let (form, done) = feeds::form(
            t("settings.backup.exportTitle"),
            t("buttons.save"),
            &[&what, &secret],
            move || {
                let (w, secrets, passphrase) =
                    (w.clone(), on.is_active(), typed.text().to_string());
                async move {
                    let day = glib::DateTime::now_local()
                        .and_then(|now| now.format("%Y-%m-%d"))
                        .map(|day| day.to_string())
                        .unwrap_or_default();
                    let name = format!("meron-backup-{day}.json");
                    let Some(path) =
                        ask::save_as(&w.window, t("settings.backup.exportTitle"), &name).await
                    else {
                        return Err(String::new());
                    };
                    let params = json!({
                        "include_secrets": secrets,
                        "passphrase": passphrase,
                        "platform": "desktop",
                        "app_version": super::app_version(),
                    });
                    let answer = w.core.call("backup.export", params).await?;
                    let data = super::unsent::left_out(&str_of(&answer, "backup"));
                    let Some(data) = data else {
                        return Err(t("settings.backup.exportFailed").into());
                    };
                    ask::write_file(&path, data.into_bytes(), true)
                        .await
                        .map_err(|err| because(t("mobile.android.fileSaveFailed"), &err))?;
                    match lacking(&answer) {
                        Some(lacking) => {
                            ask::tell(&w.window, t("settings.backup.exportTitle"), &lacking)
                        }
                        None => w.say_in_front(t("settings.backup.exported")),
                    }
                    Ok(())
                }
            },
        );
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
                    t("crypto.enable.passphrase")
                } else {
                    t("settings.backup.passphrase")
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
            let picked = ask::open_file(
                &w.window,
                t("settings.backup.restoreTitle"),
                t("settings.backup.fileTitle"),
                &["json"],
            );
            let Some(path) = picked.await else { return };
            let text = match ask::read_text(&path).await {
                Ok(text) => text,
                Err(err) => {
                    return w.say_in_front(&because(t("mobile.status.loadFailed"), &err));
                }
            };
            let mut hint = t("settings.backup.restoreSubtitle");
            let mut passphrase = String::new();
            let summary = loop {
                let params = json!({ "backup": text, "passphrase": passphrase });
                match w.core.call("backup.import", params).await {
                    Ok(answer) if answer["needs_passphrase"] == true => {}
                    Ok(summary) => break summary,
                    Err(err) if err.contains("wrong passphrase") => {
                        hint = t("settings.backup.wrongPassphrase");
                    }
                    Err(err) => {
                        return w.say_in_front(&because(t("settings.backup.restoreFailed"), &err));
                    }
                }
                let front = w.front();
                let typed = ask::secret(
                    &front,
                    t("crypto.enable.passphrase"),
                    hint,
                    t("crypto.enable.passphrase"),
                    t("settings.backup.restoreAction"),
                    false,
                );
                match typed.await {
                    Some(typed) => passphrase = typed,
                    None => return,
                }
            };
            // The settings it brought replaced what isn't in Drafts yet.
            w.core.unsent.write(&w.core).await;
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
            match left_to_do(&summary, &missing) {
                // Before any count.
                Some(left) => ask::tell(&w.front(), t("settings.backup.restoreTitle"), &left),
                None => w.say_in_front(&outcome(&summary)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_says_what_matters() {
        let said = |summary: Value| outcome(&summary);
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
            "Everything in this backup is already set up."
        );
    }

    #[test]
    fn what_is_left_to_do_comes_before_any_count() {
        assert_eq!(left_to_do(&json!({ "forwarding_off": 0 }), &[]), None);
        let off = t("settings.backup.forwardingOff");
        let summary = json!({ "accounts": 1, "forwarding_off": 2 });
        assert_eq!(left_to_do(&summary, &[]).as_deref(), Some(off));
        let both = left_to_do(&summary, &["a@example.org".into()]).unwrap();
        assert!(both.contains("no encryption key for a@example.org") && both.ends_with(off));
    }

    #[test]
    fn a_backup_says_whose_password_it_lacks() {
        assert_eq!(lacking(&json!({})), None);
        assert_eq!(lacking(&json!({ "missing_secret": [] })), None);
        let missing = json!({ "missing_secret": ["a@example.org", "b@example.org"] });
        let said = lacking(&missing).unwrap();
        assert!(said.contains("a@example.org, b@example.org"));
    }
}
