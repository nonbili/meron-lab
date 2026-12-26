//! The Meron servers this app signed in to, any of which it can open instead
//! of this computer's mail. The list is the desktop app's own, servers.json
//! beside the mail, so a server added in one is there in the other. It holds
//! no secrets: each sign-in's token is in the core's keyring, by `token_key`.

use super::str_of;
use gtk::glib;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const FILE: &str = "servers.json";

#[derive(Clone, Debug, PartialEq)]
pub struct ServerProfile {
    pub id: String,
    pub url: String,
    /// The name the server signed the app in as.
    pub signed_in_as: String,
    /// What the user calls it, and what the server calls itself.
    pub name: String,
    pub server_name: String,
    /// Names the token in the keyring; empty when signed out.
    pub token_key: String,
}

impl ServerProfile {
    fn read(entry: &Value) -> ServerProfile {
        ServerProfile {
            id: str_of(entry, "id"),
            url: str_of(entry, "url"),
            signed_in_as: str_of(entry, "signed_in_as"),
            name: str_of(entry, "name"),
            server_name: str_of(entry, "server_name"),
            token_key: str_of(entry, "token_key"),
        }
    }

    /// Writes this into `entry`, whose other fields stay.
    fn write(&self, entry: &mut Value) {
        for (key, value, always) in [
            ("id", &self.id, true),
            ("url", &self.url, true),
            ("signed_in_as", &self.signed_in_as, true),
            ("name", &self.name, false),
            ("server_name", &self.server_name, false),
            ("token_key", &self.token_key, false),
        ] {
            if always || !value.is_empty() {
                entry[key] = json!(value);
            } else if let Some(entry) = entry.as_object_mut() {
                entry.remove(key);
            }
        }
    }

    pub fn title(&self) -> String {
        let host = || {
            let url = self.url.split_once("://").map_or(&*self.url, |(_, at)| at);
            url.to_string()
        };
        [&self.name, &self.server_name]
            .into_iter()
            .find(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(host)
    }
}

/// A server's address as a profile keeps it: https unless it says otherwise,
/// with no slash at the end.
pub fn normalized(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Enter the server's address".into());
    }
    let with_scheme = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    // Never said back: it may hold a password.
    let wrong = || "This isn't a server's address".to_string();
    let url = glib::Uri::parse(&with_scheme, glib::UriFlags::ENCODED).map_err(|_| wrong())?;
    let scheme = url.scheme().to_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err("The address has to start with https://".into());
    }
    let host = url.host().filter(|host| !host.is_empty());
    let host = host.ok_or_else(wrong)?.to_lowercase();
    let path = url.path();
    if url.userinfo().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || path.contains('%')
    {
        return Err("Enter only the server's address".into());
    }
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let port = match url.port() {
        -1 => String::new(),
        port => format!(":{port}"),
    };
    Ok(format!(
        "{scheme}://{host}{port}{}",
        path.trim_end_matches('/')
    ))
}

/// Whether what is sent to `url` can be read on its way.
pub fn in_the_clear(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(host) => host.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    let here = host.parse::<std::net::IpAddr>();
    host != "localhost" && !here.is_ok_and(|address| address.is_loopback())
}

/// A sign-in to keep.
pub struct SignedIn {
    pub url: String,
    pub signed_in_as: String,
    pub name: String,
    pub server_name: String,
}

pub struct ServerProfiles {
    path: PathBuf,
}

impl ServerProfiles {
    pub fn new(folder: &Path) -> ServerProfiles {
        ServerProfiles {
            path: folder.join(FILE),
        }
    }

    /// One that can't be read is an error, so nothing is written over it.
    fn load(&self) -> Result<Value, String> {
        let unreadable = |err: String| format!("The list of servers can't be read: {err}");
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({ "servers": [] }));
            }
            Err(err) => return Err(unreadable(err.to_string())),
        };
        let mut file: Value =
            serde_json::from_str(&text).map_err(|err| unreadable(err.to_string()))?;
        if !file.is_object() {
            return Err(unreadable("it isn't a list of servers".into()));
        }
        if !file["servers"].is_array() {
            file["servers"] = json!([]);
        }
        Ok(file)
    }

    fn save(&self, file: &Value) -> Result<(), String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = self
            .path
            .with_extension(format!("json.{}.tmp", std::process::id()));
        let write = || -> std::io::Result<()> {
            if let Some(folder) = self.path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            let _ = std::fs::remove_file(&tmp);
            let mut to = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            writeln!(to, "{file:#}")?;
            to.sync_all()?;
            std::fs::rename(&tmp, &self.path)
        };
        write().map_err(|err| format!("The list of servers can't be written: {err}"))
    }

    fn entries(file: &mut Value) -> &mut Vec<Value> {
        file["servers"].as_array_mut().expect("loaded with a list")
    }

    pub fn list(&self) -> Result<Vec<ServerProfile>, String> {
        let file = self.load()?;
        let servers = file["servers"].as_array().into_iter().flatten();
        Ok(servers.map(ServerProfile::read).collect())
    }

    /// The server the app opens; none is this computer's mail, as when the
    /// one chosen is signed out.
    pub fn active(&self) -> Option<ServerProfile> {
        let file = self.load().ok()?;
        let active = str_of(&file, "active");
        let servers = file["servers"].as_array()?.iter();
        servers
            .map(ServerProfile::read)
            .find(|server| server.id == active && !server.token_key.is_empty())
    }

    /// Opens `id` from the next start on; empty for this computer's mail.
    pub fn set_active(&self, id: &str) -> Result<(), String> {
        let mut file = self.load()?;
        let known = Self::entries(&mut file)
            .iter()
            .any(|server| str_of(server, "id") == id);
        if id.is_empty() {
            file.as_object_mut().expect("an object").remove("active");
        } else if known {
            file["active"] = json!(id);
        } else {
            return Err("This server isn't in the list anymore".into());
        }
        self.save(&file)
    }

    /// The name of the token a sign-in to this server as this user gets, and
    /// the profile that has it: the one there is, or a new one. Nothing is
    /// written yet: the token has to be in the keyring before.
    pub fn prepare(&self, sign_in: &SignedIn) -> Result<ServerProfile, String> {
        let known = self
            .list()?
            .into_iter()
            .find(|one| one.url == sign_in.url && one.signed_in_as == sign_in.signed_in_as);
        let mut profile = known.unwrap_or_else(|| ServerProfile {
            id: format!("server-{}", &hex()[..16]),
            url: sign_in.url.clone(),
            signed_in_as: sign_in.signed_in_as.clone(),
            name: String::new(),
            server_name: String::new(),
            token_key: String::new(),
        });
        if !sign_in.name.is_empty() {
            profile.name = sign_in.name.clone();
        }
        profile.server_name = sign_in.server_name.clone();
        profile.token_key = format!("{}-{}", profile.id, &hex()[..8]);
        Ok(profile)
    }

    /// Keeps `profile`, and says which sign-in to it this replaced.
    pub fn keep(&self, profile: &ServerProfile) -> Result<Option<ServerProfile>, String> {
        let mut file = self.load()?;
        let servers = Self::entries(&mut file);
        let known = servers
            .iter_mut()
            .find(|server| str_of(server, "id") == profile.id);
        let replaced = match known {
            Some(entry) => {
                let before = ServerProfile::read(entry);
                profile.write(entry);
                Some(before)
            }
            None => {
                let mut entry = json!({});
                profile.write(&mut entry);
                servers.push(entry);
                None
            }
        };
        self.save(&file)?;
        Ok(replaced.filter(|before| !before.token_key.is_empty()))
    }

    /// Changes `id`'s entry with `change`.
    fn change(&self, id: &str, change: impl FnOnce(&mut ServerProfile)) -> Result<(), String> {
        let mut file = self.load()?;
        let entry = Self::entries(&mut file)
            .iter_mut()
            .find(|server| str_of(server, "id") == id)
            .ok_or("This server isn't in the list anymore")?;
        let mut profile = ServerProfile::read(entry);
        change(&mut profile);
        profile.write(entry);
        self.save(&file)
    }

    /// Empty, it goes by the server's own name again.
    pub fn rename(&self, id: &str, name: &str) -> Result<(), String> {
        self.change(id, |profile| profile.name = name.trim().to_string())
    }

    /// The server refused the token `token_key` names: the profile stays, to
    /// sign in to again, and this computer's mail opens next. Not when it was
    /// signed in to again since.
    pub fn signed_out(&self, id: &str, token_key: &str) -> Result<(), String> {
        let mut ended = false;
        self.change(id, |profile| {
            ended = profile.token_key == token_key;
            if ended {
                profile.token_key.clear();
            }
        })?;
        if ended && str_of(&self.load()?, "active") == id {
            self.set_active("")?;
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut file = self.load()?;
        Self::entries(&mut file).retain(|server| str_of(server, "id") != id);
        if str_of(&file, "active") == id {
            file.as_object_mut().expect("an object").remove("active");
        }
        self.save(&file)
    }
}

/// 32 random hexadecimal digits.
fn hex() -> String {
    glib::uuid_string_random().replace('-', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles(name: &str) -> (ServerProfiles, PathBuf) {
        let dir = std::env::temp_dir().join(format!("meron-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (ServerProfiles::new(&dir), dir)
    }

    fn sign_in(name: &str) -> SignedIn {
        SignedIn {
            url: "https://mail.example.com".into(),
            signed_in_as: "ann".into(),
            name: name.into(),
            server_name: "Example".into(),
        }
    }

    #[test]
    fn an_address_is_kept_plain() {
        for (typed, kept) in [
            (" Mail.Example.com ", "https://mail.example.com"),
            ("https://mail.example.com/", "https://mail.example.com"),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("https://example.com/Meron/", "https://example.com/Meron"),
            ("https://[::1]:8443", "https://[::1]:8443"),
        ] {
            assert_eq!(normalized(typed).as_deref(), Ok(kept), "{typed}");
        }
        for typed in [
            "",
            "ftp://example.com",
            "https://",
            "https://ann:secret@example.com",
            "https://example.com/?a=b",
            "https://example.com/#a",
            "https://example.com/a%2Fb",
        ] {
            assert!(normalized(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn only_this_computer_is_reached_unencrypted_safely() {
        for url in [
            "https://example.com",
            "http://localhost:80",
            "http://127.0.0.1:8080/a",
            "http://[::1]:80",
        ] {
            assert!(!in_the_clear(url), "{url}");
        }
        for url in ["http://example.com", "http://192.168.1.2:8080"] {
            assert!(in_the_clear(url), "{url}");
        }
    }

    #[test]
    fn a_sign_in_is_kept_and_opened() {
        let (servers, dir) = profiles("servers-kept");
        let first = servers.prepare(&sign_in("Work")).unwrap();
        // Nothing is kept until its token is.
        assert_eq!(servers.list(), Ok(vec![]));
        assert_eq!(servers.keep(&first), Ok(None));
        assert_eq!(servers.active(), None);
        servers.set_active(&first.id).unwrap();
        assert_eq!(servers.active(), Some(first.clone()));
        // Again as the same user: the same profile, its name kept.
        let again = servers.prepare(&sign_in("")).unwrap();
        assert_eq!((&again.id, &*again.name), (&first.id, "Work"));
        assert_ne!(again.token_key, first.token_key);
        assert_eq!(servers.keep(&again), Ok(Some(first.clone())));
        // The refused token was replaced meanwhile.
        servers.signed_out(&first.id, &first.token_key).unwrap();
        assert_eq!(servers.list(), Ok(vec![again.clone()]));
        assert_eq!(servers.active(), Some(again.clone()));
        servers.signed_out(&again.id, &again.token_key).unwrap();
        assert_eq!(servers.active(), None);
        assert_eq!(servers.list().unwrap()[0].token_key, "");
        servers.remove(&again.id).unwrap();
        assert_eq!(servers.list(), Ok(vec![]));
        assert!(servers.set_active(&again.id).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_the_desktop_app_wrote_stays() {
        let (servers, dir) = profiles("servers-shared");
        std::fs::create_dir_all(&dir).unwrap();
        let written = json!({
            "later": 1,
            "servers": [{ "id": "server-1", "url": "https://a.example", "signed_in_as": "ann",
                "token_key": "server-1-a", "newer": true }],
        });
        std::fs::write(dir.join(FILE), written.to_string()).unwrap();
        servers.rename("server-1", " Home ").unwrap();
        let file = servers.load().unwrap();
        assert_eq!(file["later"], 1);
        assert_eq!(file["servers"][0]["newer"], true);
        assert_eq!(servers.list().unwrap()[0].title(), "Home");
        // Broken, it is left as it is.
        std::fs::write(dir.join(FILE), "{").unwrap();
        assert!(servers.rename("server-1", "x").is_err());
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "{");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
