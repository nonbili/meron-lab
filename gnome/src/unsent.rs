//! What is being written and not in Drafts yet. Drafts are kept on the mail
//! server, which may be out of reach: until a save there went through, the
//! text is in this computer's store, which is encrypted, and opens again at
//! the next start if the app or the computer went meanwhile.

use super::attachments::Attached;
use super::compose::{Draft, Opening, sendable};
use super::core::Core;
use super::drafts::Keeper;
use super::i18n::{because, t};
use super::lock::{Guard, Secrecy};
use super::rich::{Line, Marks, Run};
use super::{Window, str_of};
use gtk::glib;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

/// The setting it is kept as. One the core doesn't know stays on this device.
const UNSENT: &str = "gnome_unsent";

pub struct Unsent {
    /// When the app did: files of drafts older than this are the last run's.
    started: SystemTime,
    /// Each message by a name of its own.
    all: RefCell<Map<String, Value>>,
    /// What was there at the start was read: before, writing would drop it.
    read: Cell<bool>,
    writes: Cell<u64>,
    /// How many of them go on.
    writing: Cell<usize>,
    /// The session is ending: what isn't saved stays for the next.
    closing: Cell<bool>,
    /// Left by the last run and not opened yet, as its account can't be used.
    waiting: RefCell<Map<String, Value>>,
}

impl Default for Unsent {
    fn default() -> Self {
        Unsent {
            started: SystemTime::now(),
            all: RefCell::default(),
            read: Cell::default(),
            writes: Cell::default(),
            writing: Cell::default(),
            closing: Cell::default(),
            waiting: RefCell::default(),
        }
    }
}

impl Unsent {
    /// Keep `entry` as `id`, or no longer.
    pub fn keep(&self, core: &Rc<Core>, id: &str, entry: Option<Value>) {
        if self.closing.get() && entry.is_none() {
            return;
        }
        let changed = {
            let mut all = self.all.borrow_mut();
            match entry {
                Some(entry) => all.insert(id.to_string(), entry.clone()) != Some(entry),
                None => all.remove(id).is_some(),
            }
        };
        if changed {
            let core = core.clone();
            self.writing.set(self.writing.get() + 1);
            glib::spawn_future_local(async move {
                core.unsent.write(&core).await;
                let writing = &core.unsent.writing;
                writing.set(writing.get() - 1);
            });
        }
    }

    /// Whether what is kept isn't written down yet.
    pub fn is_writing(&self) -> bool {
        self.writing.get() > 0
    }

    /// Note that a send of the draft `id` of `account` may have gone through, for whenever
    /// it is opened from Drafts, or that it is a draft no longer.
    pub fn set_unconfirmed(&self, core: &Rc<Core>, account: &str, id: &str, unconfirmed: bool) {
        let entry = unconfirmed.then(|| json!({ "server": place(core), "unconfirmed": true }));
        self.keep(core, &unconfirmed_name(&place(core), account, id), entry);
    }

    pub fn is_unconfirmed(&self, core: &Core, account: &str, id: &str) -> bool {
        let name = unconfirmed_name(&place(core), account, id);
        self.all.borrow().contains_key(&name)
    }

    /// Keep `entry` until its account can be used, then open it (see
    /// `open_unsent`). Under a name of its own: what it was written in goes.
    pub fn wait(&self, core: &Rc<Core>, entry: Value) {
        let id = glib::uuid_string_random();
        self.waiting
            .borrow_mut()
            .insert(id.to_string(), entry.clone());
        self.keep(core, &id, Some(entry));
    }

    /// Read what the last run left, unless that is done.
    async fn read(&self, core: &Core) -> Result<(), String> {
        if self.read.get() {
            return Ok(());
        }
        let asked = json!({ "keys": [UNSENT] });
        let kept = core.call_here("app.prefsGet", asked).await?;
        if self.read.replace(true) {
            return Ok(());
        }
        let kept = kept["prefs"][UNSENT].as_object().cloned();
        let mut kept = kept.unwrap_or_default();
        let wanted: Vec<PathBuf> = kept.values().flat_map(files_of).collect();
        core.profile.clear_draft_files(self.started, &wanted);
        self.all
            .borrow_mut()
            .extend(kept.iter().map(|(id, entry)| (id.clone(), entry.clone())));
        // Those written with another server open wait for it.
        let here = place(core);
        kept.retain(|_, entry| entry["server"] == here && entry["draft"].is_object());
        self.waiting.borrow_mut().extend(kept);
        Ok(())
    }

    /// Write it down as it is now.
    pub async fn write(&self, core: &Core) {
        if let Err(err) = self.try_write(core).await {
            eprintln!("meron-gnome: cannot keep what isn't sent: {err}");
        }
    }

    pub async fn try_write(&self, core: &Core) -> Result<(), String> {
        // Else it would take the place of what the last run left.
        self.read(core).await?;
        let all = Value::Object(self.all.borrow().clone());
        // Numbered, so the core drops one overtaken by a later one.
        self.writes.set(self.writes.get() + 1);
        let params = json!({ "key": UNSENT, "value": all, "seq": self.writes.get() });
        core.call_here("app.prefsSet", params).await.map(|_| ())
    }

    /// Whether `id` stays for the next start, as the session ends.
    pub fn is_left(&self, id: &str) -> bool {
        self.closing.get() && self.all.borrow().contains_key(id)
    }

    /// Nothing is taken out any more, as its editors go with the session.
    pub fn hold(&self) {
        self.closing.set(true);
    }
}

impl Window {
    /// Open what the last run left unsaved, once its accounts are known, and
    /// again as they change: one may have to be signed in to first.
    pub async fn open_unsent(self: &Rc<Self>) {
        let unsent = &self.core.unsent;
        // What was written before it could be read isn't written down yet.
        let begun = !unsent.read.get() && !unsent.all.borrow().is_empty();
        if unsent.read(&self.core).await.is_err() {
            return;
        }
        if begun {
            unsent.write(&self.core).await;
        }
        let accounts = self.accounts.borrow().clone();
        // Also when they couldn't be read.
        if !accounts.iter().any(sendable) {
            return;
        }
        let (mut opened, mut missing) = (false, None);
        for (id, mut entry) in unsent.waiting.take() {
            let account = str_of(&entry["draft"], "account");
            // Nothing can be taken out of the Drafts of one that is gone.
            if let Some(left) = entry["left"].as_array_mut() {
                left.retain(|copy| accounts.iter().any(|a| a["id"] == copy["account"]));
            }
            match accounts.iter().find(|a| str_of(a, "id") == account) {
                Some(account) if !sendable(account) && account["id"] != "local" => {
                    unsent.waiting.borrow_mut().insert(id, entry);
                    continue;
                }
                Some(_) => {}
                // Removed: the text can still go out from another, but stays
                // here until the user says from which.
                None => {
                    entry["held"] = json!(true);
                    entry["copy"] = Value::Null;
                    for field in ["account", "from", "in_reply_to", "references"] {
                        entry["draft"][field] = json!("");
                    }
                }
            }
            if let Some(file) = files_of(&entry).into_iter().find(|file| !file.is_file()) {
                missing.get_or_insert(file.display().to_string());
                // Its copy in Drafts may still have the file: this becomes
                // another one.
                entry["copy"] = Value::Null;
            }
            let keeper = Keeper::again(&self.core, &id, &entry);
            let opening = Opening {
                keeper: Some(keeper.clone()),
                signed: true,
                addressed: true,
                formatted: false,
            };
            if self.compose_from(read_draft(&entry["draft"]), opening) {
                opened = true;
                // Now it may reach the server.
                keeper.changed();
            } else {
                unsent.waiting.borrow_mut().insert(id, entry);
            }
        }
        if let Some(file) = missing {
            self.say(&because(t("chat.filesNotAttached"), &file));
        } else if opened {
            self.say(t("mobile.status.restored"));
        }
    }
}

/// A backup without what isn't sent: it has every setting, and anyone can read
/// one made without a passphrase. An encrypted one is left whole. None if it is
/// no backup.
pub fn left_out(backup: &str) -> Option<String> {
    let mut read: Value = serde_json::from_str(backup).ok()?;
    let settings = read
        .pointer_mut("/data/settings")
        .and_then(Value::as_object_mut);
    match settings.and_then(|settings| settings.remove(UNSENT)) {
        Some(_) => serde_json::to_string_pretty(&read).ok(),
        None => Some(backup.to_string()),
    }
}

/// What the note about the draft with Message-ID `id` is kept as.
fn unconfirmed_name(place: &str, account: &str, id: &str) -> String {
    let id = id.trim().trim_start_matches('<').trim_end_matches('>');
    format!("unconfirmed {place} {account} {id}")
}

/// The files a kept message goes out with.
fn files_of(entry: &Value) -> Vec<PathBuf> {
    let files = entry["draft"]["attachments"].as_array();
    files
        .into_iter()
        .flatten()
        .map(|file| PathBuf::from(str_of(file, "path")))
        .collect()
}

/// Whose mail is open: a server's, or this computer's.
pub fn place(core: &Core) -> String {
    let server = core.server.as_ref();
    server.map_or_else(String::new, |server| server.profile.id.clone())
}

const GUARDS: [(&str, Guard); 5] = [
    ("nothing", Guard::Nothing),
    ("reply", Guard::Reply),
    ("forward", Guard::Forward),
    ("copied", Guard::Copied),
    ("draft", Guard::Draft),
];

pub fn write_draft(draft: &Draft) -> Value {
    let files: Vec<Value> = draft
        .attachments
        .iter()
        .map(|file| {
            json!({ "path": file.path, "name": file.name, "mime": file.mime, "size": file.size })
        })
        .collect();
    let rich = draft.rich.as_ref().map(|lines| {
        let line = |line: &Line| line.iter().map(write_run).collect::<Vec<Value>>();
        lines.iter().map(line).collect::<Vec<_>>()
    });
    let secrecy = &draft.secrecy;
    let guard = GUARDS.iter().find(|(_, guard)| *guard == secrecy.guard);
    json!({
        "account": draft.account,
        "from": draft.from,
        "to": draft.to,
        "cc": draft.cc,
        "bcc": draft.bcc,
        "reply_to": draft.reply_to,
        "subject": draft.subject,
        "body": draft.body,
        "in_reply_to": draft.in_reply_to,
        "references": draft.references,
        "answers": draft.answers,
        "attachments": files,
        "guard": guard.map(|(name, _)| name),
        "encrypt": secrecy.on,
        "plain": secrecy.user_off,
        "sign": secrecy.sign,
        "quote": draft.quote,
        "rich": rich,
        "extra": draft.extra,
    })
}

fn read_draft(kept: &Value) -> Draft {
    let files = kept["attachments"].as_array().into_iter().flatten();
    let rich = kept["rich"].as_array().map(|lines| {
        let line = |line: &Value| {
            line.as_array()
                .into_iter()
                .flatten()
                .map(read_run)
                .collect()
        };
        lines.iter().map(line).collect()
    });
    let guard = str_of(kept, "guard");
    let (mut reply_to, mut extra) = (str_of(kept, "reply_to"), kept["extra"].clone());
    // Where earlier versions kept it.
    if let Some(old) = extra
        .as_object_mut()
        .and_then(|extra| extra.remove("reply_to"))
        && reply_to.is_empty()
    {
        reply_to = old.as_str().unwrap_or_default().to_string();
    }
    Draft {
        account: str_of(kept, "account"),
        from: str_of(kept, "from"),
        to: str_of(kept, "to"),
        cc: str_of(kept, "cc"),
        bcc: str_of(kept, "bcc"),
        reply_to,
        subject: str_of(kept, "subject"),
        body: str_of(kept, "body"),
        in_reply_to: str_of(kept, "in_reply_to"),
        references: str_of(kept, "references"),
        answers: kept["answers"] == true,
        // One moved since, or only a copy made for the editor, is gone.
        attachments: files
            .map(|file| Attached {
                path: str_of(file, "path"),
                name: str_of(file, "name"),
                mime: str_of(file, "mime"),
                size: file["size"].as_u64().unwrap_or(0),
            })
            .filter(|file| cfg!(test) || std::path::Path::new(&file.path).is_file())
            .collect(),
        secrecy: Secrecy {
            guard: GUARDS
                .iter()
                .find(|(name, _)| *name == guard)
                .map_or(Guard::Nothing, |(_, guard)| *guard),
            on: kept["encrypt"] == true,
            user_off: kept["plain"] == true,
            sign: kept["sign"].as_bool(),
        },
        quote: str_of(kept, "quote"),
        rich,
        extra,
    }
}

fn write_run(run: &Run) -> Value {
    let marks = &run.marks;
    json!({
        "text": run.text,
        "bold": marks.bold,
        "italic": marks.italic,
        "underline": marks.underline,
        "strike": marks.strike,
        "heading": marks.heading,
        "link": marks.link,
    })
}

fn read_run(kept: &Value) -> Run {
    Run {
        text: str_of(kept, "text"),
        marks: Marks {
            bold: kept["bold"] == true,
            italic: kept["italic"] == true,
            underline: kept["underline"] == true,
            strike: kept["strike"] == true,
            heading: kept["heading"] == true,
            link: kept["link"].as_str().map(str::to_string),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_readable_backup_has_none_of_it() {
        let backup = |settings: Value| {
            json!({ "encrypted": false, "data": { "settings": settings } }).to_string()
        };
        let left = left_out(&backup(
            json!({ UNSENT: { "a": "secret" }, "theme": "dark" }),
        ));
        let left = left.unwrap();
        assert!(!left.contains("secret") && left.contains("dark"));
        let without = backup(json!({ "theme": "dark" }));
        assert_eq!(left_out(&without), Some(without));
        let sealed = json!({ "encrypted": true, "ciphertext": "x" }).to_string();
        assert_eq!(left_out(&sealed), Some(sealed));
        assert_eq!(left_out(""), None);
    }

    #[test]
    fn a_message_comes_back_as_it_was_written() {
        let run = |text: &str, bold, link: Option<&str>| Run {
            text: text.to_string(),
            marks: Marks {
                bold,
                link: link.map(str::to_string),
                ..Marks::default()
            },
        };
        let draft = Draft {
            account: "ann@x.com".into(),
            from: "alias@x.com".into(),
            to: "Bob <bob@x.com>".into(),
            cc: "c@x.com".into(),
            bcc: "d@x.com".into(),
            reply_to: "e@x.com".into(),
            subject: "Lunch".into(),
            body: "Hi\n\nthere".into(),
            in_reply_to: "<1@x.com>".into(),
            references: "<0@x.com> <1@x.com>".into(),
            answers: true,
            attachments: vec![Attached {
                path: "/tmp/a.txt".into(),
                name: "a.txt".into(),
                mime: "text/plain".into(),
                size: 3,
            }],
            quote: "> old".into(),
            rich: Some(vec![
                vec![run("Hi", true, None)],
                vec![],
                vec![run("there", false, Some("https://x.com"))],
            ]),
            extra: json!({ "forwards": "2@x.com" }),
            ..Draft::default()
        };
        for (_, guard) in GUARDS {
            let secrecy = Secrecy {
                guard,
                on: true,
                user_off: false,
                sign: Some(false),
            };
            let draft = Draft {
                secrecy,
                ..draft.clone()
            };
            assert_eq!(read_draft(&write_draft(&draft)), draft);
        }
        let plain = Draft::default();
        assert_eq!(read_draft(&write_draft(&plain)), plain);
        let old = read_draft(&json!({ "extra": { "reply_to": "e@x.com", "forwards": "1" } }));
        assert_eq!(old.reply_to, "e@x.com");
        assert_eq!(old.extra, json!({ "forwards": "1" }));
    }
}
