//! Accounts the desktop keeps for every app, GNOME Online Accounts, to fill
//! in the forms of mail, calendars and contacts with. Nothing is added until
//! a form is saved, and only then is the password asked for. It goes nowhere
//! but where GNOME itself sends it.

use super::accounts::MailSecurity;
use super::dav::Kind;
use super::i18n::{fill_in, t};
use super::{Window, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;

const NAME: &str = "org.gnome.OnlineAccounts";
const PATH: &str = "/org/gnome/OnlineAccounts";

/// The kinds of account that sign in with a password to servers of standard
/// protocols. The tokens of Google and Microsoft are GNOME's own, and Meron
/// has its own sign-in for them.
const PROVIDERS: [&str; 3] = ["imap_smtp", "owncloud", "webdav"];

const LIST_TIMEOUT: i32 = 10_000;
/// The keyring may have to be unlocked first.
const PASSWORD_TIMEOUT: i32 = 120_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    path: String,
    id: String,
    /// What the desktop calls it, and its kind.
    name: String,
    provider: String,
    pub mail: Option<Mail>,
    calendar: Option<Dav>,
    contacts: Option<Dav>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mail {
    pub email: String,
    pub sender_name: String,
    pub username: String,
    pub imap: MailServer,
    /// None when the account only receives.
    pub smtp: Option<MailServer>,
    /// Empty when the server is sent to without signing in.
    smtp_username: String,
}

impl Mail {
    /// Whether one login does for both servers, which is all the core takes.
    pub fn has_one_login(&self) -> bool {
        self.smtp.is_some() && self.smtp_username == self.username
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MailServer {
    pub host: String,
    pub port: u16,
    pub security: MailSecurity,
}

impl MailServer {
    /// From a "host" or "host:port", with the usual port of its security, of
    /// `ports` for TLS, STARTTLS and neither, where none is given.
    fn new(address: &str, ssl: bool, start_tls: bool, ports: [u16; 3]) -> MailServer {
        let (security, usual) = match (ssl, start_tls) {
            (true, _) => (MailSecurity::Tls, ports[0]),
            (_, true) => (MailSecurity::StartTls, ports[1]),
            _ => (MailSecurity::None, ports[2]),
        };
        let address = address.trim();
        let (host, port) = address
            .rsplit_once(':')
            // More colons are of an IPv6 address, in brackets beside a port.
            .filter(|(host, _)| !host.contains(':') || host.ends_with(']'))
            .and_then(|(host, port)| Some((host, port.parse().ok().filter(|port| *port > 0)?)))
            .unwrap_or((address, usual));
        MailServer {
            host: host.trim_matches(['[', ']']).to_string(),
            port,
            security,
        }
    }
}

/// Where calendars or contacts are.
#[derive(Clone, Debug, PartialEq)]
pub struct Dav {
    pub server: String,
    pub username: String,
}

impl Dav {
    /// Without the login GNOME puts in the address, which the core refuses.
    /// None when it is no web address, or has a query, refused too.
    fn new(address: &str, username: &str) -> Option<Dav> {
        let url = glib::Uri::parse(address.trim(), glib::UriFlags::ENCODED).ok()?;
        let host = url.host().filter(|host| !host.is_empty())?;
        if !matches!(&*url.scheme(), "http" | "https")
            || url.query().is_some_and(|query| !query.is_empty())
            || username.is_empty()
        {
            return None;
        }
        let server = glib::Uri::build(
            glib::UriFlags::ENCODED,
            &url.scheme(),
            None,
            Some(&host),
            url.port(),
            &url.path(),
            None,
            None,
        );
        Some(Dav {
            server: server.to_str().to_string(),
            username: username.to_string(),
        })
    }

    /// Whether it is connected here already, as `username` on `server`. One
    /// may be by the server's bare address and the other by its DAV path; two
    /// paths on a host are different services.
    fn is(&self, server: &str, username: &str) -> bool {
        let (Some((host, path)), Some((other, other_path))) =
            (place_of(&self.server), place_of(server))
        else {
            return false;
        };
        self.username.trim().to_lowercase() == username.trim().to_lowercase()
            && host == other
            && (path == other_path || path == "/" || other_path == "/")
    }
}

/// An address's server and its path, as they are compared.
fn place_of(address: &str) -> Option<(String, String)> {
    let address = match address.trim() {
        full if full.contains("://") => full.to_string(),
        bare => format!("https://{bare}"),
    };
    let url = glib::Uri::parse(&address, glib::UriFlags::ENCODED).ok()?;
    let port = match (url.port(), &*url.scheme()) {
        (-1, "http") => 80,
        (-1, _) => 443,
        (port, _) => port,
    };
    Some((
        format!("{}://{}:{port}", url.scheme(), url.host()?.to_lowercase()),
        format!("{}/", url.path().trim_end_matches('/')),
    ))
}

type Properties = HashMap<String, glib::Variant>;

fn text(of: &Properties, name: &str) -> String {
    of.get(name)
        .and_then(|value| value.get())
        .unwrap_or_default()
}

fn flag(of: &Properties, name: &str) -> bool {
    of.get(name)
        .and_then(|value| value.get())
        .unwrap_or_default()
}

/// The accounts with something Meron can connect, by name, from what
/// GetManagedObjects answers.
fn accounts_of(answer: &glib::Variant) -> Vec<Account> {
    let Some(objects) = answer.try_child_value(0) else {
        return Vec::new();
    };
    let mut accounts: Vec<Account> = objects
        .iter()
        .filter_map(|object| {
            let path = object.child_value(0).str()?.to_string();
            account_of(path, &object.child_value(1).get()?)
        })
        .collect();
    accounts.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    accounts
}

/// One has the Mail, Calendar and Contacts interfaces only while those are
/// switched on in GNOME's Settings.
fn account_of(path: String, interfaces: &HashMap<String, Properties>) -> Option<Account> {
    let of = |name: &str| interfaces.get(&format!("{NAME}.{name}"));
    let about = of("Account")?;
    of("PasswordBased")?;
    if !PROVIDERS.contains(&&*text(about, "ProviderType")) {
        return None;
    }
    let identity = text(about, "Identity");
    let dav = |name| Dav::new(&text(of(name)?, "Uri"), &identity);
    let account = Account {
        path,
        id: text(about, "Id"),
        name: match text(about, "PresentationIdentity") {
            name if name.is_empty() => identity.clone(),
            name => name,
        },
        provider: text(about, "ProviderName"),
        mail: of("Mail").and_then(mail_of),
        calendar: dav("Calendar"),
        contacts: dav("Contacts"),
    };
    let useful = account.mail.is_some() || account.calendar.is_some() || account.contacts.is_some();
    (useful && !account.id.is_empty()).then_some(account)
}

fn mail_of(mail: &Properties) -> Option<Mail> {
    let host = text(mail, "ImapHost");
    if !flag(mail, "ImapSupported") || host.is_empty() {
        return None;
    }
    let server = |host: &str, ssl, tls, ports| {
        // What GNOME calls TLS is STARTTLS.
        MailServer::new(host, flag(mail, ssl), flag(mail, tls), ports)
    };
    let smtp_host = text(mail, "SmtpHost");
    let sends = flag(mail, "SmtpSupported") && !smtp_host.is_empty();
    Some(Mail {
        email: text(mail, "EmailAddress"),
        sender_name: text(mail, "Name"),
        username: text(mail, "ImapUserName"),
        imap: server(&host, "ImapUseSsl", "ImapUseTls", [993, 143, 143]),
        smtp: sends.then(|| server(&smtp_host, "SmtpUseSsl", "SmtpUseTls", [465, 587, 25])),
        smtp_username: if flag(mail, "SmtpUseAuth") {
            text(mail, "SmtpUserName")
        } else {
            String::new()
        },
    })
}

async fn call(
    path: &str,
    interface: &str,
    method: &str,
    params: Option<glib::Variant>,
    timeout: i32,
) -> Result<glib::Variant, String> {
    let said = |err: glib::Error| format!("GNOME Online Accounts: {}", err.message());
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(said)?;
    bus.call_future(
        Some(NAME),
        path,
        interface,
        method,
        params.as_ref(),
        None,
        gio::DBusCallFlags::NONE,
        timeout,
    )
    .await
    .map_err(said)
}

async fn read() -> Result<Vec<Account>, String> {
    let manager = "org.freedesktop.DBus.ObjectManager";
    let answer = call(PATH, manager, "GetManagedObjects", None, LIST_TIMEOUT).await?;
    Ok(accounts_of(&answer))
}

impl Account {
    /// Where its calendars or its contacts are.
    pub fn dav(&self, kind: &Kind) -> Option<&Dav> {
        match kind.method {
            "caldav" => self.calendar.as_ref(),
            _ => self.contacts.as_ref(),
        }
    }

    /// The account as GNOME has it now. Refused if what `same` tells of it
    /// isn't what a form was filled in with: that needs a password typed.
    async fn unchanged(&self, same: impl Fn(&Account) -> bool) -> Result<Account, String> {
        let now = read().await?;
        now.into_iter()
            .find(|account| account.id == self.id && same(account))
            .ok_or_else(|| fill_in("profiles.password"))
    }

    async fn password(&self, name: &str) -> Result<String, String> {
        let interface = format!("{NAME}.PasswordBased");
        let params = Some((name,).to_variant());
        let answer = call(
            &self.path,
            &interface,
            "GetPassword",
            params,
            PASSWORD_TIMEOUT,
        )
        .await?;
        answer
            .get::<(String,)>()
            .map(|(password,)| password)
            .filter(|password| !password.is_empty())
            .ok_or_else(|| fill_in("profiles.password"))
    }

    /// The password of its mail servers, where one does for both.
    pub async fn mail_password(&self) -> Result<String, String> {
        let now = self.unchanged(|now| now.mail == self.mail).await?;
        let password = now.password("imap-password").await?;
        if now.password("smtp-password").await? != password {
            return Err(fill_in("profiles.password"));
        }
        Ok(password)
    }

    /// The password of its calendars, or of its contacts.
    pub async fn dav_password(&self, kind: &Kind) -> Result<String, String> {
        let now = self.unchanged(|now| now.dav(kind) == self.dav(kind));
        now.await?.password("password").await
    }
}

impl Window {
    /// The desktop's accounts that are `wanted`, each to `pick` for a form.
    /// Not there without any, or where the desktop keeps none.
    pub fn online_accounts(
        self: &Rc<Self>,
        wanted: impl Fn(&Account) -> bool + 'static,
        pick: impl Fn(Account) + 'static,
    ) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("GNOME Online Accounts")
            .visible(false)
            .build();
        // A Meron server connects its own accounts, not this computer's.
        if self.server().is_some() {
            return group;
        }
        let (weak, pick) = (group.downgrade(), Rc::new(pick));
        glib::spawn_future_local(async move {
            // Most desktops have none, and a sandbox may not let us ask.
            let accounts = read().await.unwrap_or_default();
            let Some(group) = weak.upgrade() else { return };
            for account in accounts.into_iter().filter(|account| wanted(account)) {
                let row = adw::ActionRow::builder()
                    .title(&account.name)
                    .subtitle(&account.provider)
                    .use_markup(false)
                    .build();
                let button = gtk::Button::builder()
                    .label(t("accounts.online.use"))
                    .valign(gtk::Align::Center)
                    .build();
                let about = format!("{}: {}", t("accounts.online.use"), account.name);
                button.update_property(&[gtk::accessible::Property::Label(&about)]);
                let pick = pick.clone();
                button.connect_clicked(move |_| pick(account.clone()));
                row.add_suffix(&button);
                row.set_activatable_widget(Some(&button));
                group.add(&row);
                group.set_visible(true);
            }
        });
        group
    }

    /// Those with calendars or contacts, but for the ones `here` already.
    pub fn online_dav_accounts(
        self: &Rc<Self>,
        kind: &'static Kind,
        here: Vec<Value>,
        then: Rc<dyn Fn()>,
    ) -> adw::PreferencesGroup {
        let wanted = move |account: &Account| {
            account.dav(kind).is_some_and(|dav| {
                !here.iter().any(|known| {
                    // Each of the two has its own name for it.
                    ["server_url", "server"]
                        .iter()
                        .any(|server| dav.is(&str_of(known, server), &str_of(known, "username")))
                })
            })
        };
        let w = Rc::downgrade(self);
        self.online_accounts(wanted, move |account| {
            if let Some(w) = w.upgrade() {
                w.add_dav_from(kind, Some(account), then.clone());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn properties(of: &[(&str, glib::Variant)]) -> Properties {
        of.iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect()
    }

    fn answer(provider: &str) -> glib::Variant {
        let interfaces: HashMap<String, Properties> = [
            (
                "Account",
                properties(&[
                    ("Id", "account_1".to_variant()),
                    ("ProviderType", provider.to_variant()),
                    ("ProviderName", "Nextcloud".to_variant()),
                    ("Identity", "alice".to_variant()),
                    ("PresentationIdentity", "alice@mail.test".to_variant()),
                ]),
            ),
            ("PasswordBased", Properties::new()),
            (
                "Calendar",
                properties(&[(
                    "Uri",
                    "https://alice@cloud.test/remote.php/dav".to_variant(),
                )]),
            ),
            (
                "Mail",
                properties(&[
                    ("EmailAddress", "alice@mail.test".to_variant()),
                    ("Name", "Alice".to_variant()),
                    ("ImapSupported", true.to_variant()),
                    ("ImapHost", "imap.mail.test".to_variant()),
                    ("ImapUserName", "alice".to_variant()),
                    ("ImapUseSsl", true.to_variant()),
                    ("SmtpSupported", true.to_variant()),
                    ("SmtpHost", "smtp.mail.test:2587".to_variant()),
                    ("SmtpUseAuth", true.to_variant()),
                    ("SmtpUserName", "alice".to_variant()),
                    ("SmtpUseTls", true.to_variant()),
                ]),
            ),
        ]
        .into_iter()
        .map(|(name, properties)| (format!("{NAME}.{name}"), properties))
        .collect();
        let path = glib::variant::ObjectPath::try_from(format!("{PATH}/Accounts/1")).unwrap();
        let object = glib::Variant::from_dict_entry(&path.to_variant(), &interfaces.to_variant());
        let objects = glib::Variant::array_from_iter_with_type(object.type_(), [&object]);
        glib::Variant::tuple_from_iter([objects])
    }

    #[test]
    fn an_account_is_read_as_gnome_tells_of_it() {
        let accounts = accounts_of(&answer("owncloud"));
        let [account] = &accounts[..] else {
            panic!("{accounts:?}");
        };
        assert_eq!(account.path, format!("{PATH}/Accounts/1"));
        assert_eq!(
            (&*account.id, &*account.name),
            ("account_1", "alice@mail.test")
        );
        let calendar = account.calendar.as_ref().unwrap();
        assert_eq!(calendar.server, "https://cloud.test/remote.php/dav");
        assert_eq!(calendar.username, "alice");
        assert_eq!(account.contacts, None);
        let mail = account.mail.as_ref().unwrap();
        assert!(mail.has_one_login());
        assert_eq!(mail.imap.port, 993);
        assert_eq!(mail.imap.security, MailSecurity::Tls);
        let smtp = mail.smtp.as_ref().unwrap();
        assert_eq!((&*smtp.host, smtp.port), ("smtp.mail.test", 2587));
        assert_eq!(smtp.security, MailSecurity::StartTls);
        // Signed in to with a token, which is GNOME's own.
        assert!(accounts_of(&answer("google")).is_empty());
    }

    #[test]
    fn a_mail_servers_port_goes_by_its_security_unless_given() {
        let of = |address, ssl, tls| {
            let server = MailServer::new(address, ssl, tls, [993, 143, 143]);
            (server.host, server.port)
        };
        assert_eq!(of(" a.test ", true, false), ("a.test".into(), 993));
        assert_eq!(of("a.test", false, true), ("a.test".into(), 143));
        assert_eq!(of("a.test:1", true, false), ("a.test".into(), 1));
        assert_eq!(of("[::1]:99", true, false), ("::1".into(), 99));
        assert_eq!(of("::1", true, false), ("::1".into(), 993));
    }

    #[test]
    fn one_connected_already_is_known() {
        let dav = Dav::new("https://alice@Cloud.test/dav/#x", "Alice").unwrap();
        assert!(dav.is("https://cloud.test:443/dav", "alice "));
        assert!(dav.is("cloud.test", "alice"));
        assert!(!dav.is("https://cloud.test/other", "alice"));
        assert!(!dav.is("https://cloud.test/dav", "bob"));
        assert!(!dav.is("", "alice"));
        for refused in ["ftp://a.test", "https://a.test/?a=b", "a.test", ""] {
            assert_eq!(Dav::new(refused, "alice"), None, "{refused}");
        }
    }
}
