//! Where a calendar account connects and how, to read and to copy, and
//! changing a CalDAV server's address and login in place, as in Meron. Never
//! a password.

use super::i18n::{because, date, fill_in, t, tf};
use super::{Window, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// An address as typed, which may leave out https. None for none.
fn parse(address: &str) -> Option<glib::Uri> {
    let typed = address.trim();
    let full = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let uri = glib::Uri::parse(&full, glib::UriFlags::NONE).ok()?;
    uri.host()
        .is_some_and(|host| !host.is_empty())
        .then_some(uri)
}

fn port(uri: &glib::Uri) -> i32 {
    match (uri.port(), uri.scheme().as_str()) {
        (-1, "http") => 80,
        (-1, _) => 443,
        (port, _) => port,
    }
}

/// The server an address is on: a password goes to no other than the one it
/// was given for.
fn origin(address: &str) -> Option<(String, String, i32)> {
    let uri = parse(address)?;
    let host = uri.host()?.to_lowercase();
    Some((uri.scheme().to_lowercase(), host, port(&uri)))
}

/// An address to show: never with a login in it.
fn shown(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) if scheme.is_empty() => rest[at + 1..].to_string(),
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => address.to_string(),
    }
}

/// Whether a password to `address` would cross a network unencrypted: this
/// computer is none.
fn sends_plain_text(address: &str) -> bool {
    if !address.trim().to_lowercase().starts_with("http://") {
        return false;
    }
    let host = origin(address).map(|(_, host, _)| host).unwrap_or_default();
    !(host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback()))
}

/// What there is to say of a connection.
struct Detail {
    label: String,
    value: String,
    /// As it is copied, where that says less.
    copied: Option<String>,
}

fn details(account: &Value) -> Vec<Detail> {
    let google = account["google"] == true;
    let subscription = account["subscription"] == true;
    // A subscription's address is often its only secret: shown to the one who
    // has it, but not copied into a report for others to read.
    let secret = |address: &str| {
        let host = parse(address)?.host()?;
        subscription.then(|| format!("https://{host}/…"))
    };
    let mut all = Vec::new();
    let mut add = |label: &str, value: String, copied: Option<String>| {
        all.push(Detail {
            label: label.to_string(),
            value,
            copied,
        });
    };
    let server = str_of(account, "server_url");
    add(
        t("settings.calendars.accountName"),
        str_of(account, "name"),
        None,
    );
    let service = match (google, subscription) {
        (true, _) => "Google Calendar (CalDAV)",
        (_, true) => "iCalendar (.ics)",
        _ => "CalDAV",
    };
    add(t("settings.calendars.service"), service.into(), None);
    add(
        t("settings.calendars.server"),
        shown(&server),
        secret(&server),
    );
    if let Some(uri) = parse(&server) {
        add(t("accounts.fields.port"), port(&uri).to_string(), None);
    }
    let home = str_of(account, "home");
    if !home.is_empty() {
        add(t("settings.calendars.home"), shown(&home), None);
    }
    if !subscription {
        add(
            t("settings.calendars.username"),
            str_of(account, "username"),
            None,
        );
        let method = if google {
            "Google (OAuth 2.0)"
        } else {
            t("settings.calendars.password")
        };
        add(t("settings.account.signInMethod"), method.into(), None);
    }
    let error = str_of(account, "last_error");
    let synced = account["last_sync_at"].as_i64().unwrap_or(0);
    let status = if !error.is_empty() {
        tf("settings.calendars.syncFailed", &[("error", &error)])
    } else if synced > 0 {
        t("settings.calendars.connected").to_string()
    } else {
        t("settings.calendars.notSynced").to_string()
    };
    add(t("settings.calendars.status"), status, None);
    let last = match synced {
        0 => "—".to_string(),
        at => date(super::when::local_of(at), "%-d %b %Y, %H:%M"),
    };
    add(t("settings.calendars.lastSync"), last, None);
    for calendar in account["calendars"].as_array().into_iter().flatten() {
        let access = if calendar["read_only"] == true {
            t("calendar.readOnly")
        } else {
            t("settings.calendars.readWrite")
        };
        let line = |address: &str| match address {
            "" => access.to_string(),
            address => format!("{access} · {address}"),
        };
        let url = str_of(calendar, "url");
        let name = str_of(calendar, "name");
        add(
            &name,
            line(&shown(&url)),
            secret(&url).map(|url| line(&url)),
        );
    }
    all
}

/// The details as text, for a report.
fn to_copy(details: &[Detail]) -> String {
    let lines = details.iter().map(|detail| {
        let value = detail.copied.as_ref().unwrap_or(&detail.value);
        format!("{}: {value}", detail.label)
    });
    lines.collect::<Vec<_>>().join("\n")
}

impl Window {
    /// Show how a calendar account connects. `then` runs when it was changed.
    pub fn show_connection(self: &Rc<Self>, account: &Value, then: Rc<dyn Fn()>) {
        let group = adw::PreferencesGroup::new();
        let details = details(account);
        for detail in &details {
            group.add(
                &adw::ActionRow::builder()
                    .title(&detail.label)
                    .subtitle(&detail.value)
                    .use_markup(false)
                    .subtitle_selectable(true)
                    .css_classes(["property"])
                    .build(),
            );
        }
        let actions = adw::PreferencesGroup::new();
        let copy = adw::ButtonRow::builder()
            .title(t("settings.calendars.copyDetails"))
            .start_icon_name("edit-copy-symbolic")
            .build();
        actions.add(&copy);
        let page = adw::PreferencesPage::new();
        page.add(&group);
        page.add(&actions);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&page));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&toasts));
        let dialog = adw::Dialog::builder()
            .title(t("settings.calendars.connection"))
            .content_width(460)
            .content_height(560)
            .child(&view)
            .build();
        let (text, toasts) = (to_copy(&details), toasts.downgrade());
        copy.connect_activated(move |row| {
            row.clipboard().set_text(&text);
            if let Some(toasts) = toasts.upgrade() {
                toasts.add_toast(adw::Toast::new(t("common.copied")));
            }
        });
        // Google's is changed by signing in, and a subscription by making
        // another.
        let own_server = account["google"] != true && account["subscription"] != true;
        if own_server && self.core.offers("caldav.updateConnection") {
            let edit = adw::ButtonRow::builder()
                .title(t("settings.calendars.editConnection"))
                .start_icon_name("document-edit-symbolic")
                .build();
            actions.add(&edit);
            let (w, account) = (Rc::downgrade(self), account.clone());
            let shown = dialog.downgrade();
            edit.connect_activated(move |_| {
                if let Some(w) = w.upgrade() {
                    if let Some(dialog) = shown.upgrade() {
                        dialog.close();
                    }
                    w.edit_connection(&account, then.clone());
                }
            });
        }
        dialog.present(Some(&self.front()));
    }

    /// Reach an account's server at another address or by another login,
    /// keeping the calendars it still has.
    fn edit_connection(self: &Rc<Self>, account: &Value, then: Rc<dyn Fn()>) {
        let id = str_of(account, "id");
        let stored = str_of(account, "server_url");
        let server = adw::EntryRow::builder()
            .title(t("settings.calendars.server"))
            .text(shown(&stored))
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let username = adw::EntryRow::builder()
            .title(t("settings.calendars.username"))
            .text(str_of(account, "username"))
            .build();
        let password = adw::PasswordEntryRow::new();
        let group = adw::PreferencesGroup::new();
        group.add(&server);
        group.add(&username);
        group.add(&password);
        // The stored password is only ever sent to the server it is for.
        let of = origin(&stored);
        let follow = {
            let (group, password) = (group.downgrade(), password.downgrade());
            let of = of.clone();
            move |server: &adw::EntryRow| {
                let (Some(group), Some(password)) = (group.upgrade(), password.upgrade()) else {
                    return;
                };
                let (typed, mut hints) = (server.text(), Vec::new());
                if origin(&typed) == of {
                    password.set_title(t("settings.calendars.passwordUnchanged"));
                } else {
                    password.set_title(t("settings.calendars.password"));
                    hints.push(t("settings.calendars.passwordForNewServer"));
                }
                if sends_plain_text(&typed) {
                    hints.push(t("accounts.plainHttpWarning"));
                }
                group.set_description(Some(&hints.join("\n")));
            }
        };
        follow(&server);
        server.connect_changed(follow);
        let (w, first) = (self.clone(), server.clone());
        let (dialog, _) = feeds::form(
            t("settings.calendars.editConnection"),
            t("buttons.save"),
            &[&group],
            move || {
                let typed = server.text().trim().to_string();
                let login = username.text().trim().to_string();
                let secret = password.text().to_string();
                let missing = if typed.is_empty() {
                    Some("profiles.serverAddress")
                } else if login.is_empty() {
                    Some("settings.calendars.username")
                } else if secret.is_empty() && origin(&typed) != of {
                    Some("profiles.password")
                } else {
                    None
                };
                // The one stored, with any login in it, unless changed.
                let address = if typed == shown(&stored) {
                    stored.clone()
                } else {
                    typed
                };
                let mut params = json!({
                    "account_id": id,
                    "server_url": address,
                    "username": login,
                    "password": secret,
                });
                let (w, then) = (w.clone(), then.clone());
                async move {
                    if let Some(field) = missing {
                        return Err(fill_in(field));
                    }
                    loop {
                        let answer = w.core.call("caldav.updateConnection", params.clone()).await;
                        let answer = answer
                            .map_err(|err| because(t("settings.calendars.addFailed"), &err))?;
                        let unsent = answer["unsent"].as_i64().unwrap_or(0);
                        if unsent == 0 {
                            break;
                        }
                        if !w.discard_unsent(unsent).await {
                            return Err(String::new());
                        }
                        params["discard_unsent"] = json!(true);
                    }
                    then();
                    Ok(())
                }
            },
        );
        dialog.present(Some(&self.front()));
        first.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_shown_without_its_login() {
        for (address, seen) in [
            (
                "https://ann:pw@dav.example.org/c/",
                "https://dav.example.org/c/",
            ),
            ("https://ann:p@w@dav.example.org", "https://dav.example.org"),
            ("ann@dav.example.org/x", "dav.example.org/x"),
            (
                "https://dav.example.org/ann@example.org/",
                "https://dav.example.org/ann@example.org/",
            ),
        ] {
            assert_eq!(shown(address), seen);
        }
    }

    #[test]
    fn another_server_is_told_from_another_address() {
        let same = |a: &str, b: &str| origin(a) == origin(b);
        assert!(same("dav.example.org", "https://DAV.example.org:443/dav/"));
        assert!(!same("http://dav.example.org", "https://dav.example.org"));
        assert!(!same(
            "https://dav.example.org:8443",
            "https://dav.example.org"
        ));
        assert!(!same("https://example.org", "https://dav.example.org"));
        assert_eq!(origin(""), None);
    }

    #[test]
    fn a_password_sent_in_the_clear_is_warned_of() {
        assert!(sends_plain_text("http://dav.example.org"));
        assert!(!sends_plain_text("dav.example.org"));
        assert!(!sends_plain_text("http://localhost:5232"));
        assert!(!sends_plain_text("http://127.0.0.1/"));
        assert!(!sends_plain_text("http://[::1]:5232/"));
    }

    #[test]
    fn a_subscriptions_address_is_not_copied() {
        let url = "https://cal.example.org/private-123/basic.ics";
        let account = json!({
            "name": "Team", "subscription": true, "server_url": url,
            "calendars": [{ "name": "Team", "url": url, "read_only": true }],
        });
        let all = details(&account);
        assert!(all.iter().any(|detail| detail.value == url));
        let copied = to_copy(&all);
        assert!(!copied.contains("private-123"), "{copied}");
        assert!(copied.contains("https://cal.example.org/…"));
        // A server's own address is no secret.
        let account = json!({
            "name": "Work", "server_url": "https://ann:pw@dav.example.org/c/", "username": "ann",
        });
        let copied = to_copy(&details(&account));
        assert!(copied.contains("https://dav.example.org/c/"));
        assert!(!copied.contains("pw"), "{copied}");
    }
}
