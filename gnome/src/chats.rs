//! Chats on other services (Telegram, Signal, Matrix), beside the mail: the
//! accounts and their chats as the core has them, and what is done with them.
//! The list is in chat_list.rs, an open chat in chat_pane.rs.

use super::chat_list::ListView;
use super::chat_pane::Pane;
use super::recorder::Voice;
use super::{Window, ask, notifies_by_freedesktop, str_of};
use crate::attachments::Attached;
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How long somebody counts as typing after the service last said so.
const TYPING: Duration = Duration::from_secs(6);

/// How long changes are gathered before the lists are read again: a first sync
/// changes something all the while.
const GATHER: Duration = Duration::from_millis(100);

/// How large pictures of people and chats are kept, in pixels: twice the
/// largest avatar, for scaled displays.
const AVATAR: i32 = 144;

/// The action a chat's notification opens it with.
pub const SHOW_CHAT: &str = "show-chat";

/// A chat by its account and its ID there.
pub type ChatKey = (String, i64);

pub fn key_of(chat: &Value) -> ChatKey {
    let id = chat["id"].as_i64().unwrap_or_default();
    (str_of(chat, "account_id"), id)
}

/// A service by its own name.
pub fn service_name(service: &str) -> &str {
    match service {
        "telegram" => "Telegram",
        "signal" => "Signal",
        "matrix" => "Matrix",
        other => other,
    }
}

pub fn or_unknown(name: &str) -> String {
    match name.trim() {
        "" => "Unknown".to_string(),
        name => name.to_string(),
    }
}

/// What a chat is called: the one with oneself as its service calls it.
pub fn title_of(service: &str, title: &str, to_self: bool) -> String {
    match service {
        "signal" if to_self => "Note to Self".to_string(),
        "telegram" if to_self => "Saved Messages".to_string(),
        _ => or_unknown(title),
    }
}

/// Whether `actor` is a person. On Telegram, groups and channels write as well.
pub fn can_write_to(service: &str, actor: &str) -> bool {
    !actor.is_empty() && (service != "telegram" || actor.starts_with(['u', '@']))
}

/// What an attachment, or a message that can't be shown, is; empty if there is
/// no better word than that.
pub fn kind_text(kind: &str) -> &'static str {
    match kind {
        "photo" => "Photo",
        "video" => "Video",
        "audio" => "Audio",
        "voice" => "Voice message",
        "sticker" => "Sticker",
        "animation" => "GIF",
        "file" => "File",
        "poll" => "Poll",
        "contact" => "Contact",
        "location" => "Location",
        "view_once" => "View-once message",
        "expired" => "Expired attachment",
        _ => "",
    }
}

/// What happened in a chat, by whom.
pub fn notice_text(notice: &Value, sender: &str) -> String {
    let (kind, detail) = (str_of(notice, "kind"), str_of(notice, "detail"));
    if kind == "custom" && !detail.is_empty() {
        return detail;
    }
    let name = or_unknown(sender);
    let names: Vec<String> = notice["names"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|name| or_unknown(name.as_str().unwrap_or_default()))
        .collect();
    // Joining and leaving may be the sender's own doing.
    let people = if names.is_empty() {
        name.clone()
    } else {
        names.join(", ")
    };
    match kind.as_str() {
        "created" => format!("{name} created the chat"),
        "renamed" => format!("{name} changed the name to “{detail}”"),
        "photo_changed" | "photo_removed" => format!("{name} changed the photo"),
        "joined" => format!("{people} joined"),
        "left" => format!("{people} left"),
        "pinned" => format!("{name} pinned a message"),
        "call" => "Call".to_string(),
        "timer" => format!("{name} changed the disappearing messages timer"),
        "identity_changed" => format!("The safety number with {name} changed"),
        _ => "The chat was changed".to_string(),
    }
}

/// Whether it is up to the user to let a chat in: an invitation, or a stranger
/// who wrote first.
pub fn is_waiting(chat: &Value) -> bool {
    chat["invited"] == true || chat["request"] == true
}

/// What a chat adds to its account's badge, where an invitation counts as one.
pub fn news_in(chat: &Value) -> u64 {
    let count = |key: &str| chat[key].as_u64().unwrap_or_default();
    if chat["invited"] == true {
        1
    } else if chat["muted"] == true {
        0
    } else if chat["mentions_only"] == true {
        count("unread").min(count("unread_mentions"))
    } else {
        count("unread")
    }
}

/// Whether a chat has members to list: those of a channel only its admins see.
pub fn has_members(chat: &Value) -> bool {
    chat["kind"] == "group" && chat["joined"] == true && chat["invited"] != true
}

/// Whether having an account's device verified is still to be done.
pub fn can_compare(account: &Value) -> bool {
    matches!(account["trust"].as_str(), Some("unverified" | "asked"))
}

/// What a message says, without what its spoilers hide.
pub fn masked_text(message: &Value) -> String {
    let runs = message["runs"].as_array().into_iter().flatten();
    runs.map(|run| {
        let text = str_of(run, "text");
        if has_style(run, "spoiler") {
            text.chars()
                .map(|c| if c.is_whitespace() { c } else { '▒' })
                .collect()
        } else {
            text
        }
    })
    .collect()
}

pub fn message_text(message: &Value) -> String {
    let runs = message["runs"].as_array().into_iter().flatten();
    runs.map(|run| str_of(run, "text")).collect()
}

pub fn has_style(run: &Value, style: &str) -> bool {
    run["styles"]
        .as_array()
        .is_some_and(|styles| styles.iter().any(|one| one == style))
}

/// A chat's newest message in a line.
pub fn preview_text(chat: &Value) -> String {
    if chat["invited"] == true {
        return format!("Invited by {}", or_unknown(&str_of(chat, "invited_by")));
    }
    if chat["request"] == true {
        return "Message request".to_string();
    }
    let last = &chat["last_message"];
    let words = match str_of(last, "text") {
        text if text.is_empty() => kind_text(&str_of(last, "kind")).to_string(),
        text => text.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    let who = if last["outgoing"] == true {
        "You".to_string()
    } else if chat["kind"] == "group" {
        str_of(last, "sender_name")
    } else {
        String::new()
    };
    if who.is_empty() || words.is_empty() {
        words
    } else {
        format!("{who}: {words}")
    }
}

/// The title and the text of the notification for a `chat.arrived` event.
fn notification(detail: &Value) -> (String, String) {
    // GLib takes no NUL inside a string, and a message may carry one.
    let text = |key: &str| str_of(detail, key).replace('\0', "").trim().to_string();
    let either = |one: String, other: &str| {
        if one.is_empty() {
            other.to_string()
        } else {
            one
        }
    };
    let kind = either(kind_text(&text("kind")).to_string(), "New message");
    let mut body = either(text("text"), &kind);
    let sender = text("sender");
    if !sender.is_empty() {
        body = format!("{sender}: {body}");
    }
    let mut title = either(text("title"), "New message");
    let count = detail["count"].as_u64().unwrap_or_default();
    if count > 1 {
        title = format!("{title} ({count})");
    }
    (title, body)
}

fn notification_id((account, chat): &ChatKey) -> String {
    format!("chat-{account}#{chat}")
}

/// What is being written in a chat, for when it is opened again. The core
/// keeps it too, but for the files.
#[derive(Clone, Default)]
pub struct Unsent {
    pub text: String,
    /// Whom the names in it mean: each as written, and the person's ID.
    pub mentions: Vec<(String, String)>,
    /// The message it answers.
    pub reply_to: Value,
    pub files: Vec<Attached>,
    /// The message being changed, if one is.
    pub change: Option<Change>,
}

/// A change to a message sent before, half written.
#[derive(Clone)]
pub struct Change {
    pub message: Value,
    pub text: String,
    /// Whom the names put in meanwhile mean.
    pub mentions: Vec<(String, String)>,
}

pub struct Chats {
    pub view: ListView,
    /// The services an account can be added on.
    pub services: RefCell<Vec<String>>,
    pub accounts: RefCell<Vec<Value>>,
    /// Every account's chats, once read; and the archived ones, while they
    /// are what is listed.
    pub list: RefCell<Option<Vec<Value>>>,
    pub archived: RefCell<Option<Vec<Value>>>,
    /// Spaces, and the like.
    pub folders: RefCell<Vec<Value>>,
    pub load_error: RefCell<String>,
    /// The account whose chats are listed, or empty for all of them.
    pub account: RefCell<String>,
    /// Who is typing in each chat, and what will forget it.
    typing: RefCell<HashMap<ChatKey, (String, glib::SourceId)>>,
    pub unsent: RefCell<HashMap<String, Unsent>>,
    /// The chats, as drafts are named, whose message is on its way out: one can
    /// be left and opened again meanwhile.
    pub sending: RefCell<HashSet<String>>,
    /// Whether quitting no longer waits for them.
    pub given_up: Cell<bool>,
    /// Counts the messages that couldn't be sent.
    pub unsendable: Cell<u64>,
    /// Drafts the core doesn't have yet, and whether it is being given one.
    pub unsaved: RefCell<Vec<String>>,
    pub saving: Cell<bool>,
    /// The message each notification on screen is of.
    shown: RefCell<HashMap<ChatKey, i64>>,
    panes: RefCell<Vec<Weak<Pane>>>,
    reading: Cell<bool>,
    again: Cell<bool>,
    /// Whether there were accounts when they were last shown.
    had_accounts: Cell<bool>,
    /// What the strip was last drawn from, of the chats.
    drawn_strip: RefCell<String>,
    /// The pictures of people and chats, by the core's keys for them.
    avatars: Rc<RefCell<HashMap<String, gtk::gdk::Texture>>>,
    /// Counts the times something changed in any chat.
    pub changes: Cell<u64>,
    /// The recordings among the files to send, by path: a file alone doesn't
    /// tell a voice message from music.
    pub voices: RefCell<HashMap<String, Voice>>,
    /// Told as the accounts are read again, while Preferences shows them.
    pub settings: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Chats {
    pub fn new() -> Chats {
        Chats {
            view: ListView::new(),
            services: RefCell::default(),
            accounts: RefCell::default(),
            list: RefCell::default(),
            archived: RefCell::default(),
            folders: RefCell::default(),
            load_error: RefCell::default(),
            account: RefCell::default(),
            typing: RefCell::default(),
            unsent: RefCell::default(),
            sending: RefCell::default(),
            given_up: Cell::new(false),
            unsendable: Cell::new(0),
            unsaved: RefCell::default(),
            saving: Cell::new(false),
            shown: RefCell::default(),
            panes: RefCell::default(),
            reading: Cell::new(false),
            again: Cell::new(false),
            had_accounts: Cell::new(false),
            drawn_strip: RefCell::default(),
            avatars: Rc::default(),
            changes: Cell::new(0),
            voices: RefCell::default(),
            settings: RefCell::default(),
        }
    }

    pub fn account(&self, id: &str) -> Option<Value> {
        let accounts = self.accounts.borrow();
        accounts
            .iter()
            .find(|account| str_of(account, "id") == id)
            .cloned()
    }

    pub fn service(&self, id: &str) -> String {
        self.account(id)
            .map(|account| str_of(&account, "service"))
            .unwrap_or_default()
    }

    /// Whether the user has disconnected an account: it can only be read.
    pub fn is_paused(&self, id: &str) -> bool {
        self.account(id)
            .is_some_and(|account| account["paused"] == true)
    }

    /// The one account whose chats are listed, or None for several.
    pub fn listed_account(&self) -> Option<Value> {
        let accounts = self.accounts.borrow();
        if let [only] = accounts.as_slice() {
            return Some(only.clone());
        }
        let id = self.account.borrow();
        accounts
            .iter()
            .find(|account| str_of(account, "id") == *id)
            .cloned()
    }

    /// A chat as the lists last had it.
    pub fn chat(&self, key: &ChatKey) -> Option<Value> {
        let (list, archived) = (self.list.borrow(), self.archived.borrow());
        list.iter()
            .chain(archived.iter())
            .flatten()
            .find(|chat| key_of(chat) == *key)
            .cloned()
    }

    pub fn title(&self, chat: &Value) -> String {
        title_of(
            &self.service(&str_of(chat, "account_id")),
            &str_of(chat, "title"),
            chat["to_self"] == true,
        )
    }

    /// Whether the core is still being given a draft or a message.
    pub fn is_busy(&self) -> bool {
        self.saving.get() || !(self.given_up.get() || self.sending.borrow().is_empty())
    }

    /// Who types in a chat, empty where the service doesn't say.
    pub fn typing_in(&self, key: &ChatKey) -> Option<String> {
        self.typing.borrow().get(key).map(|(name, _)| name.clone())
    }

    fn stop_typing(&self, key: &ChatKey) {
        if let Some((_, timer)) = self.typing.borrow_mut().remove(key) {
            timer.remove();
        }
    }

    pub fn follow(&self, pane: &Rc<Pane>) {
        self.panes.borrow_mut().push(Rc::downgrade(pane));
    }

    /// The chats that are open, here or in tabs.
    pub fn open_panes(&self) -> Vec<Rc<Pane>> {
        let mut panes = self.panes.borrow_mut();
        panes.retain(|pane| pane.upgrade().is_some());
        panes.iter().filter_map(Weak::upgrade).collect()
    }

    pub fn unread(&self) -> u64 {
        let accounts = self.accounts.borrow();
        accounts
            .iter()
            .filter_map(|account| account["unread"].as_u64())
            .sum()
    }
}

impl Window {
    pub fn on_chats(&self) -> bool {
        self.views.visible_child_name().as_deref() == Some("chats")
    }

    /// An avatar with the picture the core keeps under `key`, or initials,
    /// also until it is read for the first time.
    pub fn chat_avatar(&self, name: &str, key: &str, size: i32) -> adw::Avatar {
        let avatar = adw::Avatar::new(size, Some(name), true);
        self.show_chat_picture(&avatar, key);
        avatar
    }

    /// Give an avatar the picture under `key`, once it is read.
    pub fn show_chat_picture(&self, avatar: &adw::Avatar, key: &str) {
        // Another may be asked for before this one is read.
        avatar.set_widget_name(key);
        if let Some(known) = self.chats.avatars.borrow().get(key) {
            return avatar.set_custom_image(Some(known));
        }
        if key.is_empty() {
            avatar.set_custom_image(None::<&gtk::gdk::Texture>);
        }
        if self.core.media_file(key).is_some() {
            let core = self.core.clone();
            let (known, shown) = (self.chats.avatars.clone(), avatar.downgrade());
            let key = key.to_string();
            glib::spawn_future_local(async move {
                let Some(file) = core.fetch_picture(&key).await else {
                    return;
                };
                let read = gio::spawn_blocking(move || crate::details::thumbnail(&file, AVATAR));
                let Some(picture) = read.await.ok().flatten() else {
                    return;
                };
                if let Some(shown) = shown.upgrade().filter(|shown| shown.widget_name() == key) {
                    shown.set_custom_image(Some(&picture));
                }
                known.borrow_mut().insert(key, picture);
            });
        }
    }

    // feature: chat.list
    /// Read the accounts and their chats again, and show them. One reading at
    /// a time: all who ask during one share the next.
    pub fn load_chats(self: &Rc<Self>) {
        let chats = &self.chats;
        chats.again.set(true);
        if chats.reading.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            while w.chats.again.replace(false) {
                w.read_chats().await;
                w.show_chats();
                glib::timeout_future(GATHER).await;
            }
            w.chats.reading.set(false);
        });
    }

    /// The same, for who goes on once they are read.
    pub async fn reload_chats(self: &Rc<Self>) {
        self.read_chats().await;
        self.show_chats();
    }

    async fn read_chats(self: &Rc<Self>) {
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let chats = &self.chats;
        if let Ok(result) = self.core.call("chat.accounts", json!({})).await {
            let paused: Vec<String> = chats
                .accounts
                .borrow()
                .iter()
                .filter(|account| account["paused"] == true)
                .map(|account| str_of(account, "id"))
                .collect();
            chats.accounts.replace(list(&result["accounts"]));
            let names = result["services"].as_array().into_iter().flatten();
            chats.services.replace(
                names
                    .filter_map(|name| name.as_str().map(str::to_string))
                    .collect(),
            );
            // Go on where pausing an account left off.
            for pane in chats.open_panes() {
                let account = &pane.key.0;
                if paused.contains(account) && !chats.is_paused(account) {
                    pane.resumed();
                }
            }
        }
        if chats.accounts.borrow().is_empty() {
            chats.list.replace(Some(Vec::new()));
            chats.folders.take();
            return;
        }
        match self.core.call("chat.list", json!({})).await {
            Ok(result) => {
                chats.list.replace(Some(list(&result["chats"])));
                chats.folders.replace(list(&result["folders"]));
                chats.load_error.take();
            }
            Err(err) => drop(chats.load_error.replace(err)),
        }
        if chats.view.archived.get() {
            let read = self.core.call("chat.list", json!({ "archived": true }));
            if let Ok(result) = read.await {
                chats.archived.replace(Some(list(&result["chats"])));
            }
        }
    }

    fn show_chats(self: &Rc<Self>) {
        // Drawn anew under the pointer, a button in it would miss its click.
        let strip = self.chats_in_strip();
        if *self.chats.drawn_strip.borrow() != strip {
            self.chats.drawn_strip.replace(strip);
            self.redraw_strip();
        }
        self.draw_chat_list();
        self.show_chats_elsewhere();
        for pane in self.chats.open_panes() {
            pane.chat_changed();
        }
        let settings = self.chats.settings.borrow().clone();
        if let Some(settings) = settings {
            settings();
        }
        // Signed out of the last one. Until the core has started them, it says
        // there are none.
        let none = self.chats.accounts.borrow().is_empty();
        if self.chats.had_accounts.replace(!none) && none {
            if self.on_chats() {
                self.show_board(false);
            } else if *self.before_calendar.borrow() == "chats" {
                self.before_calendar.replace("mail".to_string());
            }
        }
    }

    /// What the strip shows of the chats.
    fn chats_in_strip(&self) -> String {
        let accounts = json!(*self.chats.accounts.borrow());
        let views = self.prefs.views();
        let views = views.iter().map(|view| {
            let sources = self.view_chats(&str_of(view, "id"));
            Window::news_among(&self.chats_of(&sources))
        });
        let views: Vec<u64> = views.collect();
        let boards = self.board.boards.borrow();
        let boards: Vec<u64> = boards.iter().map(|one| self.board_chat_news(one)).collect();
        format!("{accounts}{views:?}{boards:?}")
    }

    /// Something happened in a chat, or in all of an account's when it names
    /// none.
    pub fn chat_changed(self: &Rc<Self>, detail: &Value) {
        let chats = &self.chats;
        chats.changes.set(chats.changes.get() + 1);
        let account = str_of(detail, "account_id");
        let ids: Vec<i64> = detail["chat_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        for id in &ids {
            // What was being typed has likely arrived.
            chats.stop_typing(&(account.clone(), *id));
        }
        for pane in chats.open_panes() {
            let (of, id) = &pane.key;
            if (account.is_empty() || *of == account) && (ids.is_empty() || ids.contains(id)) {
                pane.refresh();
            }
        }
        self.load_chats();
    }

    pub fn chat_typing(self: &Rc<Self>, detail: &Value) {
        let key = (
            str_of(detail, "account_id"),
            detail["chat_id"].as_i64().unwrap_or_default(),
        );
        self.chats.stop_typing(&key);
        let (w, over) = (Rc::downgrade(self), key.clone());
        let timer = glib::timeout_add_local_once(TYPING, move || {
            if let Some(w) = w.upgrade() {
                // Fired, so there is nothing left to remove.
                w.chats.typing.borrow_mut().remove(&over);
                w.typing_changed(&over);
            }
        });
        let told = (str_of(detail, "name"), timer);
        self.chats.typing.borrow_mut().insert(key.clone(), told);
        self.typing_changed(&key);
    }

    fn typing_changed(self: &Rc<Self>, key: &ChatKey) {
        self.draw_chat_list();
        for pane in self.chats.open_panes() {
            if pane.key == *key {
                pane.show_state();
            }
        }
    }

    pub fn chat_refused(&self, detail: &Value) {
        let (text, reason) = (str_of(detail, "text"), str_of(detail, "reason"));
        self.say(&if text.is_empty() {
            format!("That wasn’t accepted: {reason}")
        } else {
            format!("The message stays as it was: {reason}. Your edit was: {text}")
        });
    }

    /// New messages, told as a notification that takes the place of the chat's
    /// last one. Not while the chat is being read.
    pub fn chat_arrived(&self, detail: &Value) {
        let key = (
            str_of(detail, "account_id"),
            detail["chat_id"].as_i64().unwrap_or_default(),
        );
        let is_read = || {
            let panes = self.chats.open_panes();
            // A thread isn't all there is to read.
            let mut whole = panes.iter().filter(|pane| pane.thread.is_empty());
            whole.any(|pane| pane.key == key && pane.is_seen())
        };
        if detail["quiet"] == true || is_read() {
            return;
        }
        let Some(app) = self.window.application() else {
            return;
        };
        let (title, body) = notification(detail);
        let notification = gio::Notification::new(&title);
        // The freedesktop service may read the body as markup.
        let body = if notifies_by_freedesktop() {
            glib::markup_escape_text(&body).to_string()
        } else {
            body
        };
        notification.set_body(Some(&body));
        notification.set_icon(&gio::ThemedIcon::new(super::ICON_NAME));
        let target = json!([key.0, key.1]).to_string().to_variant();
        notification
            .set_default_action_and_target_value(&format!("app.{SHOW_CHAT}"), Some(&target));
        app.send_notification(Some(&notification_id(&key)), &notification);
        let message = detail["message_id"].as_i64().unwrap_or_default();
        self.chats.shown.borrow_mut().insert(key, message);
    }

    /// Messages were read, perhaps elsewhere, or their account is gone: take
    /// back what was said of them.
    pub fn chat_settled(&self, detail: &Value) {
        let account = str_of(detail, "account_id");
        let chat = detail["chat_id"].as_i64().unwrap_or_default();
        let left = detail["left"].as_array().cloned().unwrap_or_default();
        let gone: Vec<ChatKey> = self
            .chats
            .shown
            .borrow()
            .iter()
            .filter(|((of, id), message)| {
                *of == account && (chat == 0 || (*id == chat && !left.contains(&json!(message))))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in gone {
            self.chats.shown.borrow_mut().remove(&key);
            if let Some(app) = self.window.application() {
                app.withdraw_notification(&notification_id(&key));
            }
        }
    }

    /// Open the chat a notification was of.
    pub fn show_notified_chat(self: &Rc<Self>, target: &str) {
        self.window.present();
        let target: Value = serde_json::from_str(target).unwrap_or_default();
        let key = (
            target[0].as_str().unwrap_or_default().to_string(),
            target[1].as_i64().unwrap_or_default(),
        );
        // Among all chats it is there too.
        let account = if self.on_chats() && self.chats.account.borrow().is_empty() {
            String::new()
        } else {
            key.0.clone()
        };
        self.show_chats_of(&account);
        self.open_chat(&key, 0);
    }

    /// Do something with a chat or a message, and show the outcome at once.
    /// Whether it was accepted.
    pub async fn chat_command(self: &Rc<Self>, command: &str, params: Value) -> bool {
        let account = str_of(&params, "account_id");
        if let Err(err) = self.core.call(command, params).await {
            self.say(&err);
            return false;
        }
        for pane in self.chats.open_panes() {
            if pane.key.0 == account {
                pane.refresh();
            }
        }
        true
    }

    /// Change where a chat is listed, or whether it is announced.
    pub fn set_chat(self: &Rc<Self>, chat: &Value, change: &str, on: bool) {
        let (account, id) = key_of(chat);
        let mut params = json!({ "account_id": account, "chat_id": id });
        params[change] = json!(on);
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.chat_command("chat.set", params).await;
            w.load_chats();
        });
    }

    /// What can be done with a chat, from its row or its header.
    pub fn chat_choices(self: &Rc<Self>, chat: &Value) -> Vec<ask::Choice<'static>> {
        let key = key_of(chat);
        let mut choices: Vec<ask::Choice> = Vec::new();
        let account = self.chats.account(&key.0).unwrap_or_default();
        // Who left hears no more of it.
        if chat["invited"] == true || chat["joined"] != true {
            return choices;
        }
        let run = |run: fn(&Rc<Window>, &Value)| -> Rc<dyn Fn()> {
            let (w, chat) = (Rc::downgrade(self), chat.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &chat);
                }
            })
        };
        let turn = |name: &'static str| -> Rc<dyn Fn()> {
            let (w, chat) = (Rc::downgrade(self), chat.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    w.set_chat(&chat, name, chat[name] != true);
                }
            })
        };
        let either = |key: &str, on: &'static str, off: &'static str| {
            if chat[key] == true { on } else { off }
        };
        if has_members(chat) && account["paused"] != true {
            choices.push(("Members", run(Window::show_members)));
        }
        // feature: chat.organize
        if account["can_mute"] == true {
            choices.push((either("muted", "Unmute", "Mute"), turn("muted")));
        }
        if account["can_pin"] == true {
            choices.push((either("pinned", "Unpin", "Pin"), turn("pinned")));
        }
        if account["can_archive"] == true {
            let name = either("archived", "Move Out of Archive", "Archive");
            choices.push((name, turn("archived")));
        }
        let can_leave = if chat["kind"] == "direct" {
            "can_leave_direct"
        } else {
            "can_leave"
        };
        if account[can_leave] == true {
            choices.push(("Leave…", run(Window::leave_chat)));
        }
        choices
    }

    fn leave_chat(self: &Rc<Self>, chat: &Value) {
        let (w, chat) = (self.clone(), chat.clone());
        glib::spawn_future_local(async move {
            let key = key_of(&chat);
            let title = format!("Leave “{}”?", w.chats.title(&chat));
            let body = "You will no longer get its messages, and may need an invitation to \
                        come back.";
            if !ask::confirm(&w.front(), &title, body, "Leave", true).await {
                return;
            }
            let params = json!({ "account_id": key.0, "chat_id": key.1 });
            if w.chat_command("chat.leave", params).await {
                w.close_chat(&key);
                w.close_chat_tabs(&key.0, Some(key.1));
                w.load_chats();
            }
        });
    }

    /// Join a chat this account was invited to or take up one a stranger
    /// began, or turn it down.
    pub async fn answer_chat(self: &Rc<Self>, chat: &Value, accept: bool, block: bool) {
        let key = key_of(chat);
        let name = self.chats.title(chat);
        if chat["request"] == true && !accept {
            let group = chat["kind"] != "direct";
            let (title, body, action) = if block {
                (
                    format!("Block “{name}”?"),
                    "The chat is deleted too. You can only unblock them on your phone.",
                    "Block",
                )
            } else if group {
                (
                    format!("Leave “{name}”?"),
                    "The chat is deleted too.",
                    "Leave",
                )
            } else {
                (
                    format!("Delete the Chat with “{name}”?"),
                    "They can still write to you again.",
                    "Delete",
                )
            };
            if !ask::confirm(&self.front(), &title, body, action, true).await {
                return;
            }
        }
        let params = json!({
            "account_id": key.0, "chat_id": key.1, "accept": accept, "block": block,
        });
        if !self.chat_command("chat.answerInvitation", params).await {
            return;
        }
        self.reload_chats().await;
        // A space is no chat once joined.
        if !accept || self.chats.chat(&key).is_none() {
            self.close_chat(&key);
            self.close_chat_tabs(&key.0, Some(key.1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_muted_chat_adds_nothing_to_the_badge() {
        let chat = json!({ "unread": 5, "unread_mentions": 2 });
        assert_eq!(news_in(&chat), 5);
        let with = |key: &str| {
            let mut chat = chat.clone();
            chat[key] = json!(true);
            news_in(&chat)
        };
        assert_eq!(with("muted"), 0);
        assert_eq!(with("mentions_only"), 2);
        assert_eq!(with("invited"), 1);
    }

    #[test]
    fn a_chat_is_previewed_by_its_last_message() {
        let mut chat = json!({
            "kind": "group",
            "last_message": { "text": "See\nyou", "sender_name": "Ben", "outgoing": false },
        });
        assert_eq!(preview_text(&chat), "Ben: See you");
        chat["kind"] = json!("direct");
        assert_eq!(preview_text(&chat), "See you");
        chat["last_message"] = json!({ "text": "", "kind": "voice", "outgoing": true });
        assert_eq!(preview_text(&chat), "You: Voice message");
        chat["last_message"] = Value::Null;
        assert_eq!(preview_text(&chat), "");
        chat["invited"] = json!(true);
        assert_eq!(preview_text(&chat), "Invited by Unknown");
    }

    #[test]
    fn a_spoiler_is_never_shown_outside_its_message() {
        let message = json!({ "runs": [
            { "text": "It is ", "styles": [] },
            { "text": "42 now", "styles": ["spoiler"] },
        ]});
        assert_eq!(masked_text(&message), "It is ▒▒ ▒▒▒");
        assert_eq!(message_text(&message), "It is 42 now");
    }

    #[test]
    fn a_notification_says_who_wrote_and_how_much_is_new() {
        let one = json!({ "title": "Club", "sender": "Ben", "text": "Hi\u{0}", "count": 1 });
        assert_eq!(notification(&one), ("Club".into(), "Ben: Hi".into()));
        let more = json!({ "title": "Club", "kind": "photo", "count": 3 });
        assert_eq!(notification(&more), ("Club (3)".into(), "Photo".into()));
        let bare = json!({});
        assert_eq!(
            notification(&bare),
            ("New message".into(), "New message".into())
        );
    }

    #[test]
    fn a_notice_names_who_it_was() {
        let joined = json!({ "kind": "joined", "names": ["Cy", ""] });
        assert_eq!(notice_text(&joined, "Ben"), "Cy, Unknown joined");
        let left = json!({ "kind": "left", "names": [] });
        assert_eq!(notice_text(&left, "Ben"), "Ben left");
        let own = json!({ "kind": "custom", "detail": "Something else" });
        assert_eq!(notice_text(&own, ""), "Something else");
    }

    #[test]
    fn only_people_can_be_written_to() {
        assert!(can_write_to("telegram", "u12") && can_write_to("telegram", "@ada"));
        assert!(!can_write_to("telegram", "c12") && !can_write_to("matrix", ""));
        assert!(can_write_to("matrix", "!any"));
        assert_eq!(title_of("signal", "Me", true), "Note to Self");
        assert_eq!(title_of("matrix", "Me", true), "Me");
    }
}
