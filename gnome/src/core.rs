//! A client for the meron-core process, speaking the same line-delimited JSON
//! protocol as the desktop app (see meron-core/src/main.rs):
//!
//!   request:  {"id":<u64>,"method":<str>,"params":<json>}
//!   response: {"id":<u64>,"result":<json>} or {"id":<u64>,"error":{"message":<str>}}
//!   event:    {"event":<str>,"detail":<json>}
//!
//! With a Meron server open (see server.rs), calls go to it instead, but for
//! what is this computer's own. The core runs all the same: it has the way in
//! to the server in its keyring.
//!
//! Calls are async so the GTK main loop never waits on the core: a reader
//! thread hands each response to the call that is awaiting it.
//!
//! A core that ends by itself can be started again (see `restart`): calls go
//! to the new one from then on.

use super::server::Server;
use super::server_calls::is_local;
use super::server_profiles::ServerProfiles;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

type Pending = Arc<Mutex<HashMap<u64, async_channel::Sender<Result<Value, String>>>>>;

/// Announced here, not by the core: its process has ended.
pub const STOPPED: &str = "core.stopped";

pub struct Core {
    /// The profile the core works on, for the files it keeps beside it.
    pub profile: Profile,
    /// The server whose mail is open; none for this computer's.
    pub server: Option<Server>,
    /// What the core, or the server, announces on its own, as (event, detail).
    pub events: async_channel::Receiver<(String, Value)>,
    announcing: async_channel::Sender<(String, Value)>,
    bin: PathBuf,
    running: RefCell<Rc<Running>>,
    next_id: AtomicU64,
}

/// One run of the core's process.
struct Running {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    /// Closed once the core is up, or won't be: until then it takes only what
    /// `answered_early` names, and refuses or holds the rest.
    starting: async_channel::Receiver<()>,
}

/// What the core answers while it still waits to open the store.
fn answered_early(method: &str) -> bool {
    matches!(method, "store.askOtherToQuit" | "store.openNewer")
}

/// What this computer's core announces that matters with a server open too:
/// the rest is of the mail that isn't shown.
fn is_of_the_app(event: &str) -> bool {
    event == "ready" || event == "app.quitRequested" || event.starts_with("core.")
}

/// The core to run: `MERON_CORE_BIN` when set. A development build then takes
/// the debug build in the Meron checkout, any other the one installed with it.
pub fn binary() -> PathBuf {
    if let Some(bin) = std::env::var_os("MERON_CORE_BIN") {
        return bin.into();
    }
    #[cfg(debug_assertions)]
    return PathBuf::from(env!("MERON_DIR")).join("meron-core/target/debug/meron-core");
    #[cfg(not(debug_assertions))]
    installed(&std::env::current_exe().unwrap_or_default())
}

/// The core installed with the app at `exe`: beside it, or in the libexec
/// folder next to its bin.
#[cfg(any(test, not(debug_assertions)))]
fn installed(exe: &Path) -> PathBuf {
    let bin = exe.parent().unwrap_or(Path::new("/"));
    let beside = bin.join("meron-core");
    if beside.is_file() {
        return beside;
    }
    let prefix = bin.parent().unwrap_or(Path::new("/"));
    prefix.join("libexec/meron-core")
}

impl Core {
    /// Start the core at `bin` (see `binary`) on the given profile.
    pub fn start(bin: &Path, profile: Profile) -> std::io::Result<Rc<Core>> {
        let server = ServerProfiles::new(profile.folder())
            .active()
            .map(|server| Server::new(server, profile.folder(), &profile.media));
        let (announcing, events) = async_channel::unbounded();
        let running = Running::start(bin, &profile, server.is_some(), announcing.clone())?;
        Ok(Rc::new(Core {
            profile,
            server,
            events,
            announcing,
            bin: bin.to_path_buf(),
            running: RefCell::new(Rc::new(running)),
            next_id: AtomicU64::new(1),
        }))
    }

    /// Start the core again, after `STOPPED` was announced.
    pub fn restart(&self) -> std::io::Result<()> {
        let elsewhere = self.server.is_some();
        let running = Running::start(&self.bin, &self.profile, elsewhere, self.announcing.clone())?;
        self.running.replace(Rc::new(running));
        Ok(())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        match &self.server {
            Some(server) if !is_local(method) => server.call(self, method, params).await,
            _ => self.call_here(method, params).await,
        }
    }

    /// Whether `method` can be asked for: a server does less than the core.
    pub fn offers(&self, method: &str) -> bool {
        self.server
            .as_ref()
            .is_none_or(|server| server.offers(method))
    }

    /// Tell the app of something as the core does.
    pub fn announce(&self, event: &str, detail: Value) {
        let _ = self.announcing.try_send((event.to_string(), detail));
    }

    /// Where the file of an attachment key is. One of a server's is there
    /// only once it is fetched (see `fetch_media`).
    pub fn media_file(&self, key: &str) -> Option<PathBuf> {
        match &self.server {
            // Those of a message file opened here are read by this core.
            Some(server) if !key.starts_with("_eml/") => server.path_of(key),
            _ => self.profile.media_file(key),
        }
    }

    /// The same, with the file brought here first if a server has it.
    pub async fn fetch_media(&self, key: &str) -> Result<PathBuf, String> {
        match &self.server {
            Some(server) if !key.starts_with("_eml/") => server.fetch(self, key).await,
            _ => self
                .profile
                .media_file(key)
                .ok_or_else(|| "This attachment isn't available".into()),
        }
    }

    /// The same for a picture to show; none that can't be had.
    pub async fn fetch_picture(&self, key: &str) -> Option<PathBuf> {
        match &self.server {
            Some(server) => server.fetch_picture(self, key).await,
            None => self.profile.media_file(key),
        }
    }

    /// Whether `key` is a server's file that isn't on this computer yet.
    pub fn is_elsewhere(&self, key: &str) -> bool {
        self.server.is_some() && self.media_file(key).is_some_and(|path| !path.exists())
    }

    /// Ask this computer's core, whatever is open.
    pub async fn call_here(&self, method: &str, params: Value) -> Result<Value, String> {
        let running = self.running.borrow().clone();
        if !answered_early(method) {
            // Nothing is ever sent: this ends as the channel is closed.
            let _ = running.starting.recv().await;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = async_channel::bounded(1);
        running.pending.lock().unwrap().insert(id, reply);
        let line = json!({ "id": id, "method": method, "params": params }).to_string();
        {
            let mut stdin = running.stdin.lock().unwrap();
            if let Err(err) = writeln!(stdin, "{line}").and_then(|_| stdin.flush()) {
                running.pending.lock().unwrap().remove(&id);
                eprintln!("meron-gnome: {method}: {err}");
                return Err("the mail engine stopped".into());
            }
        }
        response
            .recv()
            .await
            .map_err(|_| "the mail engine stopped".to_string())?
    }
}

impl Running {
    /// `elsewhere` when the mail shown isn't this core's.
    fn start(
        bin: &Path,
        profile: &Profile,
        elsewhere: bool,
        announce: async_channel::Sender<(String, Value)>,
    ) -> std::io::Result<Running> {
        let mut child = Command::new(bin)
            .env("MERON_CORE_DB", &profile.db)
            .env("MERON_MEDIA_DIR", &profile.media)
            .env("MERON_SECURE_MEDIA_DIR", &profile.secure_media)
            // How another Meron app names this one while it has the mail open.
            .env("MERON_APP_NAME", crate::APP_NAME)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(said) = child.stderr.take() {
            crate::logs::keep(said, profile.log());
        }
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let pending: Pending = Arc::default();

        let reader_pending = pending.clone();
        let (up, starting) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let Some(id) = message.get("id").and_then(Value::as_u64) else {
                    if let Some(event) = message.get("event").and_then(Value::as_str) {
                        if matches!(event, "ready" | "core.fatal") {
                            up.close();
                        }
                        if elsewhere && !is_of_the_app(event) {
                            continue;
                        }
                        let detail = message.get("detail").cloned().unwrap_or(Value::Null);
                        let _ = announce.send_blocking((event.to_string(), detail));
                    }
                    continue;
                };
                let Some(reply) = reader_pending.lock().unwrap().remove(&id) else {
                    continue;
                };
                let outcome = match message.get("error") {
                    Some(error) => Err(error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("core error")
                        .to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = reply.send_blocking(outcome);
            }
            // The core is gone: fail whatever is still waiting, and say so.
            up.close();
            for (_, reply) in reader_pending.lock().unwrap().drain() {
                let _ = reply.send_blocking(Err("the mail engine stopped".into()));
            }
            let _ = announce.send_blocking((STOPPED.to_string(), Value::Null));
        });

        Ok(Running {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            starting,
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Where a Meron profile keeps its data: the same folders as the desktop app,
/// so both share the accounts (one at a time, as the core's lock sees to).
pub struct Profile {
    db: PathBuf,
    media: PathBuf,
    secure_media: PathBuf,
    /// What the user picked rather than received (account photos, chat
    /// wallpapers, files attached to mail being written): kept beside the
    /// database, out of the cache, as the desktop app keeps them.
    user_media: PathBuf,
    /// The GNOME app's window size (see window_state.rs), apart from the
    /// desktop app's window.json, which shares the folder.
    pub window_state: PathBuf,
}

/// The `/media/<kind>/…` files kept in `user_media`.
const USER_MEDIA_KINDS: [&str; 3] = ["avatars", "wallpapers", "outgoing"];

impl Profile {
    /// One for a test, all of it in `dir`.
    #[cfg(test)]
    pub fn in_folder(dir: &Path) -> Profile {
        Profile {
            db: dir.join("meron.db"),
            media: dir.join("cache/attachments"),
            secure_media: dir.join("secure-media"),
            user_media: dir.join("media"),
            window_state: dir.join("gnome-window.json"),
        }
    }

    pub fn named(name: &str) -> Profile {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".config"));
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".cache"));
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or(cache.clone());
        Profile {
            user_media: config.join(name).join("media"),
            window_state: config.join(name).join("gnome-window.json"),
            db: config.join(name).join("meron.db"),
            media: cache.join(name).join("attachments"),
            secure_media: runtime.join(name).join("secure-media"),
        }
    }

    /// The file of a chat attachment, `<account>/<name>`: the core keeps those
    /// beside the database, each account's apart.
    fn chat_file(&self, key: &str) -> Option<PathBuf> {
        let (account, name) = key.split_once('/')?;
        let known = (32..=36).contains(&account.len())
            && account
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f' | '-'));
        let plain = !name.starts_with('.')
            && !name.is_empty()
            && name
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='z' | '.'));
        let folder = self.folder().join("chat").join(account).join("files");
        (known && plain).then(|| folder.join(name))
    }

    /// The file the core wrote for an attachment key (served as /media/<key>
    /// in the desktop app). Keys come from mail, so only plain names inside
    /// the media folders are taken: nothing absolute, nothing with "..".
    pub fn media_file(&self, key: &str) -> Option<PathBuf> {
        if let Some(chat) = key.strip_prefix("chats/") {
            return self.chat_file(chat);
        }
        // Decrypted mail's files live in the secure folder, which is wiped.
        let kind = key.split('/').next().unwrap_or_default();
        let (root, rest) = match key.strip_prefix("e2ee/") {
            Some(rest) => (&self.secure_media, rest),
            None if USER_MEDIA_KINDS.contains(&kind) => (&self.user_media, key),
            None => (&self.media, key),
        };
        let rest = Path::new(rest);
        let plain = rest
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        (plain && !rest.as_os_str().is_empty()).then(|| root.join(rest))
    }
}

impl Profile {
    /// Where copies of attachments opened in other apps go: a decrypted
    /// mail's in the secure folder, never the lasting cache.
    pub fn opened_files(&self, key: &str) -> PathBuf {
        self.beside_media(key, "gnome-opened")
    }

    /// Where the core puts the attachments of an .eml file it reads as
    /// `session`.
    pub fn eml_files(&self, session: &str) -> PathBuf {
        self.media.join("_eml").join(session)
    }

    /// Where a draft's files are kept while it is edited.
    pub fn draft_files(&self, key: &str) -> PathBuf {
        self.beside_media(key, "gnome-drafts")
    }

    /// Forget the files of drafts edited when the app last ran.
    pub fn clear_draft_files(&self) {
        for key in ["", "e2ee/"] {
            let _ = std::fs::remove_dir_all(self.draft_files(key));
        }
    }

    fn beside_media(&self, key: &str, folder: &str) -> PathBuf {
        if key.starts_with("e2ee/") {
            return self.secure_media.join(folder);
        }
        self.media.with_file_name(folder)
    }

    /// Remove the files fetched from a server under a sign-in that ended.
    pub fn forget_server_files(&self, token_key: &str) {
        crate::server::forget_files(&self.media, token_key);
    }

    /// Where the tray icon's files are, for the desktop to read.
    pub fn tray_icons(&self) -> PathBuf {
        self.media.with_file_name("gnome-tray-icons")
    }

    /// Where an update of the app is kept until it is installed.
    pub fn updates(&self) -> PathBuf {
        self.media.with_file_name("gnome-updates")
    }

    /// What can be fetched again: received attachments and pictures, and the
    /// copies opened in other apps.
    pub fn caches(&self) -> [PathBuf; 2] {
        [self.media.clone(), self.opened_files("")]
    }

    /// What the core reported, apart from the desktop app's meron.log.
    pub fn log(&self) -> PathBuf {
        self.folder().join("gnome.log")
    }

    /// This app's settings for this computer (see here.rs).
    pub fn here(&self) -> PathBuf {
        self.folder().join("gnome-settings.json")
    }

    /// The folder of the profile's databases.
    pub fn folder(&self) -> &Path {
        self.db.parent().unwrap_or(Path::new("/"))
    }

    /// Keeps an account's photo as the desktop app does, and returns the
    /// address the account refers to it by.
    pub fn keep_avatar(&self, account: &str, bytes: &[u8], ext: &str) -> std::io::Result<String> {
        self.keep_picture("avatars", account, bytes, ext)
    }

    /// The same for any of its pictures; `kind` is one of USER_MEDIA_KINDS.
    pub fn keep_picture(
        &self,
        kind: &str,
        account: &str,
        bytes: &[u8],
        ext: &str,
    ) -> std::io::Result<String> {
        let folder: String = account
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let name = format!("{}.{ext}", gtk::glib::uuid_string_random());
        let dir = self.user_media.join(kind).join(&folder);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(&name), bytes)?;
        Ok(format!("/media/{kind}/{folder}/{name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_core_is_beside_the_app_or_in_libexec() {
        assert_eq!(
            installed(Path::new("/none/bin/meron-gnome")),
            Path::new("/none/libexec/meron-core")
        );
        let dir = std::env::temp_dir().join(format!("meron-core-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meron-core"), "").unwrap();
        let found = installed(&dir.join("meron-gnome"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, dir.join("meron-core"));
    }

    /// A core that isn't up yet, played by a shell script.
    #[test]
    fn calls_wait_until_the_core_is_up() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("meron-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("core");
        // Takes the choice first, whatever else was called before it.
        let script = r#"#!/bin/sh
echo '{"event":"core.newerSchema","detail":{}}'
read -r line
case "$line" in *store.openNewer*) ;; *) exit 1 ;; esac
echo '{"id":1,"result":"opened"}'
echo '{"event":"ready","detail":{}}'
read -r line
echo '{"id":2,"result":"listed"}'
"#;
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let profile = Profile::in_folder(&dir);
        let core = Core::start(&bin, profile).unwrap();
        let context = gtk::glib::MainContext::new();
        let (listing, opening) = (core.clone(), core.clone());
        let listed = context
            .with_thread_default(|| {
                let listed = context
                    .spawn_local(async move { listing.call("account.list", json!({})).await });
                let opened = context.block_on(async move {
                    // Lets the other call go first.
                    gtk::glib::timeout_future(std::time::Duration::from_millis(50)).await;
                    opening.call("store.openNewer", json!({})).await
                });
                assert_eq!(opened, Ok(json!("opened")));
                context.block_on(listed).unwrap()
            })
            .unwrap();
        assert_eq!(listed, Ok(json!("listed")));
        let mut told = Vec::new();
        while told.last().is_none_or(|event| event != STOPPED) {
            told.push(core.events.recv_blocking().unwrap().0);
        }
        assert_eq!(told, ["core.newerSchema", "ready", STOPPED]);
        // Gone, it answers no more, until it is started again.
        let calling = core.clone();
        let call = || {
            let core = calling.clone();
            context
                .with_thread_default(|| {
                    context.block_on(async move { core.call("store.openNewer", json!({})).await })
                })
                .unwrap()
        };
        assert!(call().is_err());
        std::fs::write(
            &bin,
            script
                .replace(r#""id":1"#, r#""id":4"#)
                .replace("opened", "again"),
        )
        .unwrap();
        core.restart().unwrap();
        assert_eq!(call(), Ok(json!("again")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn media_file_stays_inside_media_folders() {
        let profile = Profile {
            db: "/config/meron.db".into(),
            media: "/cache/attachments".into(),
            secure_media: "/run/secure-media".into(),
            user_media: "/config/media".into(),
            window_state: "/config/gnome-window.json".into(),
        };
        assert_eq!(
            profile.media_file("avatars/ann-x-com/a.png"),
            Some("/config/media/avatars/ann-x-com/a.png".into())
        );
        assert_eq!(
            profile.media_file("acc/INBOX/1/0.txt"),
            Some("/cache/attachments/acc/INBOX/1/0.txt".into())
        );
        assert_eq!(
            profile.media_file("e2ee/acc/INBOX/1/0.txt"),
            Some("/run/secure-media/acc/INBOX/1/0.txt".into())
        );
        let account = "0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(
            profile.media_file(&format!("chats/{account}/a1.png")),
            Some(format!("/config/chat/{account}/files/a1.png").into())
        );
        for name in ["", "..", ".a", "a/b", "../a", "A.png"] {
            let key = format!("chats/{account}/{name}");
            assert_eq!(profile.media_file(&key), None, "{key}");
        }
        for key in [
            "",
            "e2ee/",
            "/etc/passwd",
            "../meron.db",
            "acc/../../x",
            "e2ee/../x",
            "./x",
            "chats/acc/a1.png",
        ] {
            assert_eq!(profile.media_file(key), None, "{key}");
        }
    }
}
