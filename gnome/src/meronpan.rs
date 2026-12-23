//! Talking to Meronpan, the companion app that translates on this computer:
//! finding it, pairing with it, and calling its tools over MCP. As Meron
//! does it, down to the settings both keep.

use super::Window;
use super::str_of;
use gtk::{gio, glib};
use serde_json::{Value, json};
use soup::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const PORT: &str = "meronpan_port";
const OWN_PATH: &str = "meronpan_path";
const WAS_PAIRED: &str = "meronpan_was_paired";

const DEFAULT_PORT: u16 = 43828;
/// The version of the protocol spoken here.
const PROTOCOL: &str = "1";
const PROBE: Duration = Duration::from_millis(250);
const START: Duration = Duration::from_secs(5);
const PAIRING: Duration = Duration::from_secs(120);
/// More than any answer to a message takes.
const LONGEST_ANSWER: usize = 16 * 1024 * 1024;

/// Who translates, among those Meronpan can use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub on_device: bool,
    pub available: bool,
}

impl Agent {
    fn of(value: &Value) -> Agent {
        Agent {
            id: str_of(value, "id"),
            name: str_of(value, "name"),
            on_device: value["onDevice"] == true,
            // Its choice for us is told without this.
            available: value["available"] != false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    NotInstalled,
    /// And why not, if starting it was tried.
    NotRunning(String),
    PortInUse,
    /// Too old, or too new.
    Incompatible,
    NeedsPairing,
    Ready {
        /// Meronpan's own choice.
        agent: Option<Agent>,
        agents: Vec<Agent>,
    },
}

/// What answers on Meronpan's port.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Probed {
    Nothing,
    Meronpan,
    /// One from before it told who it is.
    Outdated,
    Other,
}

#[derive(Debug)]
enum Failure {
    Unauthorized,
    /// It no longer knows the session, as after it was started again.
    SessionGone,
    Other(String),
}

impl Failure {
    fn text(self) -> String {
        match self {
            Failure::Unauthorized => "Meronpan no longer knows Meron: pair again".into(),
            Failure::SessionGone => "Meronpan was started again meanwhile".into(),
            Failure::Other(text) => text,
        }
    }
}

struct Session {
    port: u16,
    token: String,
    /// Empty when the server keeps none.
    id: String,
    version: String,
}

pub struct Meronpan {
    http: soup::Session,
    /// The token as the keyring has it, once read.
    token: RefCell<Option<String>>,
    session: RefCell<Option<Rc<Session>>>,
    asked: Cell<u64>,
}

type Progress<'a> = &'a dyn Fn(f64, f64);

impl Meronpan {
    pub fn new() -> Meronpan {
        let http = soup::Session::new();
        // It is on this computer: no proxy hears of it.
        http.set_proxy_resolver(None::<&gio::ProxyResolver>);
        Meronpan {
            http,
            token: RefCell::default(),
            session: RefCell::default(),
            asked: Cell::new(0),
        }
    }

    fn request(&self, method: &str, port: u16, path: &str) -> soup::Message {
        let message = soup::Message::new(method, &format!("http://127.0.0.1:{port}{path}"))
            .expect("the address is valid");
        // The token goes nowhere else.
        message.add_flags(soup::MessageFlags::NO_REDIRECT);
        message
    }

    async fn probe(&self, port: u16) -> Probed {
        let message = self.request("GET", port, "/meronpan");
        let asked = self
            .http
            .send_and_read_future(&message, glib::Priority::DEFAULT);
        let answer = match glib::future_with_timeout(PROBE, asked).await {
            Ok(Ok(answer)) => answer,
            // Something that doesn't speak HTTP listens there.
            Ok(Err(err)) if err.kind::<soup::SessionError>().is_some() => return Probed::Other,
            _ => return Probed::Nothing,
        };
        let plain = message.response_headers().and_then(|headers| {
            let kept = headers.one("Cache-Control")?;
            Some(kept == "no-store")
        });
        told(message.status_code(), plain == Some(true), &answer)
    }

    /// One message to the server, and its answer to a request.
    async fn post(
        &self,
        session: &Session,
        body: &Value,
        progress: Option<Progress<'_>>,
    ) -> Result<(Value, String), Failure> {
        let message = self.request("POST", session.port, "/mcp");
        let headers = message.request_headers().expect("a request has headers");
        headers.replace("Authorization", &format!("Bearer {}", session.token));
        headers.replace("Accept", "application/json, text/event-stream");
        if !session.id.is_empty() {
            headers.replace("Mcp-Session-Id", &session.id);
        }
        if !session.version.is_empty() {
            headers.replace("MCP-Protocol-Version", &session.version);
        }
        let bytes = glib::Bytes::from_owned(body.to_string());
        message.set_request_body_from_bytes(Some("application/json"), Some(&bytes));
        let other = |err: glib::Error| Failure::Other(err.message().to_string());
        let stream = self
            .http
            .send_future(&message, glib::Priority::DEFAULT)
            .await
            .map_err(other)?;
        match message.status_code() {
            200..=299 => {}
            401 => return Err(Failure::Unauthorized),
            404 if !session.id.is_empty() => return Err(Failure::SessionGone),
            status => {
                return Err(Failure::Other(format!("Meronpan answered with {status}")));
            }
        }
        let answered = message.response_headers();
        let header = |name: &str| {
            let found = answered.as_ref().and_then(|headers| headers.one(name));
            found.map(|value| value.to_string()).unwrap_or_default()
        };
        let id = header("Mcp-Session-Id");
        let Some(wanted) = body["id"].as_u64() else {
            return Ok((Value::Null, id));
        };
        let events = header("Content-Type").starts_with("text/event-stream");
        let lines = gio::DataInputStream::new(&stream);
        lines.set_newline_type(gio::DataStreamNewlineType::Any);
        let mut data = String::new();
        let mut read = 0;
        loop {
            let line = lines
                .read_line_future(glib::Priority::DEFAULT)
                .await
                .map_err(other)?;
            let ended = line.is_none();
            let line = String::from_utf8_lossy(line.as_deref().unwrap_or_default());
            read += line.len();
            if read > LONGEST_ANSWER {
                return Err(Failure::Other("Meronpan's answer is too long".into()));
            }
            if !events {
                data.push_str(&line);
                data.push('\n');
            } else if let Some(rest) = line.strip_prefix("data:") {
                data.push_str(rest);
                data.push('\n');
            }
            // An empty line ends an event.
            let whole = ended || (events && line.is_empty());
            if !whole {
                continue;
            }
            if data.trim().is_empty() {
                if ended {
                    return Err(Failure::Other("Meronpan ended without an answer".into()));
                }
                continue;
            }
            let told: Value = serde_json::from_str(&data)
                .map_err(|_| Failure::Other("Meronpan's answer can't be read".into()))?;
            data.clear();
            if told["method"] == "notifications/progress" {
                let params = &told["params"];
                if let (Some(progress), Some(done), Some(total)) = (
                    progress,
                    params["progress"].as_f64(),
                    params["total"].as_f64(),
                ) {
                    progress(done, total);
                }
            } else if told["id"].as_u64() == Some(wanted) {
                if told["error"].is_object() {
                    return Err(Failure::Other(str_of(&told["error"], "message")));
                }
                return Ok((told["result"].clone(), id));
            }
        }
    }

    fn next(&self) -> u64 {
        self.asked.set(self.asked.get() + 1);
        self.asked.get()
    }

    async fn connected(&self, port: u16, token: &str) -> Result<Rc<Session>, Failure> {
        let open = self.session.borrow().clone();
        if let Some(open) = open.filter(|open| open.port == port && open.token == token) {
            return Ok(open);
        }
        let mut session = Session {
            port,
            token: token.to_string(),
            id: String::new(),
            version: String::new(),
        };
        let hello = json!({
            "jsonrpc": "2.0",
            "id": self.next(),
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "meron-gnome", "version": super::app_version() },
            },
        });
        let (about, id) = self.post(&session, &hello, None).await?;
        session.id = id;
        session.version = str_of(&about, "protocolVersion");
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        self.post(&session, &ready, None).await?;
        let session = Rc::new(session);
        self.session.replace(Some(session.clone()));
        Ok(session)
    }

    async fn call(
        &self,
        port: u16,
        token: &str,
        tool: &str,
        arguments: Value,
        progress: Option<Progress<'_>>,
    ) -> Result<Value, Failure> {
        let mut again = true;
        loop {
            let session = self.connected(port, token).await?;
            let id = self.next();
            let mut params = json!({ "name": tool, "arguments": arguments });
            if progress.is_some() {
                params["_meta"] = json!({ "progressToken": format!("t{id}") });
            }
            let asked = json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params,
            });
            match self.post(&session, &asked, progress).await {
                Ok((result, _)) => return output(&result).map_err(Failure::Other),
                Err(failure) => {
                    self.session.replace(None);
                    if !matches!(failure, Failure::SessionGone) || !again {
                        return Err(failure);
                    }
                    again = false;
                }
            }
        }
    }
}

/// Who answered the probe.
fn told(status: u32, no_store: bool, answer: &[u8]) -> Probed {
    if status == 404 && no_store {
        return Probed::Outdated;
    }
    let who: Value = serde_json::from_slice(answer).unwrap_or_default();
    if status == 200 && who["app"] == "meronpan" {
        Probed::Meronpan
    } else {
        Probed::Other
    }
}

/// What a tool gave back, however it wrapped it.
fn output(result: &Value) -> Result<Value, String> {
    let text = result["content"][0]["text"].as_str();
    if result["isError"] == true {
        return Err(text
            .filter(|text| !text.is_empty())
            .unwrap_or("Meronpan couldn't do it")
            .to_string());
    }
    if result["structuredContent"].is_object() {
        return Ok(result["structuredContent"].clone());
    }
    text.and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| "Meronpan's answer can't be read".to_string())
}

fn usable_port(port: &Value) -> Option<u16> {
    let port = port.as_u64()?;
    u16::try_from(port).ok().filter(|port| *port >= 1024)
}

/// What Meronpan leaves in the user's configuration for others to find it.
fn app_info(config: &Path) -> Value {
    std::fs::read(config.join("meronpan/app.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn can_run(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
}

/// Meronpan's program: the one the user chose, the one that ran last, or one
/// where programs are installed.
fn program(own: &str, info: &Value) -> Option<PathBuf> {
    let told = [own.trim().to_string(), str_of(info, "executable")];
    let told = told
        .into_iter()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let usual = glib::find_program_in_path("meronpan").into_iter().chain([
        glib::home_dir().join(".local/bin/meronpan"),
        PathBuf::from("/usr/bin/meronpan"),
        PathBuf::from("/usr/local/bin/meronpan"),
        PathBuf::from("/opt/meronpan/meronpan"),
    ]);
    told.chain(usual).find(|path| can_run(path))
}

/// Start it so that it outlives this app.
fn start(program: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .arg("--background")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

impl Window {
    async fn meronpan_place(self: &Rc<Self>) -> (u16, Option<PathBuf>) {
        let wanted = json!({ "keys": [PORT, OWN_PATH] });
        let prefs = self.core.call("app.prefsGet", wanted).await;
        let prefs = prefs.unwrap_or_default()["prefs"].take();
        let info = app_info(&glib::user_config_dir());
        let port = usable_port(&prefs[PORT])
            .or_else(|| usable_port(&info["port"]))
            .unwrap_or(DEFAULT_PORT);
        (port, program(&str_of(&prefs, OWN_PATH), &info))
    }

    pub async fn meronpan_port(self: &Rc<Self>) -> u16 {
        self.meronpan_place().await.0
    }

    async fn meronpan_token(&self) -> String {
        let known = self.meronpan.token.borrow().clone();
        if let Some(token) = known {
            return token;
        }
        match self.core.call("translate.tokenGet", json!({})).await {
            Ok(result) => {
                let token = str_of(&result, "token").trim().to_string();
                self.meronpan.token.replace(Some(token.clone()));
                token
            }
            // Read again the next time: the keyring may only be locked.
            Err(_) => String::new(),
        }
    }

    pub async fn forget_meronpan(&self) {
        self.meronpan.token.replace(Some(String::new()));
        self.meronpan.session.replace(None);
        if let Err(err) = self.core.call("translate.tokenDelete", json!({})).await {
            self.say_in_front(&format!("Couldn't forget the pairing: {err}"));
        }
    }

    /// How things stand with Meronpan. `begin` starts it when it isn't
    /// running.
    // feature: mail.translate-setup
    // Meron's translate.pair, translate.setPort and translate.launch.
    pub async fn meronpan_state(self: &Rc<Self>, begin: bool) -> State {
        let (port, program) = self.meronpan_place().await;
        let mut probed = self.meronpan.probe(port).await;
        if probed == Probed::Nothing {
            let Some(program) = program else {
                return State::NotInstalled;
            };
            if !begin {
                return State::NotRunning(String::new());
            }
            if let Err(err) = start(&program) {
                return State::NotRunning(err.to_string());
            }
            let began = Instant::now();
            while probed == Probed::Nothing && began.elapsed() < START {
                glib::timeout_future(Duration::from_millis(150)).await;
                probed = self.meronpan.probe(port).await;
            }
        }
        match probed {
            Probed::Nothing => return State::NotRunning("It didn't start in time".into()),
            Probed::Other => return State::PortInUse,
            Probed::Outdated => return State::Incompatible,
            Probed::Meronpan => {}
        }
        let token = self.meronpan_token().await;
        if token.is_empty() {
            return State::NeedsPairing;
        }
        let about = self
            .ask_meronpan("meron.capabilities", json!({}), None)
            .await;
        let agents = match &about {
            Ok(about) if str_of(about, "protocolVersion") != PROTOCOL => {
                return State::Incompatible;
            }
            Ok(_) => self.ask_meronpan("meron.backends", json!({}), None).await,
            Err(_) => Ok(Value::Null),
        };
        match (about, agents) {
            (Ok(about), Ok(agents)) => State::Ready {
                agent: about["backend"]
                    .is_object()
                    .then(|| Agent::of(&about["backend"])),
                agents: agents["backends"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(Agent::of)
                    .collect(),
            },
            // It turned the token down.
            _ if self.meronpan_token().await.is_empty() => State::NeedsPairing,
            (Err(err), _) | (_, Err(err)) => State::NotRunning(err),
        }
    }

    /// Call one of Meronpan's tools, already paired with.
    pub async fn ask_meronpan(
        self: &Rc<Self>,
        tool: &str,
        arguments: Value,
        progress: Option<Progress<'_>>,
    ) -> Result<Value, String> {
        let port = self.meronpan_port().await;
        let token = self.meronpan_token().await;
        if token.is_empty() {
            return Err(Failure::Unauthorized.text());
        }
        let result = self
            .meronpan
            .call(port, &token, tool, arguments, progress)
            .await;
        if matches!(result, Err(Failure::Unauthorized)) {
            self.forget_meronpan().await;
        }
        result.map_err(Failure::text)
    }

    /// Ask Meronpan to let this app in. The user compares `code` there, so
    /// this answers only once they did.
    pub async fn pair_meronpan(self: &Rc<Self>, code: &str) -> Result<(), String> {
        let port = self.meronpan_port().await;
        let message = self.meronpan.request("POST", port, "/pair");
        let body = json!({ "clientName": "Meron", "code": code }).to_string();
        let bytes = glib::Bytes::from_owned(body);
        message.set_request_body_from_bytes(Some("application/json"), Some(&bytes));
        let asked = self
            .meronpan
            .http
            .send_and_read_future(&message, glib::Priority::DEFAULT);
        let late = || "Nobody answered in Meronpan".to_string();
        let answer = glib::future_with_timeout(PAIRING, asked)
            .await
            .map_err(|_| late())?
            .map_err(|err| err.message().to_string())?;
        match message.status_code() {
            200 => {}
            403 => return Err("Meronpan turned it down".into()),
            408 => return Err(late()),
            status => return Err(format!("Meronpan answered with {status}")),
        }
        let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
        let token = str_of(&answer, "token").trim().to_string();
        if token.is_empty() {
            return Err("Meronpan's answer can't be read".into());
        }
        self.meronpan.session.replace(None);
        self.meronpan.token.replace(Some(token.clone()));
        self.set_pref(WAS_PAIRED, json!(true)).await;
        // Kept or not, it holds until the app quits.
        self.core
            .call("translate.tokenSet", json!({ "token": token }))
            .await
            .map(|_| ())
            .map_err(|err| format!("Couldn't keep the pairing: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meronpan_says_who_it_is() {
        let us = br#"{"app":"meronpan"}"#;
        assert_eq!(told(200, true, us), Probed::Meronpan);
        assert_eq!(told(404, true, b"404 page not found"), Probed::Outdated);
        assert_eq!(told(404, false, b""), Probed::Other);
        assert_eq!(told(200, false, b"<html>"), Probed::Other);
        assert_eq!(told(500, false, us), Probed::Other);
    }

    #[test]
    fn a_tools_answer_is_read_either_way() {
        let structured = json!({ "structuredContent": { "tags": ["ja"] } });
        assert_eq!(output(&structured).unwrap()["tags"][0], "ja");
        let text = json!({ "content": [{ "type": "text", "text": "{\"tags\":[\"ja\"]}" }] });
        assert_eq!(output(&text).unwrap()["tags"][0], "ja");
        let failed = json!({ "isError": true, "content": [{ "text": "no" }] });
        assert_eq!(output(&failed), Err("no".to_string()));
        assert!(output(&json!({})).is_err());
    }

    #[test]
    fn a_port_is_one_anyone_may_use() {
        assert_eq!(usable_port(&json!(43828)), Some(43828));
        for wrong in [
            json!(0),
            json!(80),
            json!(70000),
            json!("43828"),
            Value::Null,
        ] {
            assert_eq!(usable_port(&wrong), None);
        }
    }

    #[test]
    fn the_program_told_is_taken_only_if_it_runs() {
        let dir = std::env::temp_dir().join(format!("meronpan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("meronpan")).unwrap();
        let about = r#"{"executable":"/bin/sh","port":5000}"#;
        std::fs::write(dir.join("meronpan/app.json"), about).unwrap();
        let info = app_info(&dir);
        assert_eq!(usable_port(&info["port"]), Some(5000));
        let own = dir.join("meronpan/app.json");
        // Not a program: the one that ran last is.
        let found = program(own.to_str().unwrap(), &info);
        assert_eq!(found, Some(PathBuf::from("/bin/sh")));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(app_info(&dir), Value::Null);
    }
}
