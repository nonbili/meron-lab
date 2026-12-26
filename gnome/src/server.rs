//! The Meron server whose mail is open instead of this computer's: its
//! commands at /api/call, its events at /api/events, and files at /media/ and
//! /composer/upload, all with the token this device got as it signed in. The
//! token goes to that server alone: no redirect is followed.

use super::core::Core;
use super::server_calls as calls;
use super::server_profiles::ServerProfile;
use super::str_of;
use gtk::{gio, glib};
use serde_json::{Value, json};
use soup::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Announced here, not by the server: it refused the token, or the token
/// can't be read. `detail.reason` says which.
pub const CLOSED: &str = "server.closed";
/// Announced here too: a picture of an account or a view was fetched.
pub const PICTURED: &str = "server.pictured";
/// Announced each time the event stream opens: what was sent before is lost.
pub const OPENED: &str = "gateway.streamOpened";

/// How long the event stream may say nothing: it sends a sign of life every
/// 25 seconds.
const SILENCE: Duration = Duration::from_secs(80);
/// How long a file may take to be sent, or to begin to arrive.
const FILE_WAIT: Duration = Duration::from_secs(11 * 60);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// How long a failure to reach the server stands for the next who ask.
const UNREACHED_FOR: Duration = Duration::from_secs(5);
/// The server drops a file waiting to be sent after a day.
const STAGED_FOR: Duration = Duration::from_secs(12 * 60 * 60);
/// How much of an answer is taken in.
const LARGEST_ANSWER: usize = 64 << 20;

/// A request that didn't get what it asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Failed {
    /// The token isn't taken anymore.
    SignedOut,
    Said(String),
}

impl Failed {
    fn text(self) -> String {
        match self {
            Failed::SignedOut => "You are signed out of the server".into(),
            Failed::Said(text) => text,
        }
    }
}

fn unreached(err: &glib::Error) -> Failed {
    Failed::Said(format!("The server can't be reached: {}", err.message()))
}

/// What a server says of itself, to anyone who asks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub name: String,
    /// "imap" for a mailbox's address and password, "local" for a user name
    /// of the server's own.
    pub sign_in: String,
    /// Whether mailboxes are only on the servers its administrator set.
    pub own_mailboxes: bool,
    commands: HashSet<String>,
}

impl Info {
    fn read(said: &Value) -> Option<Info> {
        (said["server"] == "meron").then(|| Info {
            name: str_of(said, "name"),
            sign_in: str_of(said, "sign_in"),
            own_mailboxes: said["mailbox_hosts"] == "configured",
            commands: said["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(String::from))
                .collect(),
        })
    }
}

/// Requests to one server.
#[derive(Clone)]
struct Client {
    base: String,
    http: soup::Session,
    /// For files, which are large: they are not to hold up commands.
    large: soup::Session,
}

/// Keeps `most` requests going side by side.
fn session(most: i32) -> soup::Session {
    let http = soup::Session::builder()
        .max_conns(most)
        .max_conns_per_host(most)
        .build();
    http.set_user_agent(concat!("MeronGNOME/", env!("CARGO_PKG_VERSION")));
    // A command says nothing until it is done: `patience` bounds it.
    http.set_timeout(0);
    http.set_idle_timeout(60);
    http
}

impl Client {
    fn new(base: &str) -> Client {
        Client {
            base: base.to_string(),
            // The event stream holds one.
            http: session(12),
            large: session(4),
        }
    }

    /// The same server, for a file.
    fn for_files(&self) -> Client {
        Client {
            http: self.large.clone(),
            ..self.clone()
        }
    }

    fn message(&self, method: &str, path: &str, token: &str) -> Result<soup::Message, Failed> {
        let message = soup::Message::new(method, &format!("{}{path}", self.base))
            .map_err(|_| Failed::Said("The server's address isn't valid".into()))?;
        message.add_flags(soup::MessageFlags::NO_REDIRECT);
        if !token.is_empty()
            && let Some(headers) = message.request_headers()
        {
            headers.append("Authorization", &format!("Bearer {token}"));
        }
        Ok(message)
    }

    async fn open(&self, message: &soup::Message) -> Result<gio::InputStream, Failed> {
        let body = self
            .http
            .send_future(message, glib::Priority::DEFAULT)
            .await
            .map_err(|err| unreached(&err))?;
        match message.status_code() {
            200 => Ok(body),
            401 => Err(Failed::SignedOut),
            status => {
                let said = read_whole(&body, 64 << 10).await.unwrap_or_default();
                Err(Failed::Said(refusal(status, &said)))
            }
        }
    }

    async fn ask(&self, message: &soup::Message, patience: Duration) -> Result<Value, Failed> {
        let answer = async {
            let body = self.open(message).await?;
            let bytes = read_whole(&body, LARGEST_ANSWER).await?;
            serde_json::from_slice(&bytes)
                .map_err(|_| Failed::Said("The server's answer can't be read".into()))
        };
        glib::future_with_timeout(patience, answer)
            .await
            .unwrap_or_else(|_| Err(Failed::Said("The server takes too long to answer".into())))
    }

    async fn post(
        &self,
        path: &str,
        token: &str,
        body: &Value,
        patience: Duration,
    ) -> Result<Value, Failed> {
        let message = self.message("POST", path, token)?;
        let body = glib::Bytes::from_owned(body.to_string());
        message.set_request_body_from_bytes(Some("application/json"), Some(&body));
        self.ask(&message, patience).await
    }

    async fn info(&self) -> Result<(Info, Value), Failed> {
        let message = self.message("GET", "/api/info", "")?;
        let said = self.ask(&message, Duration::from_secs(20)).await;
        let said = match said {
            Err(Failed::Said(text)) if !message_was_answered(&message) => {
                return Err(Failed::Said(text));
            }
            said => said.unwrap_or_default(),
        };
        let info = Info::read(&said);
        let info = info.ok_or_else(|| Failed::Said("There is no Meron server there".into()))?;
        Ok((info, said))
    }
}

fn message_was_answered(message: &soup::Message) -> bool {
    message.status_code() != 0
}

async fn read_whole(body: &gio::InputStream, most: usize) -> Result<Vec<u8>, Failed> {
    let mut all = Vec::new();
    loop {
        let bytes = body
            .read_bytes_future(256 << 10, glib::Priority::DEFAULT)
            .await
            .map_err(|err| unreached(&err))?;
        if bytes.is_empty() {
            return Ok(all);
        }
        if all.len() + bytes.len() > most {
            return Err(Failed::Said("The server's answer is too large".into()));
        }
        all.extend_from_slice(&bytes);
    }
}

/// What a server said of a request it refused, if it is for people.
fn refusal(status: u32, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let said = match serde_json::from_slice::<Value>(body) {
        Ok(said) => str_of(&said, "error"),
        // A proxy's page says nothing to anyone here.
        Err(_) if text.len() < 300 && !text.contains('<') => text.trim().to_string(),
        Err(_) => String::new(),
    };
    if said.is_empty() {
        format!("The server answered with {status}")
    } else {
        said
    }
}

/// Ask `base` what it is.
pub async fn look_at(base: &str) -> Result<(Info, Value), String> {
    Client::new(base).info().await.map_err(Failed::text)
}

/// Where what the server `id` says of itself is kept across runs.
fn info_of(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("gnome-{id}.json"))
}

pub fn keep_info(folder: &Path, id: &str, said: &Value) {
    if let Err(err) = std::fs::write(info_of(folder, id), said.to_string()) {
        eprintln!("meron-gnome: what the server offers can't be kept: {err}");
    }
}

/// Sign in at `base`: this device's token, and the name it is signed in as.
pub async fn sign_in(base: &str, name: &str, password: &str) -> Result<(String, String), String> {
    let device = format!("{} ({})", crate::APP_NAME, glib::host_name());
    let body = json!({ "name": name, "password": password, "device": device });
    let answer = Client::new(base)
        .post("/api/sign-in", "", &body, Duration::from_secs(60))
        .await
        .map_err(|err| match err {
            Failed::SignedOut => "The name or the password is wrong".to_string(),
            err => err.text(),
        })?;
    match str_of(&answer, "token") {
        token if token.is_empty() => Err("The server gave no way in".into()),
        token => Ok((token, str_of(&answer, "name"))),
    }
}

/// Give up a device's token. One that can't be is of no use to anybody here,
/// and ends by itself.
pub async fn sign_out(base: &str, token: &str) {
    let (client, nothing) = (Client::new(base), json!({}));
    let gone = client.post("/api/sign-out", token, &nothing, Duration::from_secs(15));
    if let Err(Failed::Said(err)) = gone.await {
        eprintln!("meron-gnome: signing out of the server: {err}");
    }
}

/// A file as it was when it was uploaded.
type FileThen = (String, u64, SystemTime);

/// A line of the event stream: none for one that says nothing.
#[derive(Debug, PartialEq)]
enum Line {
    Id(String),
    Event(String, Value),
}

fn line(text: &str) -> Option<Line> {
    if let Some(id) = text.strip_prefix("id: ") {
        return Some(Line::Id(id.to_string()));
    }
    let said: Value = serde_json::from_str(text.strip_prefix("data: ")?).ok()?;
    let event = said["event"].as_str()?.to_string();
    Some(Line::Event(event, said["detail"].clone()))
}

/// A key's path below the folder of a server's files: plain names only, as
/// the server's keys are taken no more on trust than those in mail.
fn plain_path(key: &str) -> Option<&Path> {
    let path = Path::new(key);
    let plain = path
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    (plain && !key.is_empty() && !key.contains('\\')).then_some(path)
}

/// Why a server is no longer open.
#[derive(Clone, Copy, PartialEq)]
enum Closed {
    SignedOut,
    NoToken,
}

pub struct Server {
    pub profile: ServerProfile,
    client: Client,
    token: RefCell<String>,
    closed: Cell<Option<Closed>>,
    /// What the server said of itself last, kept across runs: the window is
    /// drawn by it before the server is asked.
    info: RefCell<Option<Info>>,
    asked_info: Cell<bool>,
    settings: PathBuf,
    /// Its files on this computer, apart for each sign-in, which may be
    /// someone else's.
    files: PathBuf,
    unreached: RefCell<Option<(Instant, String)>>,
    /// Those on the server, as last listed.
    accounts: RefCell<HashSet<String>>,
    /// The files uploaded, and since when they are there.
    staged: RefCell<HashMap<FileThen, (String, Instant)>>,
    /// The files being fetched: each wait ends with its fetch.
    fetching: RefCell<HashMap<String, async_channel::Receiver<()>>>,
    /// The pictures that couldn't be had, not to ask for each time they are
    /// drawn.
    missing: RefCell<HashSet<String>>,
    /// This run of the app, among the user's devices.
    pub session: String,
    last_event: RefCell<String>,
    /// Whether the stream was open before, or failed to.
    opened: Cell<bool>,
}

impl Server {
    /// `folder` is where the app keeps its settings, and `media` the files it
    /// can fetch again.
    pub fn new(profile: ServerProfile, folder: &Path, media: &Path) -> Server {
        let files = files_of(media, &profile.token_key);
        let info_kept = info_of(folder, &profile.id);
        let kept = std::fs::read(&info_kept).ok();
        let kept = kept.and_then(|text| serde_json::from_slice(&text).ok());
        Server {
            client: Client::new(&profile.url),
            profile,
            token: RefCell::default(),
            closed: Cell::default(),
            info: RefCell::new(kept.as_ref().and_then(Info::read)),
            asked_info: Cell::default(),
            settings: folder.to_path_buf(),
            files,
            unreached: RefCell::default(),
            accounts: RefCell::default(),
            staged: RefCell::default(),
            fetching: RefCell::default(),
            missing: RefCell::default(),
            session: glib::uuid_string_random().to_string(),
            last_event: RefCell::default(),
            opened: Cell::default(),
        }
    }

    /// Whether the server does what this app calls `method`. Yes, for as long
    /// as it never said.
    pub fn offers(&self, method: &str) -> bool {
        calls::is_local(method)
            || self
                .info
                .borrow()
                .as_ref()
                .is_none_or(|info| info.commands.contains(calls::command(method)))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.get().is_some()
    }

    /// Goes on with `token`, of a new sign-in as the same user, after the
    /// server refused the one it had: what is being written can be saved.
    pub fn renew(&self, token: &str) {
        self.token.replace(token.to_string());
        self.closed.set(None);
    }

    pub fn has_own_mailboxes(&self) -> bool {
        self.info
            .borrow()
            .as_ref()
            .is_some_and(|info| info.own_mailboxes)
    }

    /// Where the server's file `key` is on this computer, once fetched. None
    /// for decrypted mail's, which a server has none of and which is never to
    /// be left here.
    pub fn path_of(&self, key: &str) -> Option<PathBuf> {
        let path = plain_path(key).filter(|_| !key.starts_with("e2ee/"))?;
        Some(self.files.join(path))
    }

    async fn know_info(&self) -> Result<(), Failed> {
        if self.asked_info.get() {
            return Ok(());
        }
        if let Some((at, err)) = &*self.unreached.borrow()
            && at.elapsed() < UNREACHED_FOR
        {
            return Err(Failed::Said(err.clone()));
        }
        match self.client.info().await {
            Ok((info, said)) => {
                self.unreached.take();
                self.info.replace(Some(info));
                self.asked_info.set(true);
                keep_info(&self.settings, &self.profile.id, &said);
                Ok(())
            }
            Err(err) => {
                let text = err.clone().text();
                self.unreached.replace(Some((Instant::now(), text)));
                Err(err)
            }
        }
    }

    /// Its token, from the core's keyring the first time.
    async fn token(&self, core: &Core) -> Result<String, Failed> {
        if self.closed.get().is_some() {
            return Err(Failed::SignedOut);
        }
        if self.token.borrow().is_empty() {
            let params = json!({ "profile": self.profile.token_key });
            // An error may pass: the core waits for another app, or the
            // keyring is locked.
            let read = core.call_here("server.tokenGet", params).await;
            let token = str_of(&read.map_err(Failed::Said)?, "token");
            if token.is_empty() {
                self.close(core, Closed::NoToken);
                return Err(Failed::Said(
                    "The sign-in to the server can't be read".into(),
                ));
            }
            self.token.replace(token);
        }
        Ok(self.token.borrow().clone())
    }

    /// The server is of no more use, which is said once.
    fn close(&self, core: &Core, why: Closed) {
        if self.closed.replace(Some(why)).is_some() {
            return;
        }
        let reason = match why {
            Closed::SignedOut => "signed_out",
            Closed::NoToken => "no_token",
        };
        core.announce(CLOSED, json!({ "reason": reason }));
    }

    /// `result`, hearing from it that this device is signed out.
    fn heed<T>(&self, core: &Core, result: Result<T, Failed>) -> Result<T, String> {
        if matches!(result, Err(Failed::SignedOut)) {
            self.close(core, Closed::SignedOut);
        }
        result.map_err(Failed::text)
    }

    pub async fn call(&self, core: &Core, method: &str, params: Value) -> Result<Value, String> {
        let result = self.try_call(core, method, params).await;
        self.heed(core, result)
    }

    async fn try_call(&self, core: &Core, method: &str, params: Value) -> Result<Value, Failed> {
        let token = self.token(core).await?;
        // Only what the server lists goes to it, so nothing meant for this
        // computer does.
        self.know_info().await?;
        if !self.offers(method) {
            return calls::without(method).ok_or_else(|| {
                Failed::Said("This isn't available for mail kept on a Meron server".into())
            });
        }
        let known = |id: &str| self.accounts.borrow().contains(id);
        let mut params = calls::params(method, params, known, &self.session);
        if method == "account.connect" && self.has_own_mailboxes() {
            // It knows its own servers, and refuses any other.
            let theirs = |key: &String, _: &mut Value| {
                matches!(
                    key.as_str(),
                    "id" | "email" | "password" | "display_name" | "sender_name"
                )
            };
            if let Some(params) = params.as_object_mut() {
                params.retain(theirs);
            }
        }
        let files = calls::files_in(method).filter(|files| params[*files].is_array());
        let given = params.clone();
        let mut uploaded = Vec::new();
        if let Some(files) = files {
            uploaded = self.upload_all(&token, &mut params[files]).await?;
        }
        let command = calls::command(method);
        let ask = |params: Value| {
            let body = json!({ "method": command, "params": params });
            let (client, token) = (self.client.clone(), token.clone());
            async move {
                client
                    .post("/api/call", &token, &body, calls::patience(method))
                    .await
            }
        };
        let mut answered = ask(params).await;
        if let Err(Failed::Said(err)) = &answered
            && let Some(files) = files
            && err.contains("no longer available")
        {
            // Dropped by the server since: up again, once.
            self.forget_staged(&uploaded);
            let mut params = given;
            uploaded = self.upload_all(&token, &mut params[files]).await?;
            answered = ask(params).await;
        }
        let answer = calls::answer(method, answered?["result"].take());
        if !uploaded.is_empty() && command != "mail.saveDraft" {
            // Sent: they would only take up room there.
            self.forget_staged(&uploaded);
        }
        // Those of a chat go once the chat's service has them, by the server.
        if !uploaded.is_empty() && !matches!(command, "mail.saveDraft" | "chat.send") {
            let body = json!({ "method": "composer.releaseFiles", "params": { "keys": uploaded } });
            let patience = Duration::from_secs(30);
            let released = self.client.post("/api/call", &token, &body, patience);
            // It drops them by itself in a day.
            let _ = released.await;
        }
        if method == "account.list" {
            let accounts = answer["accounts"].as_array().into_iter().flatten();
            let ids = accounts.map(|account| str_of(account, "id")).collect();
            self.accounts.replace(ids);
        }
        Ok(answer)
    }

    fn forget_staged(&self, keys: &[String]) {
        let mut staged = self.staged.borrow_mut();
        staged.retain(|_, (key, _)| !keys.contains(key));
    }

    /// Has each of `files` that is on this computer named by its key on the
    /// server, where it goes first. Those keys.
    async fn upload_all(&self, token: &str, files: &mut Value) -> Result<Vec<String>, Failed> {
        let mut keys = Vec::new();
        for file in files.as_array_mut().into_iter().flatten() {
            let path = str_of(file, "path");
            if path.is_empty() {
                continue;
            }
            let name = match str_of(file, "filename") {
                name if name.is_empty() => str_of(file, "name"),
                name => name,
            };
            let key = self
                .upload(token, &path, &name, &str_of(file, "mime"))
                .await?;
            if let Some(file) = file.as_object_mut() {
                file.remove("path");
                file.insert("key".into(), json!(key));
            }
            keys.push(key);
        }
        Ok(keys)
    }

    /// A draft is saved again and again with the same files, which go once.
    async fn upload(
        &self,
        token: &str,
        path: &str,
        name: &str,
        mime: &str,
    ) -> Result<String, Failed> {
        let failed = |err: &dyn std::fmt::Display| {
            Failed::Said(format!("{name} couldn't be sent to the server: {err}"))
        };
        let info = std::fs::metadata(path).map_err(|err| failed(&err))?;
        let changed = info.modified().map_err(|err| failed(&err))?;
        let file = (path.to_string(), info.len(), changed);
        if let Some((key, since)) = self.staged.borrow().get(&file)
            && since.elapsed() < STAGED_FOR
        {
            return Ok(key.clone());
        }
        let name_there = glib::Uri::escape_string(name, None::<&str>, false);
        let to = format!("/composer/upload?name={name_there}");
        let message = self.client.message("POST", &to, token)?;
        if let Some(headers) = message.request_headers() {
            headers.append("X-Meron-Upload", "1");
        }
        let body = gio::File::for_path(path)
            .read_future(glib::Priority::DEFAULT)
            .await
            .map_err(|err| failed(&err.message()))?;
        let mime = if mime.is_empty() {
            "application/octet-stream"
        } else {
            mime
        };
        message.set_request_body(Some(mime), Some(&body), info.len() as isize);
        let answer = self.client.for_files().ask(&message, FILE_WAIT).await;
        let answer = answer.map_err(|err| match err {
            Failed::Said(text) => failed(&text),
            err => err,
        })?;
        let key = str_of(&answer, "key");
        if key.is_empty() {
            return Err(failed(&"it wasn't kept"));
        }
        let kept = (key.clone(), Instant::now());
        self.staged.borrow_mut().insert(file, kept);
        Ok(key)
    }

    /// Bring the server's file `key` to this computer, if it isn't there.
    pub async fn fetch(&self, core: &Core, key: &str) -> Result<PathBuf, String> {
        let path = self.path_of(key).ok_or("This attachment isn't available")?;
        if path.is_file() {
            return Ok(path);
        }
        let underway = self.fetching.borrow().get(key).cloned();
        if let Some(underway) = underway.filter(|wait| !wait.is_closed()) {
            let _ = underway.recv().await;
            let there = path.is_file().then_some(path);
            return there.ok_or_else(|| "The file couldn't be downloaded".into());
        }
        let (_done, wait) = async_channel::bounded(1);
        self.fetching.borrow_mut().insert(key.to_string(), wait);
        let fetched = self.download(core, key, &path).await;
        self.fetching.borrow_mut().remove(key);
        self.heed(core, fetched)?;
        Ok(path)
    }

    /// The same for a picture to show, which is done without if need be.
    pub async fn fetch_picture(&self, core: &Core, key: &str) -> Option<PathBuf> {
        if self.missing.borrow().contains(key) {
            return None;
        }
        let fetched = self.fetch(core, key).await.ok();
        if fetched.is_none() {
            self.missing.borrow_mut().insert(key.to_string());
        }
        fetched
    }

    async fn download(&self, core: &Core, key: &str, path: &Path) -> Result<(), Failed> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let token = self.token(core).await?;
        let there = glib::Uri::escape_string(key, Some("/"), false);
        let message = self
            .client
            .message("GET", &format!("/media/{there}"), &token)?;
        // It may have to wait its turn behind other files.
        let files = self.client.for_files();
        let body = glib::future_with_timeout(FILE_WAIT, files.open(&message))
            .await
            .map_err(|_| Failed::Said("The server takes too long to answer".into()))??;
        let failed = |err: std::io::Error| Failed::Said(err.to_string());
        let folder = path.parent().unwrap_or(Path::new("/"));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(failed)?;
        // Whole or not at all, whoever else fetches it meanwhile.
        let part = Part(folder.join(format!(".fetch-{}", glib::uuid_string_random())));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part.0)
            .map_err(failed)?;
        loop {
            let read = body.read_bytes_future(256 << 10, glib::Priority::DEFAULT);
            let bytes = match glib::future_with_timeout(SILENCE, read).await {
                Ok(bytes) => bytes.map_err(|err| unreached(&err))?,
                Err(_) => return Err(Failed::Said("The server stopped sending it".into())),
            };
            if bytes.is_empty() {
                break;
            }
            std::io::Write::write_all(&mut file, &bytes).map_err(failed)?;
        }
        std::fs::rename(&part.0, path).map_err(failed)
    }

    /// Hand on the server's events for as long as the app runs.
    pub async fn follow(core: Weak<Core>) {
        let mut wait = Duration::from_secs(1);
        loop {
            let started = Instant::now();
            {
                let Some(core) = core.upgrade() else { return };
                let Some(server) = &core.server else { return };
                let ended = server.listen(&core).await;
                let ended = server.heed(&core, ended);
                // Even one that never opened: what the app read as it started
                // may have failed too, and is to be read again.
                server.opened.set(true);
                if server.closed.get().is_some() {
                    return;
                }
                if let Err(err) = ended {
                    eprintln!("meron-gnome: the server's events: {err}");
                }
            }
            if started.elapsed() > Duration::from_secs(60) {
                wait = Duration::from_secs(1);
            }
            glib::timeout_future(wait).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    /// One stream of events, until it ends.
    async fn listen(&self, core: &Core) -> Result<(), Failed> {
        let token = self.token(core).await?;
        // Reminders are given here: the server sends those due.
        let message = self
            .client
            .message("GET", "/api/events?reminders=1", &token)?;
        if let Some(headers) = message.request_headers() {
            headers.append("Accept", "text/event-stream");
            // With it come the reminders missed since.
            let last = self.last_event.borrow();
            if !last.is_empty() {
                headers.append("Last-Event-ID", &last);
            }
        }
        let opening = glib::future_with_timeout(SILENCE, self.client.open(&message));
        let silent = || Failed::Said("The server says nothing".into());
        let body = opening.await.map_err(|_| silent())??;
        self.missing.take();
        // The first is of no use: the app reads everything as it starts.
        let again = self.opened.replace(true);
        let lines = gio::DataInputStream::new(&body);
        loop {
            let read = lines.read_line_future(glib::Priority::DEFAULT);
            let read = glib::future_with_timeout(SILENCE, read);
            let text = read
                .await
                .map_err(|_| silent())?
                .map_err(|err| unreached(&err))?;
            let Some(text) = text else { return Ok(()) };
            match line(String::from_utf8_lossy(&text).trim_end()) {
                Some(Line::Id(id)) => {
                    self.last_event.replace(id);
                }
                Some(Line::Event(event, _)) if event == OPENED && !again => {}
                Some(Line::Event(event, detail)) => core.announce(&event, detail),
                None => {}
            }
        }
    }
}

/// A file being fetched, gone unless it was moved to its place.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where, in the folder `media`, the files of the sign-in `token_key` names
/// are kept.
fn files_of(media: &Path, token_key: &str) -> PathBuf {
    media.join("_server").join(token_key)
}

/// Forget what the server `id` says of itself.
pub fn forget_info(folder: &Path, id: &str) {
    let _ = std::fs::remove_file(info_of(folder, id));
}

/// Remove what was kept of a sign-in that ended.
pub fn forget_files(media: &Path, token_key: &str) {
    if plain_path(token_key).is_some() {
        let _ = std::fs::remove_dir_all(files_of(media, token_key));
    }
}

/// Follow the server's events, if one is open.
pub fn follow(core: &Rc<Core>) {
    if core.server.is_some() {
        glib::spawn_future_local(Server::follow(Rc::downgrade(core)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_when_it_is_for_people() {
        assert_eq!(refusal(422, br#"{"error":"no room"}"#), "no room");
        assert_eq!(
            refusal(413, b"a.pdf is larger than 50 MB\n"),
            "a.pdf is larger than 50 MB"
        );
        assert_eq!(
            refusal(502, b"<html>Bad Gateway</html>"),
            "The server answered with 502"
        );
        assert_eq!(refusal(500, b""), "The server answered with 500");
    }

    #[test]
    fn the_event_stream_is_read_by_its_lines() {
        assert_eq!(line("id: 12"), Some(Line::Id("12".into())));
        assert_eq!(
            line(r#"data: {"event":"mail.synced","detail":{"account":"ann"}}"#),
            Some(Line::Event(
                "mail.synced".into(),
                json!({ "account": "ann" })
            ))
        );
        for text in ["", ": keep-alive", "data: {", "data: {}", "event: x"] {
            assert_eq!(line(text), None, "{text}");
        }
    }

    #[test]
    fn a_servers_files_stay_in_their_folder() {
        assert!(plain_path("ann/INBOX/1/0.txt").is_some());
        for key in ["", "/etc/passwd", "../a", "a/../../b", "a\\..\\b"] {
            assert!(plain_path(key).is_none(), "{key}");
        }
    }

    #[test]
    fn only_a_meron_server_is_taken_for_one() {
        assert_eq!(Info::read(&json!({ "server": "other" })), None);
        let info = Info::read(&json!({ "server": "meron", "sign_in": "local",
            "mailbox_hosts": "configured", "commands": ["mail.send"] }))
        .unwrap();
        assert!(info.own_mailboxes && info.commands.contains("mail.send"));
    }

    /// Against a real server: MERON_TEST_SERVER is its address, and
    /// MERON_TEST_CORE a core to run. See CONTRIBUTING.md.
    #[test]
    #[ignore = "needs a running meron-server"]
    fn a_real_server_is_used_as_the_core_is() {
        use crate::server_profiles::{ServerProfiles, SignedIn};
        let url = std::env::var("MERON_TEST_SERVER").unwrap();
        let core = PathBuf::from(std::env::var("MERON_TEST_CORE").unwrap());
        let dir = std::env::temp_dir().join(format!("meron-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let start = || Core::start(&core, crate::core::Profile::in_folder(&dir)).unwrap();
        glib::MainContext::default().block_on(async {
            let (info, said) = look_at(&url).await.unwrap();
            assert!(info.commands.contains("mail.threadList"));
            let wrong = sign_in(&url, "alice@mail.test", "wrong").await;
            assert!(wrong.is_err());
            let (token, name) = sign_in(&url, "alice@mail.test", "testpass").await.unwrap();

            // Kept as the settings do, with this computer's mail open.
            let profiles = ServerProfiles::new(&dir);
            let profile = profiles
                .prepare(&SignedIn {
                    url: url.clone(),
                    signed_in_as: name,
                    name: String::new(),
                    server_name: info.name,
                })
                .unwrap();
            let here = start();
            let params = json!({ "profile": profile.token_key, "token": token });
            here.call_here("server.tokenSet", params).await.unwrap();
            profiles.keep(&profile).unwrap();
            profiles.set_active(&profile.id).unwrap();
            keep_info(&dir, &profile.id, &said);
            drop(here);
            glib::timeout_future(Duration::from_secs(1)).await;

            let core = start();
            assert!(!core.offers("account.setPaused") && core.offers("messages.recent"));
            follow(&core);
            let listed = core.call("account.list", json!({})).await.unwrap();
            let account = str_of(&listed["accounts"][0], "id");
            assert!(!account.is_empty(), "{listed}");

            // Sent with a file, as the compose window does.
            let file = dir.join("notes & more.txt");
            std::fs::write(&file, "what the file says").unwrap();
            let subject = format!("Live {}", std::process::id());
            let mail = json!({ "account": account, "to": "alice@mail.test", "cc": "", "bcc": "",
                "subject": subject, "body": "Hello from the test",
                "attachments": [{ "path": file, "filename": "notes & more.txt",
                    "mime": "text/plain" }] });
            core.call("send", mail).await.unwrap();

            let mut found = Value::Null;
            for _ in 0..30 {
                let params = json!({ "account": account, "folder": "INBOX", "group": true,
                    "limit": 50, "query": "" });
                let page = core.call("messages.recent", params).await.unwrap();
                let threads = page["threads"].as_array().unwrap();
                if let Some(one) = threads.iter().find(|one| str_of(one, "subject") == subject) {
                    found = one.clone();
                    break;
                }
                glib::timeout_future(Duration::from_secs(1)).await;
            }
            let ids = crate::reader::MailThread::parse(&str_of(&found, "thread_id"))
                .unwrap_or_else(|| panic!("not arrived: {found}"));
            let read = core.call("messages.thread", ids.params()).await.unwrap();
            let messages = read["messages"].as_array().unwrap();
            let files = messages
                .iter()
                .find_map(|message| message["attachments"].as_array().filter(|a| !a.is_empty()));
            let key = str_of(&files.unwrap()[0], "key");
            assert!(core.is_elsewhere(&key));
            let path = core.fetch_media(&key).await.unwrap();
            assert_eq!(std::fs::read_to_string(path).unwrap(), "what the file says");
            assert!(core.fetch_media("none/INBOX/1/0.txt").await.is_err());

            let folders = core
                .call("folders.list", json!({ "account": account }))
                .await
                .unwrap();
            let folders = folders["folders"].as_array().unwrap().clone();
            assert!(
                folders.iter().any(|one| one["name"] == "INBOX"),
                "{folders:?}"
            );
            let mut seen = ids.params();
            seen["seen"] = json!(true);
            core.call("messages.markRead", seen).await.unwrap();
            let mut gone = ids.params();
            gone["uids"] = json!([]);
            // None named: nothing goes.
            let _ = core.call("messages.delete", gone).await;
            let still = core.call("messages.thread", ids.params()).await.unwrap();
            assert_eq!(still["messages"].as_array().unwrap().len(), messages.len());
            core.call("messages.delete", ids.params()).await.unwrap();

            // A draft saved again with its file, which goes up once, then
            // scheduled with it, and both taken back.
            let named = json!({ "account_id": account, "draft": true });
            let named = core.call("mail.allocateIdentity", named).await.unwrap();
            let id = str_of(&named, "message_id");
            let mut draft = json!({ "account": account, "to": "bob@mail.test", "cc": "",
                "bcc": "", "subject": "Kept", "body": "Not yet", "draft_id": id,
                "attachments": [{ "path": file, "filename": "a.txt", "mime": "text/plain" }] });
            core.call("save_draft", draft.clone()).await.unwrap();
            draft["body"] = json!("Not yet, still");
            core.call("save_draft", draft.clone()).await.unwrap();
            assert_eq!(core.server.as_ref().unwrap().staged.borrow().len(), 1);
            draft["account_id"] = json!(account);
            draft["id"] = json!(subject);
            draft["send_at"] = json!(glib::real_time() / 1_000_000 + 86_400);
            draft.as_object_mut().unwrap().remove("draft_id");
            core.call("scheduled.create", draft).await.unwrap();
            let queued = json!({ "id": subject });
            let read = core.call("scheduled.read", queued.clone()).await.unwrap();
            assert!(read.to_string().contains("a.txt"), "{read}");
            core.call("scheduled.cancel", queued).await.unwrap();
            let discard = json!({ "account": account, "draft_id": id });
            core.call("discard_draft", discard).await.unwrap();

            for (method, params) in [
                ("chat.list", json!({})),
                ("caldav.calendars", json!({})),
                ("scheduled.list", json!({})),
                ("sync.status", json!({})),
            ] {
                let answer = core.call(method, params).await;
                assert!(answer.is_ok(), "{method}: {answer:?}");
            }
            let set = json!({ "key": "gnome_test", "value": "x", "seq": 1 });
            core.call("app.prefsSet", set).await.unwrap();

            // The token ended by another hand: said once, as an event.
            sign_out(&url, &token).await;
            assert!(core.call("account.list", json!({})).await.is_err());
            let mut events = Vec::new();
            while let Ok(event) = core.events.try_recv() {
                events.push(event.0);
            }
            eprintln!("events: {events:?}");
            assert_eq!(events.iter().filter(|one| *one == CLOSED).count(), 1);
            assert!(events.iter().any(|one| one.starts_with("mail.")));
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
