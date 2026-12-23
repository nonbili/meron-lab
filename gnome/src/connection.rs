//! How accounts connect: through a proxy of their own or the app's, and to a
//! server whose certificate the user looked at and accepted.

use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// The ways to connect, as the core names them. The first is "global" for an
/// account and "off" for the app.
const WAYS: [&str; 4] = ["global", "direct", "http", "socks5"];
const APP_WAYS: [&str; 3] = ["off", "http", "socks5"];

/// The marks the core puts on a refused certificate (see its tls.rs). The
/// first contains the second.
const UNTRUSTED_SMTP: &str = "smtp-untrusted-certificate";
const UNTRUSTED: &str = "untrusted-certificate";

/// Which server refused with an untrusted certificate, if that is what `err`
/// says: "imap" is checked first, "smtp" right after it.
pub fn untrusted(err: &str) -> Option<&'static str> {
    if err.contains(UNTRUSTED_SMTP) {
        Some("smtp")
    } else if err.contains(UNTRUSTED) {
        Some("imap")
    } else {
        None
    }
}

/// A SHA-256 as colon-separated pairs, as other tools print it, in short
/// lines: wrapped by itself, it would get hyphens that aren't part of it.
fn fingerprint(hex: &str) -> String {
    let hex = hex.trim().to_uppercase();
    let pairs: Vec<_> = hex
        .as_bytes()
        .chunks(2)
        .map(String::from_utf8_lossy)
        .collect();
    pairs
        .chunks(8)
        .map(|line| line.join(":"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The common name in "CN=127.0.0.1, O=Proton AG", or all of it.
fn common_name(name: &str) -> String {
    name.split(',')
        .map(str::trim)
        .find_map(|part| part.strip_prefix("CN=").or(part.strip_prefix("cn=")))
        .unwrap_or(name)
        .trim()
        .to_string()
}

/// A proxy that names a server, or None while its form is half filled.
fn endpoint(mode: &str, host: &str, port: f64, user: &str, password: &str) -> Option<Value> {
    let host = host.trim();
    (!host.is_empty()).then(|| {
        json!({
            "mode": mode,
            "host": host,
            "port": port as u16,
            "username": user.trim(),
            "password": password,
        })
    })
}

impl Window {
    // feature: accounts.app-proxy
    /// The proxy for the whole app, kept among its settings as on desktop.
    pub fn app_proxy_group(self: &Rc<Self>, current: &Value) -> adw::PreferencesGroup {
        let w = Rc::downgrade(self);
        proxy_group(
            "Accounts can choose otherwise in their own settings",
            &["No Proxy", "HTTP", "SOCKS5"],
            &APP_WAYS,
            current,
            Rc::new(move |proxy| {
                let Some(w) = w.upgrade() else { return };
                glib::spawn_future_local(async move {
                    w.set_pref("proxy", proxy).await;
                });
            }),
        )
    }

    pub fn account_proxy_group(self: &Rc<Self>, account: &Value) -> adw::PreferencesGroup {
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        proxy_group(
            "",
            &["Same as the App", "No Proxy", "HTTP", "SOCKS5"],
            &WAYS,
            &account["proxy"],
            Rc::new(move |proxy| {
                let Some(w) = w.upgrade() else { return };
                let params = json!({ "id": id, "proxy": proxy });
                glib::spawn_future_local(async move {
                    w.set_account("account.setProxy", params).await;
                });
            }),
        )
    }

    /// The certificates of the account's two servers, to look at and accept
    /// when they can't be verified (a mail bridge on this computer, say).
    pub fn certificate_group(self: &Rc<Self>, account: &Value) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Server Certificates")
            .description("Accept one yourself when it can't be verified")
            .build();
        for (title, protocol, pin) in [
            ("Incoming Mail", "imap", "cert_pin"),
            ("Outgoing Mail", "smtp", "smtp_cert_pin"),
        ] {
            let host = str_of(account, &format!("{protocol}_host"));
            let pinned = !str_of(account, pin).is_empty();
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(if pinned {
                    format!("{host} — accepted by you")
                } else {
                    host
                })
                .use_markup(false)
                .build();
            let check = gtk::Button::builder()
                .label("Check…")
                .valign(gtk::Align::Center)
                .build();
            let (w, id, line) = (Rc::downgrade(self), str_of(account, "id"), row.downgrade());
            check.connect_clicked(move |button| {
                let Some(w) = w.upgrade() else { return };
                let Some(account) = w.account(&id) else {
                    return;
                };
                let (button, line) = (button.clone(), line.clone());
                glib::spawn_future_local(async move {
                    button.set_sensitive(false);
                    let servers = Servers::of(&account);
                    if let Some(accepted) = w.accept_certificate(&servers, protocol).await {
                        let params = json!({ "id": str_of(&account, "id"), pin: accepted });
                        if w.set_account("account.setCertPin", params).await
                            && let Some(line) = line.upgrade()
                        {
                            let host = servers.host(protocol);
                            line.set_subtitle(&format!("{host} — accepted by you"));
                        }
                    }
                    button.set_sensitive(true);
                });
            });
            row.add_suffix(&check);
            group.add(&row);
        }
        group
    }

    /// Add an account, asking about a certificate that can't be verified and
    /// trying again with the ones the user accepts.
    pub async fn connect_account(&self, mut connect: Value) -> Result<Value, String> {
        loop {
            let err = match self.core.call("account.connect", connect.clone()).await {
                Ok(added) => return Ok(added),
                Err(err) => err,
            };
            let Some(protocol) = untrusted(&err) else {
                return Err(err);
            };
            let pin = if protocol == "smtp" {
                "smtp_cert_pin"
            } else {
                "cert_pin"
            };
            let refused = || "the server's certificate isn't trusted".to_string();
            // Refused even as accepted: it changed under us.
            if connect[pin].is_string() {
                return Err(refused());
            }
            let accepted = self
                .accept_certificate(&Servers::new(&connect), protocol)
                .await;
            connect[pin] = json!(accepted.ok_or_else(refused)?);
        }
    }

    /// Show the certificate a server presents. Its fingerprint, once the user
    /// accepts it.
    pub async fn accept_certificate(&self, servers: &Servers, protocol: &str) -> Option<String> {
        let probe = servers.probe(protocol);
        let found = match self.core.call("account.probeCert", probe).await {
            Ok(found) => found["certificate"].clone(),
            Err(err) => {
                self.say_in_front(&format!("Couldn't read the certificate: {err}"));
                return None;
            }
        };
        let print = str_of(&found, "fingerprint");
        let body = format!(
            "Accept the certificate of {} only if this fingerprint matches the one you know for it.\n\n\
             Issued to: {}\nIssued by: {}\nExpires: {}\n\nSHA-256\n{}",
            servers.host(protocol),
            common_name(&str_of(&found, "subject")),
            common_name(&str_of(&found, "issuer")),
            str_of(&found, "not_after"),
            fingerprint(&print),
        );
        ask::confirm(
            &self.front(),
            "Accept This Certificate?",
            &body,
            "_Accept",
            false,
        )
        .await
        .then_some(print)
    }
}

/// Where an account's two servers are, as `account.connect` takes them.
pub struct Servers(Value);

impl Servers {
    pub fn new(connect: &Value) -> Servers {
        Servers(connect.clone())
    }

    fn of(account: &Value) -> Servers {
        Servers(json!({
            "host": account["imap_host"],
            "port": account["imap_port"],
            "starttls": account["starttls"],
            "smtp_host": account["smtp_host"],
            "smtp_port": account["smtp_port"],
            "smtp_starttls": account["smtp_starttls"],
            "proxy": account["proxy"],
        }))
    }

    fn host(&self, protocol: &str) -> String {
        str_of(
            &self.0,
            if protocol == "smtp" {
                "smtp_host"
            } else {
                "host"
            },
        )
    }

    /// Asked over the same route as the connection itself.
    fn probe(&self, protocol: &str) -> Value {
        let smtp = protocol == "smtp";
        json!({
            "host": self.host(protocol),
            "port": self.0[if smtp { "smtp_port" } else { "port" }],
            "protocol": protocol,
            "starttls": self.0[if smtp { "smtp_starttls" } else { "starttls" }]
                .as_bool()
                .unwrap_or(false),
            "proxy": self.0["proxy"],
        })
    }
}

/// Which proxy, and where it is. `save` hears of a choice at once, and of a
/// server as it is applied.
fn proxy_group(
    description: &str,
    names: &[&str],
    ways: &'static [&'static str],
    current: &Value,
    save: Rc<dyn Fn(Value)>,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Proxy")
        .description(description)
        .build();
    let mode = str_of(current, "mode");
    let at = ways.iter().position(|way| *way == mode).unwrap_or(0);
    let choice = adw::ComboRow::builder()
        .title("Connect Through")
        .model(&gtk::StringList::new(names))
        .selected(at as u32)
        .build();
    let host = adw::EntryRow::builder()
        .title("Server")
        .text(str_of(current, "host"))
        .build();
    let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    port.set_title("Port");
    port.set_value(
        current["port"]
            .as_f64()
            .filter(|port| *port > 0.0)
            .unwrap_or(1080.0),
    );
    let user = adw::EntryRow::builder()
        .title("Username (Optional)")
        .text(str_of(current, "username"))
        .build();
    let password = adw::PasswordEntryRow::builder()
        .title("Password (Optional)")
        .text(str_of(current, "password"))
        .build();
    let apply = adw::ButtonRow::builder()
        .title("Use This Proxy")
        .sensitive(false)
        .build();
    group.add(&choice);
    let fields: [&gtk::Widget; 5] = [
        host.upcast_ref(),
        port.upcast_ref(),
        user.upcast_ref(),
        password.upcast_ref(),
        apply.upcast_ref(),
    ];
    let own = |way: &str| way == "http" || way == "socks5";
    for field in fields {
        field.set_visible(own(ways[at]));
        group.add(field);
    }
    let typed = {
        let (choice, host, port, user, password) = (
            choice.downgrade(),
            host.downgrade(),
            port.downgrade(),
            user.downgrade(),
            password.downgrade(),
        );
        Rc::new(move || {
            endpoint(
                ways[choice.upgrade()?.selected() as usize],
                &host.upgrade()?.text(),
                port.upgrade()?.value(),
                &user.upgrade()?.text(),
                &password.upgrade()?.text(),
            )
        })
    };
    // What is in use, so the button is offered only for a change.
    let used = Rc::new(RefCell::new(typed().filter(|_| own(ways[at]))));
    let changed = {
        let (typed, used, apply) = (typed.clone(), used.clone(), apply.downgrade());
        Rc::new(move || {
            if let Some(apply) = apply.upgrade() {
                let now = typed();
                apply.set_sensitive(now.is_some() && now != *used.borrow());
            }
        })
    };
    for entry in [
        host.upcast_ref::<gtk::Editable>(),
        user.upcast_ref(),
        password.upcast_ref(),
    ] {
        let changed = changed.clone();
        entry.connect_changed(move |_| changed());
    }
    let on_port = changed.clone();
    port.connect_value_notify(move |_| on_port());
    let shown: Vec<glib::WeakRef<gtk::Widget>> =
        fields.iter().map(|field| field.downgrade()).collect();
    let (saving, following, using) = (save.clone(), changed.clone(), used.clone());
    choice.connect_selected_notify(move |choice| {
        let way = ways[choice.selected() as usize];
        for field in shown.iter().filter_map(|field| field.upgrade()) {
            field.set_visible(own(way));
        }
        if !own(way) {
            using.replace(None);
            saving(json!({ "mode": way }));
        }
        following();
    });
    apply.connect_activated(move |_| {
        if let Some(proxy) = typed() {
            used.replace(Some(proxy.clone()));
            save(proxy);
            changed();
        }
    });
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_certificate_names_its_server() {
        assert_eq!(untrusted("smtp-untrusted-certificate: x"), Some("smtp"));
        assert_eq!(untrusted("untrusted-certificate: x"), Some("imap"));
        assert_eq!(untrusted("connection refused"), None);
    }

    #[test]
    fn a_certificate_reads_as_other_tools_show_it() {
        assert_eq!(fingerprint(" ab01ff "), "AB:01:FF");
        assert_eq!(fingerprint(&"ab".repeat(9)).lines().count(), 2);
        assert_eq!(common_name("CN=127.0.0.1, O=Proton AG"), "127.0.0.1");
        assert_eq!(common_name("O=Proton AG, CN=mail"), "mail");
        assert_eq!(common_name("Example"), "Example");
    }

    #[test]
    fn a_proxy_needs_a_server() {
        assert_eq!(endpoint("http", "  ", 80.0, "", ""), None);
        let proxy = endpoint("socks5", " localhost ", 9050.0, "", "").unwrap();
        assert_eq!(proxy["host"], "localhost");
        assert_eq!(proxy["port"], 9050);
    }

    #[test]
    fn a_probe_goes_where_the_account_does() {
        let servers = Servers::of(&json!({
            "imap_host": "a", "imap_port": 993, "smtp_host": "b", "smtp_port": 587,
            "smtp_starttls": true, "proxy": { "mode": "direct" },
        }));
        let smtp = servers.probe("smtp");
        assert_eq!(smtp["host"], "b");
        assert_eq!(smtp["port"], 587);
        assert_eq!(smtp["starttls"], true);
        assert_eq!(smtp["proxy"]["mode"], "direct");
        assert_eq!(servers.probe("imap")["starttls"], false);
    }
}
