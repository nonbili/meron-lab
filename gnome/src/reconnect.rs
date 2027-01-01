//! Signing in again to an account that has lost its password or came from
//! another device without one, and changing where its servers are, as in
//! Meron.

use super::accounts::{Server, provider_name};
use super::i18n::{because, plain, t, tf};
use super::settings::SettingsDialog;
use super::{Window, feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// The security of a server as stored: implicit TLS and STARTTLS.
type Security = (bool, bool);

/// The security to connect with: the stored one for the server as it was,
/// which may be none at all, or the usual one of a port set by hand.
fn kept(stored: (u16, Security), form: (u16, Security)) -> Security {
    if stored.0 == form.0 { stored.1 } else { form.1 }
}

/// The name of the provider an account signs in with in the browser; none for
/// one with a password.
fn signs_in_with(account: &Value) -> Option<&'static str> {
    provider_name(&str_of(account, "provider")).filter(|_| account["auth_type"] != "password")
}

impl Window {
    /// Populate `group` with what an account that can't sign in needs, or its
    /// servers row. Returns `Some(row)` when `group` should be shown (`Some(None)`
    /// for a description-only notice), or `None` when nothing should be shown.
    pub fn fill_servers_group(
        self: &Rc<Self>,
        dialog: &SettingsDialog,
        account: &Value,
        group: &adw::PreferencesGroup,
        on_connected: Rc<dyn Fn()>,
    ) -> Option<Option<gtk::Widget>> {
        let lost = account["needs_reconnect"] == true;
        let provider = signs_in_with(account);
        if !lost && provider.is_some() {
            return None;
        }
        // Where they are is up to whoever runs the server.
        let set_there = self
            .server()
            .is_some_and(|server| server.has_own_mailboxes());
        group.set_title("");
        group.set_description(None);
        if let Some(name) = provider.filter(|_| !self.core.offers("oauth.authorizeUrl")) {
            group.set_title(t("profiles.signedOutLabel"));
            group.set_description(Some(&tf("gnome.signIn.againOnWeb", &[("name", &name)])));
            return Some(None);
        }
        let row = if lost {
            let synced = account["from_sync"] == true;
            let row = adw::ButtonRow::builder()
                .title(match provider {
                    Some(name) => tf("accounts.oauth.signInWith", &[("provider", &name)]),
                    None => t("sync.account.signIn").into(),
                })
                .build();
            row.add_css_class("suggested-action");
            group.set_title(if synced {
                t("sync.account.finishSetupTitle")
            } else {
                t("profiles.signedOutLabel")
            });
            group.set_description(Some(match (synced, provider) {
                (true, Some(_)) => t("sync.account.signInToFinishHint"),
                _ => t("profiles.passwordAgain"),
            }));
            row.upcast::<gtk::Widget>()
        } else {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(if set_there {
                    t("accounts.fields.password")
                } else {
                    t("settings.account.serverTitle")
                })
                .subtitle(if set_there {
                    String::new()
                } else {
                    server_summary(account)
                })
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.upcast()
        };
        let (w, dialog, id) = (
            Rc::downgrade(self),
            dialog.downgrade(),
            str_of(account, "id"),
        );
        let run = move || {
            let (Some(w), Some(dialog)) = (w.upgrade(), dialog.upgrade()) else {
                return;
            };
            match provider {
                Some(_) => w.sign_in_again(&id, on_connected.clone()),
                None => w.edit_servers(&dialog, &id, on_connected.clone()),
            }
        };
        match row.downcast_ref::<adw::ButtonRow>() {
            Some(button) => {
                button.connect_activated(move |_| run());
            }
            None => {
                if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
                    row.connect_activated(move |_| run());
                }
            }
        }
        group.add(&row);
        Some(Some(row))
    }

    /// Fill `group` with where an account that signs in with its provider
    /// connects, and how: the provider decides both, so they are only shown.
    /// While it works, signing in again renews what Meron may do. The rows
    /// added; none for any other account.
    pub fn fill_provider_servers(
        self: &Rc<Self>,
        account: &Value,
        group: &adw::PreferencesGroup,
        on_connected: Rc<dyn Fn()>,
    ) -> Vec<gtk::Widget> {
        let Some(provider) = signs_in_with(account) else {
            return Vec::new();
        };
        let lost = account["needs_reconnect"] == true;
        group.set_title(t("settings.account.serverTitle"));
        let status = if lost {
            t("settings.account.needsReconnect")
        } else {
            t("settings.account.signedIn")
        };
        let mut rows: Vec<gtk::Widget> = [
            (
                "IMAP",
                address(account, ["imap_host", "imap_port", "tls", "starttls"], 993),
            ),
            (
                "SMTP",
                address(
                    account,
                    ["smtp_host", "smtp_port", "smtp_tls", "smtp_starttls"],
                    465,
                ),
            ),
            (
                t("settings.account.signInMethod"),
                format!("{provider} (OAuth 2.0) · {status}"),
            ),
        ]
        .map(|(title, value)| {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(title)
                .subtitle(value)
                .subtitle_selectable(true)
                .css_classes(["property"])
                .build();
            row.upcast()
        })
        .into();
        // One that needs it says so at the top of the page.
        if !lost && self.core.offers("oauth.authorizeUrl") {
            let row = adw::ActionRow::builder()
                .title(t("settings.account.reconnectAccount"))
                .subtitle(tf(
                    "settings.account.reauthorizeHint",
                    &[("provider", &provider)],
                ))
                .build();
            let button = gtk::Button::builder()
                .label(t("settings.account.reconnectButton"))
                .valign(gtk::Align::Center)
                .build();
            let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.sign_in_again(&id, on_connected.clone());
                }
            });
            row.add_suffix(&button);
            row.set_activatable_widget(Some(&button));
            rows.push(row.upcast());
        }
        for row in &rows {
            group.add(row);
        }
        rows
    }

    fn sign_in_again(self: &Rc<Self>, id: &str, on_connected: Rc<dyn Fn()>) {
        let Some(account) = self.account(id) else {
            return;
        };
        let (w, id) = (self.clone(), id.to_string());
        glib::spawn_future_local(async move {
            let (provider, email) = (str_of(&account, "provider"), str_of(&account, "email"));
            let signed_in = w.browser_sign_in(&provider, &email, &Value::Null).await;
            let profile = match signed_in {
                Ok(Some(profile)) => profile,
                Ok(None) => return,
                Err(err) => return w.say_in_front(&plain(&err)),
            };
            let address = str_of(&profile, "email");
            if !address.trim().eq_ignore_ascii_case(email.trim()) {
                return w.say_in_front(&tf(
                    "accounts.wrongAddress",
                    &[("email", &email), ("signedIn", &address)],
                ));
            }
            match w.connect_signed_in(&provider, &profile, &id).await {
                Ok(()) => w.signed_in_again(&id, on_connected),
                Err(err) => w.say_in_front(&because(t("web.signIn.failed"), &err)),
            }
        });
    }

    /// The account is connected again: refresh accounts first, then update only
    /// the servers section so unsaved edits on the page stay intact.
    fn signed_in_again(self: &Rc<Self>, id: &str, on_connected: Rc<dyn Fn()>) {
        let name = self
            .account(id)
            .map(|account| str_of(&account, "display_name"))
            .unwrap_or_default();
        self.say_in_front(&tf("connectivity.syncedAccount", &[("account", &name)]));
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_accounts().await;
            on_connected();
            w.load_accounts();
        });
    }

    /// The servers of a password account, and its password: a missing one is
    /// asked for, the one it has stays unless another is typed.
    fn edit_servers(
        self: &Rc<Self>,
        dialog: &SettingsDialog,
        id: &str,
        on_connected: Rc<dyn Fn()>,
    ) {
        let Some(account) = self.account(id) else {
            return;
        };
        let lost = account["needs_reconnect"] == true;
        let password = adw::PasswordEntryRow::builder()
            .title(if lost {
                t("accounts.fields.password")
            } else {
                t("accounts.fields.passwordUnchanged")
            })
            .build();
        let user = adw::EntryRow::builder()
            .title(t("accounts.fields.username"))
            .text(match str_of(&account, "username") {
                user if user.is_empty() => str_of(&account, "email"),
                user => user,
            })
            .build();
        let who = adw::PreferencesGroup::builder()
            .title(glib::markup_escape_text(&str_of(&account, "email")))
            .build();
        who.add(&user);
        who.add(&password);
        let imap = Rc::new(Server::new(t("accounts.fields.imapHost"), 993));
        let smtp = Rc::new(Server::new(t("accounts.fields.smtpHost"), 465));
        let starttls = |key: &str| {
            json!(if account[key] == true {
                "starttls"
            } else {
                "tls"
            })
        };
        imap.fill(
            &account["imap_host"],
            &account["imap_port"],
            &starttls("starttls"),
        );
        smtp.fill(
            &account["smtp_host"],
            &account["smtp_port"],
            &starttls("smtp_starttls"),
        );
        let set_there = self
            .server()
            .is_some_and(|server| server.has_own_mailboxes());
        user.set_visible(!set_there);
        let servers = adw::PreferencesGroup::builder()
            .title(t("settings.account.serverTitle"))
            .visible(!set_there)
            .build();
        for row in [
            imap.host.upcast_ref::<gtk::Widget>(),
            imap.port.upcast_ref(),
            smtp.host.upcast_ref(),
            smtp.port.upcast_ref(),
        ] {
            servers.add(row);
        }
        let (w, id) = (self.clone(), id.to_string());
        let (typed, typed_user) = (password.clone(), user.clone());
        let (form, done) = feeds::form(
            match (lost, set_there) {
                (true, _) => t("sync.account.signIn"),
                (false, true) => t("accounts.fields.password"),
                (false, false) => t("settings.account.serverTitle"),
            },
            if lost {
                t("sync.account.signIn")
            } else {
                t("buttons.save")
            },
            &[&who, &servers],
            move || {
                let (w, id, account) = (w.clone(), id.clone(), account.clone());
                let (host, port, tls, starttls) = imap.settings();
                let (smtp_host, smtp_port, smtp_tls, smtp_starttls) = smtp.settings();
                let on = |key: &str| account[key] == true;
                let stored = |port: &str| account[port].as_u64().unwrap_or(0) as u16;
                let incoming = kept(
                    (stored("imap_port"), (on("tls"), on("starttls"))),
                    (port, (tls, starttls)),
                );
                let outgoing = kept(
                    (stored("smtp_port"), (on("smtp_tls"), on("smtp_starttls"))),
                    (smtp_port, (smtp_tls, smtp_starttls)),
                );
                let (user, password) = (typed_user.text(), typed.text());
                let mut connect = json!({
                    "id": id,
                    "host": host,
                    "port": port,
                    "user": user.trim(),
                    "tls": incoming.0,
                    "starttls": incoming.1,
                    "smtp_host": smtp_host,
                    "smtp_port": smtp_port,
                    "smtp_tls": outgoing.0,
                    "smtp_starttls": outgoing.1,
                    "email": account["email"],
                    "display_name": account["display_name"],
                    "sender_name": account["sender_name"],
                    "provider": "custom",
                    // Its certificate is looked at over the same route.
                    "proxy": account["proxy"],
                });
                // Left out, the core goes on with the one it has.
                if !password.is_empty() {
                    connect["password"] = json!(password.as_str());
                }
                let on_connected = on_connected.clone();
                async move {
                    w.connect_account(connect)
                        .await
                        .map_err(|err| because(t("web.signIn.failed"), &err))?;
                    w.signed_in_again(&id, on_connected);
                    Ok(())
                }
            },
        );
        let ready = {
            let (done, user, password) = (done.downgrade(), user.clone(), password.clone());
            move || {
                if let Some(done) = done.upgrade() {
                    let filled = !user.text().trim().is_empty();
                    done.set_sensitive(filled && (!lost || !password.text().is_empty()));
                }
            }
        };
        ready();
        let on_user = ready.clone();
        user.connect_changed(move |_| on_user());
        password.connect_changed(move |_| ready());
        form.present(Some(dialog.as_dialog()));
        password.grab_focus();
    }
}

fn server_summary(account: &Value) -> String {
    let (imap, smtp) = (str_of(account, "imap_host"), str_of(account, "smtp_host"));
    if smtp.is_empty() || smtp == imap {
        imap
    } else {
        format!("{imap}, {smtp}")
    }
}

/// Where a server is and how it is connected to, as Meron writes it, from the
/// account's `keys` for its host, port, TLS and STARTTLS.
fn address(account: &Value, keys: [&str; 4], usual_port: u64) -> String {
    let [host, port, tls, starttls] = keys;
    let host = match str_of(account, host) {
        host if host.is_empty() => "—".to_string(),
        host => host,
    };
    let port = account[port].as_u64().filter(|port| *port > 0);
    let security = if account[starttls] == true {
        "STARTTLS"
    } else if account[tls] == false {
        t("accounts.security.none")
    } else {
        "TLS"
    };
    format!("{host}:{} ({security})", port.unwrap_or(usual_port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_port_keeps_its_security() {
        assert_eq!(
            kept((1143, (false, false)), (1143, (true, false))),
            (false, false)
        );
        assert_eq!(
            kept((1143, (false, false)), (993, (true, false))),
            (true, false)
        );
    }

    #[test]
    fn a_server_is_shown_with_its_port_and_security() {
        let account = json!({
            "provider": "outlook", "auth_type": "outlook_oauth",
            "imap_host": "outlook.office365.com",
            "smtp_host": "smtp.office365.com", "smtp_port": 587,
            "smtp_tls": false, "smtp_starttls": true,
        });
        let imap = |account| address(account, ["imap_host", "imap_port", "tls", "starttls"], 993);
        assert_eq!(imap(&account), "outlook.office365.com:993 (TLS)");
        let keys = ["smtp_host", "smtp_port", "smtp_tls", "smtp_starttls"];
        assert_eq!(
            address(&account, keys, 465),
            "smtp.office365.com:587 (STARTTLS)"
        );
        let open = json!({ "imap_host": "a.test", "imap_port": 143, "tls": false });
        assert_eq!(imap(&open), "a.test:143 (None)");
        assert_eq!(signs_in_with(&account), Some("Microsoft"));
        let typed = json!({ "provider": "gmail", "auth_type": "password" });
        assert_eq!(signs_in_with(&typed), None);
    }

    #[test]
    fn one_server_for_both_is_named_once() {
        let same = json!({ "imap_host": "mail.example.org", "smtp_host": "mail.example.org" });
        assert_eq!(server_summary(&same), "mail.example.org");
        let two = json!({ "imap_host": "imap.example.org", "smtp_host": "smtp.example.org" });
        assert_eq!(server_summary(&two), "imap.example.org, smtp.example.org");
    }
}
