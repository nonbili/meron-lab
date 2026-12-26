//! Signing in again to an account that has lost its password or came from
//! another device without one, and changing where its servers are, as in
//! Meron.

use super::accounts::{Server, provider_name};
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
        let provider = provider_name(&str_of(account, "provider"))
            .filter(|_| account["auth_type"] != "password");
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
            group.set_title("Signed Out");
            group.set_description(Some(&format!(
                "Sign in with {name} again on the server's web page."
            )));
            return Some(None);
        }
        let row = if lost {
            let synced = account["from_sync"] == true;
            let row = adw::ButtonRow::builder()
                .title(match provider {
                    Some(name) => format!("Sign In with {name}…"),
                    None => "Sign In…".into(),
                })
                .build();
            row.add_css_class("suggested-action");
            group.set_title(if synced {
                "Finish Setting Up"
            } else {
                "Signed Out"
            });
            group.set_description(Some(match (synced, provider) {
                (true, Some(_)) => {
                    "This account came from another device. Browser sign-ins are never synced, \
                     so sign in here to get its mail."
                }
                (true, None) => {
                    "This account came from another device without its password. Sign in here to \
                     get its mail."
                }
                _ if self.server().is_some() => "Its password is missing from the server.",
                _ => "Its password is missing from this computer.",
            }));
            row.upcast::<gtk::Widget>()
        } else {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(if set_there { "Password" } else { "Servers" })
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
                Some(name) => w.sign_in_again(&id, name, on_connected.clone()),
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

    fn sign_in_again(self: &Rc<Self>, id: &str, name: &str, on_connected: Rc<dyn Fn()>) {
        let Some(account) = self.account(id) else {
            return;
        };
        let (w, id, name) = (self.clone(), id.to_string(), name.to_string());
        glib::spawn_future_local(async move {
            let (provider, email) = (str_of(&account, "provider"), str_of(&account, "email"));
            let signed_in = w
                .browser_sign_in(&provider, &name, &email, &Value::Null)
                .await;
            let profile = match signed_in {
                Ok(Some(profile)) => profile,
                Ok(None) => return,
                Err(err) => return w.say_in_front(&err),
            };
            let address = str_of(&profile, "email");
            if !address.trim().eq_ignore_ascii_case(email.trim()) {
                return w.say_in_front(&format!("You signed in as {address}, not as {email}"));
            }
            match w.connect_signed_in(&provider, &profile, &id).await {
                Ok(()) => w.signed_in_again(&id, on_connected),
                Err(err) => w.say_in_front(&format!("Couldn't sign in: {err}")),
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
        self.say_in_front(&format!("{name} is connected"));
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
                "Password"
            } else {
                "New Password (Empty Keeps It)"
            })
            .build();
        let user = adw::EntryRow::builder()
            .title("Username")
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
        let imap = Rc::new(Server::new("Incoming Server (IMAP)", 993));
        let smtp = Rc::new(Server::new("Outgoing Server (SMTP)", 465));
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
            .title("Servers")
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
                (true, _) => "Sign In",
                (false, true) => "Password",
                (false, false) => "Servers",
            },
            if lost { "Sign In" } else { "Save" },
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
                        .map_err(|err| format!("Couldn't sign in: {err}"))?;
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
    fn one_server_for_both_is_named_once() {
        let same = json!({ "imap_host": "mail.example.org", "smtp_host": "mail.example.org" });
        assert_eq!(server_summary(&same), "mail.example.org");
        let two = json!({ "imap_host": "imap.example.org", "smtp_host": "smtp.example.org" });
        assert_eq!(server_summary(&two), "imap.example.org, smtp.example.org");
    }
}
