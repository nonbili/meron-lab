//! What accounts for calendars and for contacts have in common: adding one
//! on a CalDAV or CardDAV server or by signing in with Google, its password,
//! and what hasn't reached the server when it goes.

use super::i18n::{because, fill_in, t, tf};
use super::online_accounts::Account;
use super::{Window, ask, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// One of the two kinds: the core's names for it, and people's.
pub struct Kind {
    pub method: &'static str,
    discover: &'static str,
    add: &'static str,
    add_google: &'static str,
    pub google: &'static str,
}

// feature: calendar.google
pub static CALENDARS: Kind = Kind {
    method: "caldav",
    discover: "caldav.discoverServer",
    add: "caldav.add",
    add_google: "caldav.addGoogle",
    google: "google_calendar",
};

// feature: contacts.google
pub static CONTACTS: Kind = Kind {
    method: "carddav",
    discover: "carddav.discoverServer",
    add: "carddav.add",
    add_google: "carddav.addGoogle",
    google: "google_contacts",
};

/// The mail account that signs in with `login` and a password, which its
/// provider usually takes for calendars and contacts too.
fn mail_account_for(accounts: &[Value], login: &str) -> Option<String> {
    let login = login.trim().to_lowercase();
    accounts
        .iter()
        .filter(|account| account["auth_type"] == "password" && account["needs_reconnect"] != true)
        .find(|account| {
            let user = match str_of(account, "username") {
                user if user.is_empty() => str_of(account, "email"),
                user => user,
            };
            !login.is_empty() && user.trim().to_lowercase() == login
        })
        .map(|account| str_of(account, "id"))
}

/// When an account last synced, or what went wrong.
pub fn status(account: &Value) -> String {
    let error = str_of(account, "last_error");
    if !error.is_empty() {
        return because(t("mail.toast.syncFailed"), &error);
    }
    match account["last_sync_at"].as_i64().unwrap_or(0) {
        0 => t("settings.calendars.notSynced").to_string(),
        at => tf(
            "settings.calendars.lastSynced",
            &[("time", &super::long_date(at))],
        ),
    }
}

/// How often an account syncs, in minutes; 0 when only asked to.
const INTERVALS: [i64; 5] = [5, 15, 30, 60, 0];

impl Window {
    /// Whether to go on although changes made here haven't reached the
    /// server and would be lost.
    pub async fn discard_unsent(&self, unsent: i64) -> bool {
        let body = tf("settings.calendars.unsentConfirm", &[("count", &unsent)]);
        ask::confirm(
            &self.front(),
            t("settings.calendars.unsentTitle"),
            &body,
            t("buttons.discard"),
            true,
        )
        .await
    }

    /// Call `method`, and once more, discarding, if changes made here haven't
    /// reached the server and may go. Whether it was done.
    pub async fn call_unless_unsent(&self, method: &str, mut params: Value) -> bool {
        loop {
            match self.core.call(method, params.clone()).await {
                Ok(answer) => {
                    let unsent = answer["unsent"].as_i64().unwrap_or(0);
                    if unsent == 0 {
                        return true;
                    }
                    if !self.discard_unsent(unsent).await {
                        return false;
                    }
                    params["discard_unsent"] = json!(true);
                }
                Err(err) => {
                    self.say_in_front(&because(t("mobile.status.accountSettingsFailed"), &err));
                    return false;
                }
            }
        }
    }

    /// Add an account on a server. Its address is looked up from the email.
    pub fn add_dav(self: &Rc<Self>, kind: &'static Kind, then: Rc<dyn Fn()>) {
        self.add_dav_from(kind, None, then);
    }

    /// The same, filled in from one of the desktop's accounts, whose password
    /// does where none is typed.
    pub fn add_dav_from(
        self: &Rc<Self>,
        kind: &'static Kind,
        online: Option<Account>,
        then: Rc<dyn Fn()>,
    ) {
        let username = adw::EntryRow::builder()
            .title(t("settings.calendars.username"))
            .build();
        let server = adw::EntryRow::builder()
            .title(t("settings.calendars.server"))
            .build();
        let password = adw::PasswordEntryRow::builder()
            .title(t("accounts.fields.password"))
            .build();
        let name = adw::EntryRow::builder()
            .title(t("settings.calendars.accountNameOptional"))
            .build();
        let group = adw::PreferencesGroup::builder()
            .description(t(if online.is_some() {
                "accounts.online.passwordHint"
            } else {
                "settings.calendars.passwordHint"
            }))
            .build();
        for row in [
            username.upcast_ref::<gtk::Widget>(),
            server.upcast_ref(),
            password.upcast_ref(),
        ] {
            group.add(row);
        }
        if kind.method == "caldav" {
            group.add(&name);
        }
        let find: Rc<dyn Fn()> = {
            let (w, username, server) = (
                Rc::downgrade(self),
                username.downgrade(),
                server.downgrade(),
            );
            let asked: RefCell<String> = RefCell::default();
            Rc::new(move || {
                let (Some(w), Some(username), Some(server)) =
                    (w.upgrade(), username.upgrade(), server.upgrade())
                else {
                    return;
                };
                let email = username.text().trim().to_string();
                // Once per address, and never over one typed.
                if !email.contains('@')
                    || !server.text().is_empty()
                    || asked.replace(email.clone()) == email
                {
                    return;
                }
                glib::spawn_future_local(async move {
                    let found = w.core.call(kind.discover, json!({ "email": email })).await;
                    let url = found.map(|found| str_of(&found, "server_url"));
                    if let Ok(url) = url
                        && server.text().is_empty()
                        && username.text().trim() == email
                    {
                        server.set_text(&url);
                    }
                });
            })
        };
        let focus = gtk::EventControllerFocus::new();
        let on_leave = find.clone();
        focus.connect_leave(move |_| on_leave());
        username.add_controller(focus);
        username.connect_entry_activated(move |_| find());
        // The password goes only to the server and login it is for.
        let is_online = {
            let online = online.clone();
            move |login: &str, url: &str| {
                let dav = online.as_ref().and_then(|account| account.dav(kind));
                dav.is_some_and(|dav| dav.username == login.trim() && dav.server == url.trim())
            }
        };
        // The mail account's password does where none is typed, unless the form
        // is of the desktop's account: edited, it needs one typed.
        let from_mail = online.is_none();
        let name_password: Rc<dyn Fn()> = {
            let (w, username, server, secret) = (
                Rc::downgrade(self),
                username.downgrade(),
                server.downgrade(),
                password.downgrade(),
            );
            let is_online = is_online.clone();
            Rc::new(move || {
                let (Some(w), Some(username), Some(server), Some(secret)) = (
                    w.upgrade(),
                    username.upgrade(),
                    server.upgrade(),
                    secret.upgrade(),
                ) else {
                    return;
                };
                let login = username.text();
                secret.set_title(t(if is_online(&login, &server.text()) {
                    "accounts.online.password"
                } else if from_mail && mail_account_for(&w.accounts.borrow(), &login).is_some() {
                    "settings.calendars.passwordFromMail"
                } else {
                    "accounts.fields.password"
                }));
            })
        };
        for row in [&username, &server] {
            let name_password = name_password.clone();
            row.connect_changed(move |_| name_password());
        }
        if let Some(dav) = online.as_ref().and_then(|account| account.dav(kind)) {
            server.set_text(&dav.server);
            username.set_text(&dav.username);
        }

        let (w, first) = (self.clone(), username.clone());
        let title = if kind.method == "caldav" {
            t("settings.calendars.add")
        } else {
            t("contacts.addressBooksAdd")
        };
        let (dialog, _) = feeds::form(
            title,
            t("settings.calendars.connect"),
            &[&group],
            move || {
                let (login, url) = (
                    username.text().trim().to_string(),
                    server.text().trim().to_string(),
                );
                let secret = password.text().to_string();
                let mailbox = mail_account_for(&w.accounts.borrow(), &login).filter(|_| from_mail);
                let online = online
                    .clone()
                    .filter(|_| secret.is_empty() && is_online(&login, &url));
                let mut params = json!({
                    "server_url": url,
                    "username": login,
                    "password": secret,
                });
                if kind.method == "caldav" {
                    params["display_name"] = json!(name.text().trim());
                }
                let ready = if login.is_empty() || url.is_empty() {
                    Err(fill_in(if login.is_empty() {
                        "settings.calendars.username"
                    } else {
                        "profiles.serverAddress"
                    }))
                } else if secret.is_empty() && online.is_none() {
                    mailbox
                        .map(|id| params["mail_account_id"] = json!(id))
                        .ok_or(fill_in("profiles.password"))
                } else {
                    Ok(())
                };
                let (w, then) = (w.clone(), then.clone());
                async move {
                    ready?;
                    if let Some(online) = online {
                        params["password"] = json!(online.dav_password(kind).await?);
                    }
                    let added = w.core.call(kind.add, params).await?;
                    if kind.method == "carddav" {
                        // Calendars are read as one is added; contacts wait to be
                        // asked for. The account is there even if that fails.
                        let account = json!({ "account_id": added["account_id"] });
                        if let Err(err) = w.core.call("carddav.sync", account).await {
                            w.say_in_front(&because(t("mobile.status.loadFailed"), &err));
                        }
                    }
                    then();
                    Ok(())
                }
            },
        );
        dialog.present(Some(&self.front()));
        first.grab_focus();
    }

    /// Add a Google account's calendars or contacts, or, with its id, sign
    /// in to it again.
    pub fn add_google(
        self: &Rc<Self>,
        kind: &'static Kind,
        account: Option<(String, String)>,
        then: Rc<dyn Fn()>,
    ) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let (id, email) = match account {
                Some(known) => known,
                None => {
                    // Most likely that of a mail account.
                    let likely = w
                        .accounts
                        .borrow()
                        .iter()
                        .find(|account| account["provider"] == "gmail")
                        .map(|account| str_of(account, "email"))
                        .unwrap_or_default();
                    let email = ask::text(
                        &w.front(),
                        &tf("accounts.oauth.signInWith", &[("provider", &"Google")]),
                        t("accounts.providers.gmailDescription"),
                        t("accounts.fields.emailAddress"),
                        &likely,
                        t("profiles.continue"),
                    )
                    .await;
                    match email {
                        Some(email) => (String::new(), email),
                        None => return,
                    }
                }
            };
            match w
                .connect_google(kind.google, kind.add_google, &email, &id)
                .await
            {
                Ok(Some(answer)) => {
                    then();
                    // Connected, but its first sync failed.
                    let failed = str_of(&answer, "sync_error");
                    if !failed.is_empty() {
                        w.say_in_front(&because(t("mail.toast.syncFailed"), &failed));
                    }
                }
                Ok(None) => {}
                Err(err) => w.say_in_front(&because(
                    t(if kind.method == "caldav" {
                        "settings.calendars.addFailed"
                    } else {
                        "contacts.addressBooksFailed"
                    }),
                    &err,
                )),
            }
        });
    }

    /// How often an account syncs.
    pub fn interval_row(self: &Rc<Self>, account: &Value) -> adw::ComboRow {
        let now = account["sync_interval"].as_i64().unwrap_or(INTERVALS[1]);
        let mut minutes = INTERVALS.to_vec();
        if !minutes.contains(&now) {
            minutes.insert(0, now);
        }
        let names: Vec<String> = minutes
            .iter()
            .map(|minutes| match minutes {
                0 => t("settings.calendars.syncManually").to_string(),
                minutes => tf("settings.calendars.minutes", &[("count", &minutes)]),
            })
            .collect();
        let at = minutes.iter().position(|known| *known == now).unwrap_or(0);
        let (w, id) = (Rc::downgrade(self), account["id"].clone());
        ask::combo(t("sync.title"), "", &names, at, move |picked| {
            let params = json!({ "account_id": id, "minutes": minutes[picked] });
            let w = w.upgrade();
            async move {
                match w {
                    Some(w) => w.change_dav("caldav.setSyncInterval", params).await,
                    None => false,
                }
            }
        })
    }

    /// Call `method`, saying so over the dialog when it fails. Whether it
    /// was done.
    pub async fn change_dav(&self, method: &str, params: Value) -> bool {
        let result = self.core.call(method, params).await;
        if let Err(err) = &result {
            self.say_in_front(&because(t("mobile.status.accountSettingsFailed"), &err));
        }
        result.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mail_accounts_password_is_known_by_its_login() {
        let accounts = [
            json!({ "id": "g", "auth_type": "oauth", "email": "ann@example.org" }),
            json!({ "id": "a", "auth_type": "password", "email": "ann@example.org", "username": "" }),
            json!({ "id": "b", "auth_type": "password", "email": "bob@example.org", "username": "bob" }),
        ];
        let id = |login: &str| mail_account_for(&accounts, login);
        assert_eq!(id(" Ann@Example.org ").as_deref(), Some("a"));
        assert_eq!(id("bob").as_deref(), Some("b"));
        assert_eq!(id("bob@example.org"), None);
        assert_eq!(id(""), None);
    }
}
