//! Quick replies on their way out. Each leaves its box as it is sent and
//! shows in its conversation at once, as in Meron: with a spinner until the
//! server took it, or with why it didn't go and what to do about it. One that
//! failed is kept as a draft meanwhile, like anything else being written.

use super::attachments::Attachments;
use super::compose::{Draft, Opening};
use super::drafts::{Keeper, Saved, Writing, same_id};
use super::i18n::{because, plain, t};
use super::lock::{Lock, Route};
use super::reader::{MailThread, is_draft};
use super::refresh::{CAME_MEANWHILE, is_coming};
use super::{Window, fold, label, str_of};
use adw::prelude::*;
use chrono::Local;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

/// A reply not known to be sent yet.
pub struct Reply {
    ids: MailThread,
    draft: RefCell<Draft>,
    keeper: Rc<Keeper>,
    /// As the conversation shows it.
    shown: RefCell<Value>,
    /// What its conversation showed as it went out: none of it is its copy.
    known: RefCell<HashSet<String>>,
    /// On its way; else it failed.
    going: Cell<bool>,
    /// To go again, but still being looked at: nothing was sent yet.
    checking: Cell<bool>,
    /// Its copy is in Sent, whatever the send comes to.
    found: Cell<bool>,
    /// Why it failed.
    error: RefCell<String>,
}

impl Reply {
    fn id(&self) -> String {
        str_of(&self.shown.borrow(), "id")
    }
}

/// What an open conversation is told of a reply in it.
pub enum Change {
    /// It goes out: shown last, in the place of the draft with this ID.
    Goes(Value, String),
    /// It didn't go out: shown, if it isn't any more.
    Failed(Value),
    /// It went to the editor, or was thrown away.
    Gone(String),
    /// It was sent: as it is now.
    Sent(Value),
}

pub type View = Rc<dyn Fn(&Change)>;

type Messages = RefCell<Vec<Value>>;

/// An open conversation, what tells it, and what it shows.
type Watching = (MailThread, Weak<dyn Fn(&Change)>, Weak<Messages>);

#[derive(Default)]
pub struct Replies {
    all: RefCell<Vec<Rc<Reply>>>,
    /// The open conversations.
    views: RefCell<Vec<Watching>>,
    /// Where bubbles say how far their reply is, by its id.
    lines: RefCell<Vec<(String, glib::WeakRef<gtk::Box>)>>,
}

impl Replies {
    /// Tell `view`, which shows `messages`, of the replies in `ids`, for as long
    /// as its owner keeps it.
    pub fn watch(&self, ids: &MailThread, view: &View, messages: &Rc<Messages>) {
        let mut views = self.views.borrow_mut();
        views.retain(|(_, old, _)| old.strong_count() > 0);
        views.push((ids.clone(), Rc::downgrade(view), Rc::downgrade(messages)));
    }

    /// Note what the conversation of `reply` shows as it goes out.
    fn note_known(&self, reply: &Reply) {
        let mut known = reply.known.borrow_mut();
        for (of, _, messages) in self.views.borrow().iter() {
            if let Some(messages) = messages.upgrade().filter(|_| same_thread(of, &reply.ids)) {
                known.extend(messages.borrow().iter().map(|one| str_of(one, "id")));
            }
        }
    }

    fn tell(&self, ids: &MailThread, change: &Change) {
        let views: Vec<View> = self
            .views
            .borrow()
            .iter()
            .filter(|(of, ..)| same_thread(of, ids))
            .filter_map(|(_, view, _)| view.upgrade())
            .collect();
        for view in views {
            view(change);
        }
    }

    /// `read`, a conversation from the store, with its replies not sent yet.
    pub fn among(&self, ids: &MailThread, read: &[Value]) -> Vec<Value> {
        let all = self.all.borrow();
        let here: Vec<&Rc<Reply>> = all
            .iter()
            .filter(|reply| same_thread(&reply.ids, ids))
            .collect();
        let read = read.iter().filter(|message| {
            // The draft it is kept in says the same.
            !is_draft(message)
                || !here
                    .iter()
                    .any(|reply| reply.keeper.holds(&str_of(message, "message_id")))
        });
        let shown = here.iter().map(|reply| {
            let known = reply.going.get().then(|| reply.known.borrow().clone());
            (reply.shown.borrow().clone(), known)
        });
        joined(read.cloned().collect(), shown)
    }

    /// Take the replies that failed out of `messages`: no message of the
    /// server's is their copy. Those on their way are brought up to date.
    pub fn take_failed(&self, messages: &mut Vec<Value>) -> Vec<Value> {
        let all = self.all.borrow();
        for reply in all.iter() {
            replace(messages, &reply.shown.borrow());
        }
        let failed = |message: &mut Value| {
            let id = str_of(message, "id");
            all.iter()
                .any(|reply| !reply.going.get() && reply.id() == id)
        };
        messages.extract_if(.., failed).collect()
    }

    /// Whether `keeper` has a reply that is on its way.
    pub fn sends(&self, keeper: &Rc<Keeper>) -> bool {
        let all = self.all.borrow();
        all.iter()
            .any(|reply| reply.going.get() && Rc::ptr_eq(&reply.keeper, keeper))
    }

    /// Whether it is still to be sent from here, and not in the editor's
    /// hands, sent or thrown away: a bubble elsewhere may not know yet.
    fn has(&self, reply: &Rc<Reply>) -> bool {
        self.all.borrow().iter().any(|one| Rc::ptr_eq(one, reply))
    }

    fn remove(&self, reply: &Rc<Reply>) {
        self.all.borrow_mut().retain(|one| !Rc::ptr_eq(one, reply));
    }
}

/// Whether both are the same conversation, seen from whichever folder.
fn same_thread(one: &MailThread, other: &MailThread) -> bool {
    one.account == other.account
        && one.key == other.key
        // By its number, a message is only known in its folder.
        && (one.folder == other.folder || !one.key.starts_with("uid:"))
}

/// `read` with the replies `shown`, each still on its way with what was there
/// before it.
/// One whose copy is there already, by its Message-ID, isn't shown twice.
fn joined(
    mut read: Vec<Value>,
    shown: impl Iterator<Item = (Value, Option<HashSet<String>>)>,
) -> Vec<Value> {
    let date = |message: &Value| message["date"].as_i64().unwrap_or(0);
    let shown: Vec<_> = shown.collect();
    // The reply shows until its copy has its text.
    read.retain(|message| {
        let of = str_of(message, "message_id");
        !is_coming(message)
            || !shown
                .iter()
                .any(|(reply, _)| same_id(&of, &str_of(reply, "message_id")))
    });
    let new: Vec<Value> = shown
        .into_iter()
        .filter(|(reply, known)| {
            known.is_none()
                || !read.iter().any(|message| {
                    !is_draft(message)
                        && same_id(&str_of(message, "message_id"), &str_of(reply, "message_id"))
                })
        })
        .map(|(mut reply, known)| {
            if let Some(known) = known {
                // One of these may be its copy, under another Message-ID.
                let came = read.iter().filter(|message| {
                    message["outgoing"] == true
                        && !is_draft(message)
                        && !known.contains(&str_of(message, "id"))
                });
                reply[CAME_MEANWHILE] = came.map(|message| message["id"].clone()).collect();
            }
            reply
        })
        .collect();
    read.extend(new);
    read.sort_by_key(date);
    read
}

/// How the bubble of `draft` says it goes out encrypted.
fn sealed(draft: &Draft) -> Value {
    if !draft.secrecy.on {
        return Value::Null;
    }
    json!({ "encrypted": true, "signed": true, "trust": "verified", "own": true })
}

/// Put `message` where `messages` have it, if they do.
fn replace(messages: &mut [Value], message: &Value) {
    let id = str_of(message, "id");
    if let Some(shown) = messages.iter_mut().find(|one| str_of(one, "id") == id) {
        let came = shown[CAME_MEANWHILE].take();
        *shown = message.clone();
        if !came.is_null() {
            shown[CAME_MEANWHILE] = came;
        }
    }
}

/// Show in `messages` what `change` says. Whether they are to be drawn again.
pub fn apply(messages: &mut Vec<Value>, change: &Change) -> bool {
    let (id, new) = match change {
        Change::Goes(message, draft) => {
            messages.retain(|one| !is_draft(one) || !same_id(&str_of(one, "message_id"), draft));
            (str_of(message, "id"), Some(message))
        }
        Change::Failed(message) => {
            let id = str_of(message, "id");
            // Its bubble says so itself.
            if messages.iter().any(|one| str_of(one, "id") == id) {
                return false;
            }
            (id, Some(message))
        }
        Change::Gone(id) => (id.clone(), None),
        Change::Sent(message) => {
            replace(messages, message);
            return false;
        }
    };
    let before = messages.len();
    messages.retain(|one| str_of(one, "id") != id);
    let removed = messages.len() < before;
    messages.extend(new.cloned());
    messages.sort_by_key(|message| message["date"].as_i64().unwrap_or(0));
    removed || new.is_some()
}

impl Window {
    /// Send `draft`, a reply in the conversation `ids` that ends in `quote`,
    /// and show it there meanwhile. `keeper` keeps it until it is sent.
    pub fn send_reply(
        self: &Rc<Self>,
        ids: &MailThread,
        draft: Draft,
        quote: &str,
        keeper: Rc<Keeper>,
    ) {
        let now = Local::now().timestamp();
        let attachments: Vec<Value> = draft
            .attachments
            .iter()
            .map(|file| json!({ "filename": file.name, "size": file.size, "sent": true }))
            .collect();
        // Folded in the conversation, as in the others.
        let quote_start = draft
            .body
            .strip_suffix(quote)
            .filter(|_| !quote.is_empty())
            .map(|own| own.encode_utf16().count());
        let (from_name, from_addr) = self.own_name(&draft.account, &draft.from);
        let shown = json!({
            "id": fold::stand_in(),
            "outgoing": true,
            // Until the server took it.
            "unsent": true,
            "from_name": from_name,
            "from_addr": from_addr,
            "to": draft.to,
            "body": draft.body,
            "body_quote_start": quote_start,
            "attachments": attachments,
            "date": now,
            "crypto": sealed(&draft),
        });
        keeper.hold_as(draft.clone(), self.told_once());
        // In no place: it goes on when its conversation is closed.
        self.look_after(Writing {
            place: glib::WeakRef::new(),
            keeper: Rc::new(RefCell::new(keeper.clone())),
            pending: Rc::new(|| false),
        });
        let reply = Rc::new(Reply {
            ids: ids.clone(),
            draft: RefCell::new(draft),
            keeper,
            shown: RefCell::new(shown.clone()),
            known: RefCell::default(),
            going: Cell::new(true),
            checking: Cell::new(false),
            found: Cell::new(false),
            error: RefCell::default(),
        });
        self.replies.note_known(&reply);
        self.replies.all.borrow_mut().push(reply.clone());
        self.replies
            .tell(ids, &Change::Goes(shown, reply.keeper.copy_id()));
        self.clone().let_go(reply);
    }

    /// Says that a reply couldn't be saved to Drafts, once and not each time it
    /// is tried again.
    fn told_once(self: &Rc<Self>) -> impl Fn(Saved) + 'static {
        let (w, failed) = (Rc::downgrade(self), Cell::new(false));
        move |saved| match saved {
            Saved::Failed(err) => {
                if !failed.replace(true)
                    && let Some(w) = w.upgrade()
                {
                    w.say(&because(t("mobile.status.draftSaveFailed"), &err));
                }
            }
            _ => failed.set(false),
        }
    }

    fn let_go(self: Rc<Self>, reply: Rc<Reply>) {
        self.sends.set(self.sends.get() + 1);
        glib::spawn_future_local(async move {
            let keeper = &reply.keeper;
            // A save under way comes first, and none crosses the send.
            let turn = keeper.turn().await;
            self.name_reply(&reply).await;
            let mut params = reply.draft.borrow().send_params();
            let id = str_of(&reply.shown.borrow(), "message_id");
            if !id.is_empty() {
                params["message_id"] = json!(id);
            }
            let result = if reply.found.get() {
                // It went out the first time, as was seen while this waited.
                Ok(json!({}))
            } else {
                self.core.call("send", params).await
            };
            reply.going.set(false);
            let result = match result {
                // Only the word of it was lost.
                Err(_) if reply.found.get() => Ok(json!({})),
                result => result,
            };
            match result {
                Ok(result) => {
                    self.replies.remove(&reply);
                    self.say_how_far(&reply);
                    reply.shown.borrow_mut()["unsent"] = json!(false);
                    let shown = reply.shown.borrow().clone();
                    let sent_at = shown["date"].as_i64().unwrap_or(0);
                    fold::await_copy(&reply.id(), &str_of(&shown, "body"), sent_at);
                    self.replies.tell(&reply.ids, &Change::Sent(shown));
                    self.warn_undelivered(&result);
                    // It is still to leave Drafts, which quitting waits for
                    // as well.
                    if let Err(err) = keeper.end(&turn).await {
                        let sent = t("folders.roles.sent");
                        let still = t("composer.draftStillThere");
                        self.say(&because(&format!("{sent}. {still}"), &err));
                    }
                    self.let_be(&reply);
                    self.sends.set(self.sends.get() - 1);
                    self.reload_quiet();
                }
                Err(err) => {
                    drop(turn);
                    keeper.failed_to_go(&err);
                    let why = crate::compose::send_failed(&err);
                    self.say(&why);
                    reply.error.replace(why);
                    // Into Drafts, as soon as that can be.
                    keeper.changed();
                    self.say_how_far(&reply);
                    let shown = reply.shown.borrow().clone();
                    self.replies.tell(&reply.ids, &Change::Failed(shown));
                    self.sends_kept.set(self.sends_kept.get() + 1);
                    self.sends.set(self.sends.get() - 1);
                }
            }
        });
    }

    /// Replies that seemed to fail but are in `read`, by the Message-ID they
    /// went out with, were sent after all: they can't be sent again.
    pub fn replies_found(self: &Rc<Self>, read: &[Value]) {
        let sent: Vec<Rc<Reply>> = {
            let all = self.replies.all.borrow();
            all.iter()
                .filter(|reply| {
                    let id = str_of(&reply.shown.borrow(), "message_id");
                    read.iter().any(|message| {
                        !is_draft(message)
                            && message["account_id"] == reply.ids.account.as_str()
                            && same_id(&str_of(message, "message_id"), &id)
                    })
                })
                .cloned()
                .collect()
        };
        for reply in sent {
            if reply.going.get() && !reply.checking.get() {
                // Whoever sends it goes on from here.
                reply.found.set(true);
                continue;
            }
            self.replies.remove(&reply);
            self.say_how_far(&reply);
            // By its Message-ID, its copy takes its place.
            reply.shown.borrow_mut()["unsent"] = json!(false);
            let shown = reply.shown.borrow().clone();
            self.replies.tell(&reply.ids, &Change::Sent(shown));
            let w = self.clone();
            glib::spawn_future_local(async move {
                let turn = reply.keeper.turn().await;
                if let Err(err) = reply.keeper.end(&turn).await {
                    let sent = t("folders.roles.sent");
                    let still = t("composer.draftStillThere");
                    w.say(&because(&format!("{sent}. {still}"), &err));
                }
                w.let_be(&reply);
            });
        }
    }

    /// Give a reply the Message-ID its copy in Sent is known by. It keeps it
    /// when it is sent again. Without one it goes out all the same.
    async fn name_reply(&self, reply: &Reply) {
        if !str_of(&reply.shown.borrow(), "message_id").is_empty() {
            return;
        }
        let params = json!({ "account_id": reply.ids.account, "draft": false });
        if let Ok(named) = self.core.call("mail.allocateIdentity", params).await {
            reply.shown.borrow_mut()["message_id"] = named["message_id"].clone();
        }
    }

    /// Its keeper is looked after no longer, or by whoever has it now.
    fn let_be(&self, reply: &Reply) {
        self.writings
            .borrow_mut()
            .retain(|writing| !Rc::ptr_eq(&*writing.keeper.borrow(), &reply.keeper));
    }

    /// A reply that failed, as it may go out now. An empty error when the user
    /// would rather not.
    async fn ready_again(self: &Rc<Self>, reply: &Reply) -> Result<Draft, String> {
        if !self.sure_to_send_again(&reply.keeper).await {
            return Err(String::new());
        }
        let mut draft = reply.draft.borrow().clone();
        // The keys may have changed since, which is the user's to accept.
        let route = {
            let draft = draft.clone();
            move || Route {
                account: draft.account.clone(),
                from: draft.from.clone(),
                to: vec![draft.to.clone(), draft.cc.clone(), draft.bcc.clone()],
                in_reply_to: draft.in_reply_to.clone(),
            }
        };
        let lock = Lock::new(self, draft.secrecy.clone(), route);
        draft.secrecy = lock.ready().await?;
        // The files as they are now.
        draft.attachments = Attachments::new(draft.attachments).checked().await?;
        Ok(draft)
    }

    /// Send one that failed again.
    async fn send_reply_again(self: Rc<Self>, reply: Rc<Reply>) {
        // Clicked twice.
        if !self.replies.has(&reply) || reply.going.replace(true) {
            return;
        }
        // Quitting waits for this too.
        self.sends.set(self.sends.get() + 1);
        self.say_how_far(&reply);
        reply.checking.set(true);
        let ready = self.ready_again(&reply).await;
        reply.checking.set(false);
        if !self.replies.has(&reply) {
            // It was found in Sent meanwhile.
            self.sends.set(self.sends.get() - 1);
            return;
        }
        let draft = match ready {
            Ok(draft) => draft,
            Err(err) => {
                reply.going.set(false);
                self.say_how_far(&reply);
                // Its copy may have come meanwhile, and taken its place.
                let shown = reply.shown.borrow().clone();
                self.replies.tell(&reply.ids, &Change::Failed(shown));
                if !err.is_empty() {
                    self.say(&because(t("compose.toast.sendFailed"), &err));
                }
                self.sends_kept.set(self.sends_kept.get() + 1);
                self.sends.set(self.sends.get() - 1);
                return;
            }
        };
        reply.draft.replace(draft.clone());
        reply.keeper.hold_as(draft, self.told_once());
        {
            let mut shown = reply.shown.borrow_mut();
            shown["date"] = json!(Local::now().timestamp());
            // The keys may say otherwise by now.
            shown["crypto"] = sealed(&reply.draft.borrow());
        }
        self.replies.note_known(&reply);
        let shown = reply.shown.borrow().clone();
        self.replies
            .tell(&reply.ids, &Change::Goes(shown, reply.keeper.copy_id()));
        self.clone().let_go(reply);
        self.sends.set(self.sends.get() - 1);
    }

    /// Go on with one that failed in the editor, whom it goes to and its draft
    /// with it.
    fn edit_reply(self: &Rc<Self>, reply: &Rc<Reply>) {
        if !self.replies.has(reply) || reply.going.get() {
            return;
        }
        self.come_forward();
        let opened = self.compose_from(
            reply.draft.borrow().clone(),
            Opening {
                keeper: Some(reply.keeper.clone()),
                // In its text already.
                signed: true,
                addressed: true,
                formatted: false,
            },
        );
        if opened {
            self.replies.remove(reply);
            // The editor looks after it by now, in a place of its own.
            self.writings.borrow_mut().retain(|writing| {
                writing.place.upgrade().is_some()
                    || !Rc::ptr_eq(&*writing.keeper.borrow(), &reply.keeper)
            });
            self.show_gone(reply);
        }
    }

    /// Take its bubble away; one drawn alone, in a tab of its own, only stops
    /// offering anything.
    fn show_gone(self: &Rc<Self>, reply: &Rc<Reply>) {
        self.say_how_far(reply);
        self.replies.tell(&reply.ids, &Change::Gone(reply.id()));
    }

    async fn discard_reply(self: Rc<Self>, reply: Rc<Reply>) {
        let may = || self.replies.has(&reply) && !reply.going.get();
        // Moved to the editor or sent again while it asks.
        if !may() || !self.sure_to_discard().await || !may() {
            return;
        }
        self.replies.remove(&reply);
        self.show_gone(&reply);
        let turn = reply.keeper.turn().await;
        if let Err(err) = reply.keeper.end(&turn).await {
            self.say(&because(t("mobile.status.draftDiscardFailed"), &err));
        }
        self.let_be(&reply);
        self.mail_changed();
    }

    /// Whether the draft `id` is of a reply that has left its box: opened in
    /// the editor, unless it is on its way.
    pub fn show_reply(self: &Rc<Self>, id: &str) -> bool {
        let reply = {
            let all = self.replies.all.borrow();
            all.iter().find(|reply| reply.keeper.holds(id)).cloned()
        };
        let Some(reply) = reply else { return false };
        if reply.going.get() {
            self.say(t("composer.status.sending"));
        } else {
            self.edit_reply(&reply);
        }
        true
    }

    /// The line of a bubble that says how far the reply `id` is; none for one
    /// that was sent.
    pub fn reply_line(self: &Rc<Self>, id: &str) -> Option<gtk::Box> {
        let reply = {
            let all = self.replies.all.borrow();
            all.iter().find(|reply| reply.id() == id).cloned()?
        };
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        self.fill_line(&line, &reply);
        let mut lines = self.replies.lines.borrow_mut();
        lines.retain(|(_, line)| line.upgrade().is_some());
        lines.push((id.to_string(), line.downgrade()));
        Some(line)
    }

    /// Say it in the bubbles drawn already.
    fn say_how_far(self: &Rc<Self>, reply: &Rc<Reply>) {
        let id = reply.id();
        let lines: Vec<gtk::Box> = self
            .replies
            .lines
            .borrow()
            .iter()
            .filter(|(of, _)| *of == id)
            .filter_map(|(_, line)| line.upgrade())
            .collect();
        for line in lines {
            self.fill_line(&line, reply);
        }
    }

    fn fill_line(self: &Rc<Self>, line: &gtk::Box, reply: &Rc<Reply>) {
        while let Some(old) = line.first_child() {
            line.remove(&old);
        }
        let waits = self.replies.has(reply);
        line.set_visible(waits);
        if !waits {
            return;
        }
        if reply.going.get() {
            line.set_halign(gtk::Align::End);
            line.append(&adw::Spinner::new());
            line.append(&label(
                t("composer.status.sending"),
                &["caption", "dim-label"],
            ));
            return;
        }
        line.set_halign(gtk::Align::Fill);
        let failed = label(
            if reply.keeper.may_have_gone() {
                t("scheduled.uncertain")
            } else {
                t("chats.failed")
            },
            &["caption-heading", "error"],
        );
        failed.set_hexpand(true);
        failed.set_xalign(0.0);
        let icon = gtk::Image::from_icon_name("dialog-error-symbolic");
        icon.add_css_class("error");
        line.set_tooltip_text(Some(&plain(&reply.error.borrow())));
        line.append(&icon);
        line.append(&failed);
        let button = |text: &str, run: fn(Rc<Window>, Rc<Reply>)| {
            let button = gtk::Button::builder()
                .label(text)
                .css_classes(["flat", "caption"])
                .build();
            let (w, reply) = (Rc::downgrade(self), reply.clone());
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run(w, reply.clone());
                }
            });
            line.append(&button);
        };
        button(t("buttons.discard"), |w, reply| {
            glib::spawn_future_local(w.discard_reply(reply));
        });
        button(t("buttons.edit"), |w, reply| w.edit_reply(&reply));
        button(t("chat.retry"), |w, reply| {
            glib::spawn_future_local(w.send_reply_again(reply));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mine(id: &str, date: i64, body: &str) -> Value {
        json!({ "id": id, "date": date, "body": body, "outgoing": true })
    }

    fn ids(messages: &[Value]) -> Vec<String> {
        messages.iter().map(|one| str_of(one, "id")).collect()
    }

    #[test]
    fn a_reply_shows_in_its_conversation_opened_again() {
        let read = || vec![mine("a", 100, "Yes"), mine("b", 5000, "Yes\n\n> quoted")];
        let mut reply = mine("local-send-1", 5010, "Yes");
        let known = Some(HashSet::from(["a".to_string()]));
        // One saying the same just before is another.
        let shown = joined(read(), [(reply.clone(), known.clone())].into_iter());
        assert_eq!(ids(&shown), ["a", "b", "local-send-1"]);
        // Unless it turns out to be its copy, once it is sent.
        assert_eq!(shown[2][CAME_MEANWHILE], json!(["b"]));
        // Its copy is there already.
        reply["message_id"] = json!("s@x");
        let mut read = read();
        read[1]["message_id"] = json!("<s@x>");
        let shown = joined(read.clone(), [(reply.clone(), known)].into_iter());
        assert_eq!(ids(&shown), ["a", "b"]);
        // One that failed stays until something is done about it.
        let shown = joined(read, [(reply, None)].into_iter());
        assert_eq!(ids(&shown), ["a", "b", "local-send-1"]);
    }

    #[test]
    fn a_reply_moves_to_the_end_as_it_is_sent_again() {
        let mut messages = vec![mine("local-send-1", 100, "One"), mine("b", 200, "Two")];
        let mut sent = mine("local-send-1", 100, "One");
        sent["unsent"] = json!(false);
        assert!(!apply(&mut messages, &Change::Sent(sent)));
        assert_eq!(messages[0]["unsent"], false);
        let failed = Change::Failed(mine("local-send-1", 100, "One"));
        assert!(!apply(&mut messages, &failed));
        assert!(apply(
            &mut messages,
            &Change::Goes(mine("local-send-1", 300, "One"), String::new())
        ));
        assert_eq!(ids(&messages), ["b", "local-send-1"]);
        assert!(apply(&mut messages, &Change::Gone("local-send-1".into())));
        assert!(!apply(&mut messages, &Change::Gone("local-send-1".into())));
        // Taken for sent meanwhile, it is back once it failed.
        assert!(apply(&mut messages, &failed));
        assert_eq!(ids(&messages), ["local-send-1", "b"]);
    }

    #[test]
    fn a_reply_takes_the_place_of_its_draft() {
        let draft = |id: &str, of: &str| json!({ "id": id, "date": 1, "folder_role": "drafts", "message_id": of });
        let mut messages = vec![draft("d1", "<one@x>"), draft("d2", "<two@x>")];
        let goes = Change::Goes(mine("local-send-1", 300, "One"), "one@x".into());
        assert!(apply(&mut messages, &goes));
        assert_eq!(ids(&messages), ["d2", "local-send-1"]);
        // Without one, none goes.
        let goes = Change::Goes(mine("local-send-2", 400, "Two"), String::new());
        assert!(apply(&mut messages, &goes));
        assert_eq!(ids(&messages), ["d2", "local-send-1", "local-send-2"]);
    }

    #[test]
    fn a_conversation_is_the_same_from_another_folder() {
        let of = |folder: &str, key: &str| MailThread {
            account: "a".into(),
            folder: folder.into(),
            key: key.into(),
        };
        assert!(same_thread(&of("INBOX", "<1@x>"), &of("Sent", "<1@x>")));
        assert!(!same_thread(&of("INBOX", "uid:5"), &of("Sent", "uid:5")));
    }
}
