//! The reply box under a conversation.

use super::i18n::{because, send_with, t, tf};
use super::lock::{Lock, Route, Secrecy};
use super::reader::{MailThread, Redraw, recipients_line, round_button, sender_name};
use super::{Window, label, str_of};
use crate::attachments::{Attached, Attachments, WeakAttachments};
use crate::compose::{Draft, Opening};
use crate::compose_defaults::Defaults;
use crate::drafts::{Keeper, Saved, Writing, Written};
use crate::{fold, hotkeys};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What is written in a quick reply, on its way to another box.
#[derive(Default)]
struct Begun {
    text: String,
    files: Vec<Attached>,
    /// Keeps its draft already.
    keeper: Option<Rc<Keeper>>,
    /// It was to go out encrypted.
    locked: bool,
    /// It was to go out without the signature.
    unsigned: bool,
    /// The address chosen to send it from, empty for the account's own.
    /// As in Meron, later replies to the conversation go out from it too.
    from: Option<String>,
}

impl Begun {
    fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }
}

/// Takes what is written out of a quick reply. None while it is on its way, or
/// waits for a file.
type Take = Box<dyn Fn() -> Option<Begun>>;

/// Puts a quick reply to a message, or to the conversation, in its place.
type MakeReply = Box<dyn Fn(&Rc<ReplyBox>, Option<&Value>, Begun)>;

/// Where a conversation's quick reply is written, made anew for each message
/// it is to answer.
struct ReplyBox {
    place: glib::WeakRef<gtk::Box>,
    take: RefCell<Option<Take>>,
    /// The attachments of the reply there now.
    files: RefCell<Option<WeakAttachments>>,
    /// Whether the user chose whom to copy in, or whether to encrypt.
    chosen: RefCell<Option<Box<dyn Fn() -> bool>>>,
    /// The message chosen to answer; None while it answers the conversation.
    target: RefCell<Option<Value>>,
    /// What it answers that with, whom Reply All would add to it, whether it
    /// does from the start, and the account's defaults.
    answers: RefCell<Option<Answers>>,
    /// The same for a message, or else the conversation, as all is now.
    now: Look,
    make: MakeReply,
}

type Answers = (Draft, Vec<String>, bool, Defaults);
type Look = Box<dyn Fn(Option<&Value>) -> Option<Answers>>;

impl ReplyBox {
    /// Answer `chosen`, or the conversation, with what is written already.
    /// Whether that can be changed now.
    fn answer(self: &Rc<Self>, chosen: Option<&Value>) -> bool {
        let begun = self.take.borrow().as_ref().and_then(|take| take());
        let Some(begun) = begun else { return false };
        (self.make)(self, chosen, begun);
        true
    }

    /// The conversation changed: answer its newest message, unless something
    /// is written to another already, or one was chosen.
    fn catch_up(self: &Rc<Self>) {
        if self.target.borrow().is_none() {
            self.look_again(false);
        }
    }

    /// Whom replies go to by default may have changed: what it answers stays,
    /// and so does a box brought up where there usually is none.
    fn follow_settings(self: &Rc<Self>) {
        self.look_again(true);
    }

    fn look_again(self: &Rc<Self>, stays: bool) {
        let Some(place) = self.place.upgrade() else {
            return;
        };
        if self.answers.borrow().is_none() || has_unsent_reply(place.upcast_ref()) {
            return;
        }
        // That is about those it goes to now.
        if self.chosen.borrow().as_ref().is_some_and(|chosen| chosen()) {
            return;
        }
        let target = self.target.borrow().clone();
        let now = (self.now)(target.as_ref());
        if now.is_none() || now == *self.answers.borrow() {
            return;
        }
        let text = || hotkeys::named(place.upcast_ref(), hotkeys::QUICK_REPLY);
        let writing = text().is_some_and(|text| text.has_focus());
        let shown = stays && place.is_visible();
        if !self.answer(target.as_ref()) {
            return;
        }
        if shown {
            place.set_visible(true);
        }
        // What is typed next goes on into the box made in its place.
        if writing && let Some(text) = text() {
            text.grab_focus();
        }
    }
}

/// `reply` with the `added` copied in, and then whom the account's defaults
/// copy in.
fn addressed(reply: &Draft, added: &[String], defaults: &Defaults) -> Draft {
    let mut draft = Draft {
        cc: crate::compose::cc_with(&reply.cc, added),
        ..reply.clone()
    };
    defaults.add_to(&mut draft);
    draft
}

/// Whom a quick reply copies in, of those Reply All would add to it.
pub(super) struct Copies {
    /// Everyone it would add.
    pub extras: Vec<String>,
    /// Whether it starts with all of them, as set for every reply.
    all: bool,
    now: RefCell<Vec<String>>,
    /// The user said whom, rather than the setting.
    picked: Cell<bool>,
}

impl Copies {
    fn new(extras: Vec<String>, all: bool) -> Copies {
        let now = if all { extras.clone() } else { Vec::new() };
        Copies {
            extras,
            all,
            now: RefCell::new(now),
            picked: Cell::new(false),
        }
    }

    pub fn now(&self) -> Vec<String> {
        self.now.borrow().clone()
    }

    pub fn has(&self, entry: &String) -> bool {
        self.now.borrow().contains(entry)
    }

    pub fn add(&self, entry: &String) {
        if !self.has(entry) {
            self.now.borrow_mut().push(entry.clone());
        }
        self.picked.set(true);
    }

    /// Everyone, as Reply All, or nobody, as Reply.
    pub fn set_all(&self, all: bool) {
        let now = if all { self.extras.clone() } else { Vec::new() };
        self.now.replace(now);
        self.picked.set(true);
    }

    /// As the next reply starts.
    pub fn start_over(&self) {
        self.set_all(self.all);
        self.picked.set(false);
    }
}

/// Marks a quick reply with words or files in it.
const UNSENT: &str = "unsent";

impl Window {
    /// A reply to a conversation as it is now, and whom Reply All would add.
    pub(super) fn answer_conversation(
        &self,
        account: &str,
        messages: &[Value],
        subject: &str,
    ) -> (Draft, Vec<String>) {
        // A reply shown before its copy came says nothing of whom to answer.
        let known: Vec<Value> = messages
            .iter()
            .filter(|message| !fold::is_stand_in(&str_of(message, "id")))
            .cloned()
            .collect();
        let mut draft = Draft::reply(account, &known, subject);
        if self.prefs.quotes() {
            draft.quote = crate::compose::reply_quote(&known);
        }
        draft.from = self.alias_answering(account, messages);
        (draft, crate::compose::reply_all_extras(&known))
    }

    /// The address of `account` an answer to `messages` goes out from.
    pub fn alias_answering(&self, account: &str, messages: &[Value]) -> String {
        self.account(account)
            .map(|account| crate::compose::answering_alias(&account, messages))
            .unwrap_or_default()
    }

    /// What the account's messages start with.
    fn compose_defaults(&self, account: &str) -> Defaults {
        self.account(account)
            .map(|account| Defaults::of(&account))
            .unwrap_or_default()
    }

    /// The quick reply's place, the action by which a message's menu has it
    /// answer that message rather than the conversation, and what gives its
    /// attachments while it is shown.
    pub(super) fn reply_box(
        self: &Rc<Self>,
        ids: &MailThread,
        subject: &str,
        messages: &Rc<RefCell<Vec<Value>>>,
        changed: &RefCell<Vec<Redraw>>,
    ) -> (
        gtk::Box,
        gio::SimpleActionGroup,
        impl Fn() -> Option<Attachments> + 'static,
    ) {
        let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let replying = {
            let (w, place) = (Rc::downgrade(self), place.downgrade());
            let ids = ids.clone();
            let now = {
                let (w, messages) = (w.clone(), Rc::downgrade(messages));
                let (account, subject) = (ids.account.clone(), subject.to_string());
                move |chosen: Option<&Value>| {
                    let (w, messages) = (w.upgrade()?, messages.upgrade()?);
                    let ((draft, extras), all) = match chosen {
                        // Chosen with its Reply, not Reply All.
                        Some(message) => (w.answer_to(&account, message, &subject), false),
                        None => (
                            w.answer_conversation(&account, &messages.borrow(), &subject),
                            w.prefs.replies_to_all(),
                        ),
                    };
                    Some((draft, extras, all, w.compose_defaults(&account)))
                }
            };
            Rc::new(ReplyBox {
                place: place.clone(),
                take: RefCell::default(),
                files: RefCell::default(),
                chosen: RefCell::default(),
                target: RefCell::default(),
                answers: RefCell::default(),
                now: Box::new(now),
                make: Box::new(move |this, chosen, begun| {
                    let (Some(w), Some(place)) = (w.upgrade(), place.upgrade()) else {
                        return;
                    };
                    let Some(answers) = (this.now)(chosen) else {
                        return;
                    };
                    this.target.replace(chosen.cloned());
                    this.answers.replace(Some(answers.clone()));
                    let (mut draft, extras, all, defaults) = answers;
                    // Locked for what it answered before, or by hand: it says
                    // so until the keys have been looked at again.
                    draft.secrecy.on |= begun.locked;
                    place.set_visible(
                        chosen.is_some()
                            || !begun.is_blank()
                            || !matches!(w.prefs.footer(), "actions" | "none"),
                    );
                    let card =
                        w.quick_reply(&draft, (extras, all), defaults, begun, chosen, this, &ids);
                    while let Some(old) = place.first_child() {
                        place.remove(&old);
                    }
                    place.append(&card);
                }),
            })
        };
        (replying.make)(&replying, None, Begun::default());
        let following = Rc::downgrade(&replying);
        changed.borrow_mut().push(Rc::new(move || {
            if let Some(replying) = following.upgrade() {
                replying.catch_up();
            }
        }));
        let following = Rc::downgrade(&replying);
        let settings: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(replying) = following.upgrade() {
                replying.follow_settings();
            }
        });
        self.reply_watches.add(&settings);
        // Told for as long as the box is there.
        place.connect_destroy(move |_| {
            let _ = (&settings,);
        });

        let answering = Rc::downgrade(&replying);
        let files = move || {
            let replying = answering.upgrade()?;
            // Not to one the user doesn't see.
            replying
                .place
                .upgrade()
                .filter(|place| place.is_visible())?;
            let files = replying.files.borrow();
            files.as_ref().and_then(WeakAttachments::upgrade)
        };

        let action = gio::SimpleAction::new("choose", Some(glib::VariantTy::STRING));
        let (messages, at) = (Rc::downgrade(messages), place.downgrade());
        action.connect_activate(move |_, id| {
            let id = id.and_then(|id| id.get::<String>()).unwrap_or_default();
            let chosen = messages.upgrade().and_then(|messages| {
                let messages = messages.borrow();
                let mut all = messages.iter();
                all.find(|one| str_of(one, "id") == id).cloned()
            });
            if let (Some(chosen), Some(place)) = (chosen, at.upgrade())
                && replying.answer(Some(&chosen))
                && let Some(text) = hotkeys::named(place.upcast_ref(), hotkeys::QUICK_REPLY)
            {
                // After the menu, which gives the focus back as it closes.
                glib::idle_add_local_once(move || {
                    text.grab_focus();
                });
            }
        });
        let group = gio::SimpleActionGroup::new();
        group.add_action(&action);
        (place, group, files)
    }

    /// A reply to one message of a conversation, quoting it whatever the
    /// setting says, and whom Reply All would add.
    fn answer_to(&self, account: &str, message: &Value, subject: &str) -> (Draft, Vec<String>) {
        let messages = std::slice::from_ref(message);
        let mut draft = Draft::reply(account, messages, subject);
        draft.quote = crate::compose::reply_quote(&[crate::compose::without_quoted_tail(message)]);
        draft.from = self
            .account(account)
            .map(|account| crate::compose::answering_alias(&account, messages))
            .unwrap_or_default();
        (draft, crate::compose::reply_all_extras(messages))
    }

    /// Meron's quick reply: write below the conversation and send, with the
    /// full editor a click away. `chosen` is the message it answers, if not the
    /// conversation, and `begun` what is written already. `extras` are whom
    /// Reply All would add, and whether it does from the start.
    #[allow(clippy::too_many_arguments)]
    fn quick_reply(
        self: &Rc<Self>,
        reply: &Draft,
        (mut extras, all): (Vec<String>, bool),
        defaults: Defaults,
        begun: Begun,
        chosen: Option<&Value>,
        place: &Rc<ReplyBox>,
        ids: &MailThread,
    ) -> gtk::Box {
        let text = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(2)
            .left_margin(6)
            .right_margin(14)
            .accepts_tab(false)
            .build();
        // A text view has no placeholder of its own. This one sits where the
        // first line, and the cursor, are.
        // Whom it goes to is said below.
        let hint = label(t("composer.placeholders.quickMessage"), &["dim-label"]);
        hint.set_margin_start(6);
        hint.set_margin_top(2);
        hint.set_valign(gtk::Align::Start);
        hint.set_can_target(false);
        let overlay = gtk::Overlay::builder().child(&text).build();
        overlay.add_overlay(&hint);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(254)
            .hexpand(true)
            .child(&overlay)
            .build();
        scroll.add_css_class("reply-text");

        // feature: compose.attachments
        let attachments = Attachments::new(begun.files);
        let attach = round_button(
            "mail-attachment-symbolic",
            t("composer.actions.attachFiles"),
        );
        let (picking, w) = (attachments.clone(), self.clone());
        attach.connect_clicked(move |_| picking.pick(&w.window, &w.toasts));
        attachments.accept_images(&text, self.core.profile.draft_files(""), &self.toasts);
        // In the menu beside it, with sending later.
        let choice = |icon: &str, text: &str| {
            gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name(icon)
                        .label(text)
                        .halign(gtk::Align::Start)
                        .build(),
                )
                .css_classes(["flat"])
                .build()
        };
        let full = choice(
            "view-fullscreen-symbolic",
            t("composer.actions.openFullEditor"),
        );
        full.set_widget_name(hotkeys::FULL_EDITOR);
        text.set_widget_name(hotkeys::QUICK_REPLY);
        let send = gtk::Button::from_icon_name("meron-send-symbolic");
        send.set_tooltip_text(Some(&send_with(if self.prefs.enter_sends() {
            "Enter"
        } else {
            "Ctrl+Enter"
        })));
        send.add_css_class("circular");
        send.add_css_class("suggested-action");
        send.set_sensitive(false);
        for button in [&attach, &send] {
            button.set_valign(gtk::Align::Center);
        }
        // Whom Reply all would add, copied in from the recipients' line: not
        // anyone the account's defaults reach already.
        let usual = addressed(reply, &[], &defaults);
        extras.retain(|entry| !usual.goes_to(entry));
        let copies = Rc::new(Copies::new(extras, all));
        // The reply with everyone it goes to, as it is shown and sent.
        let whole = {
            let (reply, copies) = (reply.clone(), copies.clone());
            Rc::new(move || addressed(&reply, &copies.now(), &defaults))
        };
        let identities = {
            let accounts = self.accounts.borrow();
            let account = self.account(&reply.account);
            account.map_or_else(Vec::new, |account| identities(&account, &accounts))
        };
        // The address chosen for it, unless that is gone since.
        let from =
            Rc::new(RefCell::new(begun.from.filter(|from| {
                identities.iter().any(|(address, _)| address == from)
            })));
        let sent_from = {
            let (from, usual) = (from.clone(), reply.from.clone());
            move || from.borrow().clone().unwrap_or_else(|| usual.clone())
        };

        // The files sit in the reply's card, above what is written.
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.add_css_class("quick-reply");
        // Around the text and between the buttons, a press is for the text.
        let press = gtk::GestureClick::new();
        let into = text.downgrade();
        press.connect_pressed(move |_, _, _, _| {
            if let Some(text) = into.upgrade() {
                text.grab_focus();
            }
        });
        card.add_controller(press);

        let buffer = text.buffer();
        // Something to send: words, or files alone. The card says so, for
        // whatever would close it.
        // The attachments, the text and the lock keep this, so it holds what
        // it looks at weakly: a closed conversation would stay in memory.
        let slot = Rc::new(RefCell::new(Keeper::new(&self.core)));
        let can_send = {
            let keeper = Rc::downgrade(&slot);
            let (buffer, attachments, ready, unsent) = (
                buffer.downgrade(),
                attachments.downgrade(),
                send.downgrade(),
                card.downgrade(),
            );
            move || {
                let (Some(buffer), Some(ready)) = (buffer.upgrade(), ready.upgrade()) else {
                    return;
                };
                let words = !buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .trim()
                    .is_empty();
                let (files, pending) =
                    attachments.upgrade().map_or((false, false), |attachments| {
                        (!attachments.is_empty(), attachments.is_pending())
                    });
                ready.set_sensitive((words || files) && !pending);
                if let Some(slot) = keeper.upgrade() {
                    let keeper = slot.borrow().clone();
                    keeper.changed();
                }
                if let Some(card) = unsent.upgrade() {
                    if words || files || pending {
                        card.add_css_class(UNSENT);
                    } else {
                        card.remove_css_class(UNSENT);
                    }
                }
            }
        };
        let shown = hint.clone();
        let on_text = can_send.clone();
        buffer.connect_changed(move |buffer| {
            shown.set_visible(buffer.char_count() == 0);
            on_text();
        });
        attachments.connect_changed(can_send.clone());

        // Encrypted when what it answers was, or everyone has a key.
        let lock = {
            let (whole, sent_from) = (whole.clone(), sent_from.clone());
            Lock::new(self, reply.secrecy.clone(), move || {
                let reply = whole();
                Route {
                    account: reply.account,
                    from: sent_from(),
                    to: vec![reply.to, reply.cc, reply.bcc],
                    in_reply_to: reply.in_reply_to,
                }
            })
        };

        // The reply as it goes out, signed below what is written, unless this
        // one isn't to be.
        let signature = self.signature_of(&reply.account);
        let signs = gtk::ToggleButton::builder()
            .icon_name("document-edit-symbolic")
            .active(!begun.unsigned)
            .valign(gtk::Align::Center)
            .visible(!signature.is_empty())
            .css_classes(["flat", "circular"])
            .build();
        {
            let (signature, on_sign) = (signature.clone(), can_send.clone());
            let say = move |signs: &gtk::ToggleButton| {
                signs.set_tooltip_text(Some(&if signs.is_active() {
                    format!("{}\n\n{signature}", t("composer.signature.on"))
                } else {
                    t("composer.signature.off").to_string()
                }));
            };
            say(&signs);
            signs.connect_toggled(move |signs| {
                say(signs);
                on_sign();
            });
        }
        let written = {
            let (buffer, files) = (buffer.clone(), attachments.clone());
            let lock = lock.clone();
            let whole = whole.clone();
            let signs = signs.downgrade();
            let sent_from = sent_from.clone();
            move || {
                let signed = signs.upgrade().is_none_or(|signs| signs.is_active());
                let signature = if signed { signature.as_str() } else { "" };
                let text = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
                let files = files.files();
                let blank = text.trim().is_empty() && files.is_empty();
                let reply = whole();
                let draft = Draft {
                    from: sent_from(),
                    body: if blank {
                        String::new()
                    } else {
                        crate::compose::with_quote(
                            &crate::signature::sign_reply(&text, signature),
                            &reply.quote,
                        )
                    },
                    quote: String::new(),
                    attachments: files,
                    secrecy: if blank {
                        Secrecy::default()
                    } else {
                        lock.secrecy()
                    },
                    ..reply
                };
                Written { draft, blank }
            }
        };
        // That it can't be saved is said once, not at every pause.
        let told = {
            let w = Rc::downgrade(self);
            move || {
                let (w, failed) = (w.clone(), Cell::new(false));
                move |saved: Saved| match saved {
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
        };
        let new_keeper = {
            let (core, written, told) = (self.core.clone(), written.clone(), told.clone());
            Rc::new(move || {
                let keeper = Keeper::new(&core);
                keeper.follow(written.clone(), told());
                keeper
            })
        };
        // Written already, it goes on in the draft it was kept in.
        *slot.borrow_mut() = match begun.keeper {
            Some(keeper) => {
                keeper.follow(written.clone(), told());
                keeper
            }
            None => new_keeper(),
        };
        let changed = can_send.clone();
        lock.connect_changed(move |_| changed());
        let adding = attachments.downgrade();
        let looked_after = Writing {
            place: card.clone().upcast::<gtk::Widget>().downgrade(),
            keeper: slot.clone(),
            pending: Rc::new(move || adding.upgrade().is_some_and(|files| files.is_pending())),
        };
        self.look_after(looked_after.clone());

        let (recipients, plain_again) =
            recipients_line(move || whole(), copies.clone(), full.clone(), &lock).unzip();

        let (sender, usual_sender) = {
            let (lock, on_choice) = (lock.clone(), can_send.clone());
            sender_line(identities, &reply.from, from.clone(), move || {
                lock.rerouted();
                on_choice();
            })
        }
        .unzip();

        // The next reply answers the conversation again.
        let done_with = chosen.is_some().then(|| place.clone());
        let moved_on = done_with.clone();
        let replying = Rc::downgrade(place);
        let moved_from = replying.clone();

        // The draft moves to a tab of its own, as Meron's full editor does.
        let (w, draft) = (self.clone(), reply.clone());
        let (moving, moving_files) = (buffer.clone(), attachments.clone());
        let moving_copies = copies.clone();
        let moved_plain = plain_again.clone();
        let (moving_slot, starting) = (slot.clone(), new_keeper.clone());
        let moving_lock = lock.clone();
        let moving_signs = signs.downgrade();
        full.connect_clicked(move |_| {
            let body = moving
                .text(&moving.start_iter(), &moving.end_iter(), false)
                .to_string();
            if moving_files.wait_for_pending(&w.toasts) {
                return;
            }
            // Taken out of the box only once the editor has them, with the
            // draft kept of them.
            let keeper = moving_slot.borrow().clone();
            w.come_forward();
            let signs = moving_signs.upgrade();
            let opened = w.compose_from(
                Draft {
                    from: sent_from(),
                    body,
                    attachments: moving_files.files(),
                    // The editor adds the account's defaults itself.
                    cc: crate::compose::cc_with(&draft.cc, &moving_copies.now()),
                    secrecy: moving_lock.secrecy(),
                    ..draft.clone()
                },
                Opening {
                    keeper: Some(keeper),
                    // Taken off here, it stays off there.
                    signed: signs.as_ref().is_some_and(|signs| !signs.is_active()),
                    ..Opening::default()
                },
            );
            if opened {
                // Emptying the box is no change to either draft: the next one
                // is followed from when it is empty.
                moving_slot.replace(Keeper::new(&w.core));
                moving.set_text("");
                if let Some(signs) = &signs {
                    signs.set_active(true);
                }
                moving_files.clear();
                // Whom it copied in went with it: the next reply starts anew.
                if let Some(plain_again) = &moved_plain {
                    plain_again();
                }
                if let Some(usual_sender) = &usual_sender {
                    usual_sender();
                }
                moving_lock.restart(draft.secrecy.clone());
                let fresh = starting();
                moving_slot.replace(fresh);
                if let Some(place) = &moved_on {
                    place.answer(None);
                } else if let Some(place) = moved_from.upgrade() {
                    place.catch_up();
                }
            }
        });

        // feature: compose.send
        let (w, draft) = (self.clone(), reply.clone());
        let (sending_slot, starting) = (slot.clone(), new_keeper.clone());
        let plain_again = plain_again.clone();
        // The button keeps this, which mustn't keep the button.
        let (sending, button) = (buffer.clone(), send.downgrade());
        let (writing, to_full) = (text.downgrade(), full.clone());
        let (files, attaching) = (attachments.clone(), attach.clone());
        // Whom it goes to opens the full editor, or changes the Cc: not while
        // the reply goes out.
        let addressing: Vec<gtk::Widget> = recipients.iter().chain(&sender).cloned().collect();
        let sending_lock = lock.clone();
        let sending_signs = signs.downgrade();
        let (reply_secrecy, quoted) = (reply.secrecy.clone(), reply.quote.clone());
        let ids = ids.clone();
        let busy = Rc::new(Cell::new(false));
        // What is written moves to the box made in place of this one.
        let take: Take = {
            let (w, busy, slot) = (Rc::downgrade(self), busy.clone(), slot.clone());
            let (buffer, files, lock) = (buffer.clone(), attachments.clone(), lock.clone());
            let signs = signs.downgrade();
            Box::new(move || {
                let w = w.upgrade()?;
                if busy.get() || files.wait_for_pending(&w.toasts) {
                    return None;
                }
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                let mut begun = Begun {
                    text: text.to_string(),
                    files: files.files(),
                    from: from.borrow().clone(),
                    ..Begun::default()
                };
                let keeper = slot.replace(Keeper::new(&w.core));
                // One with a copy in Drafts has yet to take it out of there.
                if !begun.is_blank() || keeper.has_copy() {
                    begun.keeper = Some(keeper);
                } else {
                    keeper.close();
                }
                begun.locked = !begun.is_blank() && lock.secrecy().on;
                begun.unsigned = signs.upgrade().is_some_and(|signs| !signs.is_active());
                w.forget(std::slice::from_ref(&looked_after));
                Some(begun)
            })
        };
        place.take.replace(Some(take));
        let (copied, locked) = (copies.clone(), Rc::downgrade(&lock));
        place.chosen.replace(Some(Box::new(move || {
            copied.picked.get() || locked.upgrade().is_some_and(|lock| lock.is_chosen())
        })));
        let do_send = move |at: Option<i64>| {
            let (Some(button), Some(writing)) = (button.upgrade(), writing.upgrade()) else {
                return;
            };
            let body = sending
                .text(&sending.start_iter(), &sending.end_iter(), false)
                .to_string();
            // Files still being looked at come first, so a reply of only
            // a file says why it waits.
            if busy.get()
                || files.wait_for_pending(&w.toasts)
                || (body.trim().is_empty() && files.is_empty())
            {
                return;
            }
            // Nobody to answer, as in a thread of only one's own mail: the
            // full editor takes the reply, where someone can be added.
            if draft.to.trim().is_empty() {
                w.toasts.add_toast(adw::Toast::new(t(
                    "composer.status.addRecipientBeforeSending",
                )));
                to_full.emit_clicked();
                return;
            }
            // The next reply can be typed right away. Greyed out, the text would
            // lose the focus, and what is typed would go to the shortcuts.
            if button.has_focus() {
                writing.grab_focus();
            }
            // Until it leaves the box, the reply can't be changed or moved.
            busy.set(true);
            w.sends.set(w.sends.get() + 1);
            button.set_sensitive(false);
            writing.set_editable(false);
            to_full.set_sensitive(false);
            attaching.set_sensitive(false);
            for addressing in &addressing {
                addressing.set_sensitive(false);
            }
            files.set_locked(true);
            let mut draft = written().draft;
            let addressing = addressing.clone();
            let (lock, usual) = (sending_lock.clone(), reply_secrecy.clone());
            let signs = sending_signs.clone();
            let quote = quoted.clone();
            let (w, sending, button, writing, to_full, attaching, files, busy, ids) = (
                w.clone(),
                sending.clone(),
                button,
                writing,
                to_full.clone(),
                attaching.clone(),
                files.clone(),
                busy.clone(),
                ids.clone(),
            );
            let plain_again = plain_again.clone();
            let (done_with, replying) = (done_with.clone(), replying.clone());
            let (slot, starting) = (sending_slot.clone(), starting.clone());
            glib::spawn_future_local(async move {
                // A save under way comes first, and none crosses the send.
                let keeper = slot.borrow().clone();
                let ready = match w.sure_to_send_again(&keeper).await {
                    true => lock.ready().await,
                    false => Err(String::new()),
                };
                // The files as they are now, read again: one may have
                // changed since it was attached.
                let checked = match ready {
                    Ok(secrecy) => {
                        draft.secrecy = secrecy;
                        files.checked().await
                    }
                    Err(err) => Err(err),
                };
                // To send later, it leaves the box once that is arranged; to
                // send now, at once.
                let result = match (checked, at) {
                    (Ok(checked), Some(at)) => {
                        draft.attachments = checked;
                        // None crosses it.
                        let turn = keeper.turn().await;
                        let scheduled = w.schedule(draft.clone(), at).await;
                        scheduled.map(|()| Some(turn))
                    }
                    (Ok(checked), None) => {
                        draft.attachments = checked;
                        Ok(None)
                    }
                    (Err(err), _) => Err(err),
                };
                busy.set(false);
                writing.set_editable(true);
                to_full.set_sensitive(true);
                attaching.set_sensitive(true);
                for addressing in &addressing {
                    addressing.set_sensitive(true);
                }
                files.set_locked(false);
                let turn = match result {
                    Ok(turn) => turn,
                    Err(err) => {
                        // The reply stays in the box, to send again.
                        w.sends_kept.set(w.sends_kept.get() + 1);
                        w.sends.set(w.sends.get() - 1);
                        button.set_sensitive(true);
                        // Nothing to say when the user thought better of it.
                        if !err.is_empty() {
                            w.say(&because(t("compose.toast.sendFailed"), &err));
                        }
                        return;
                    }
                };
                // What is written next is another reply: emptying the box is
                // no change to this one.
                slot.replace(Keeper::new(&w.core));
                sending.set_text("");
                files.clear();
                if let Some(signs) = signs.upgrade() {
                    signs.set_active(true);
                }
                // The next reply goes to whom it usually does, as in Meron.
                if let Some(plain_again) = &plain_again {
                    plain_again();
                }
                lock.restart(usual);
                slot.replace(starting());
                if turn.is_none() {
                    w.send_reply(&ids, draft, &quote, keeper.clone());
                }
                let typing = writing.has_focus();
                if let Some(place) = &done_with {
                    place.answer(None);
                    // The box made in its place goes on with the focus.
                    if typing
                        && let Some(place) = place.place.upgrade()
                        && let Some(text) = hotkeys::named(place.upcast_ref(), hotkeys::QUICK_REPLY)
                    {
                        text.grab_focus();
                    }
                } else if let Some(place) = replying.upgrade() {
                    place.catch_up();
                }
                // Listed under Scheduled until it goes, not here.
                if let Some(turn) = turn {
                    w.say(t("scheduled.saved"));
                    w.outbox_changed();
                    if let Err(err) = keeper.end(&turn).await {
                        let (done, still) = (t("scheduled.title"), t("composer.draftStillThere"));
                        w.say(&because(&format!("{done}. {still}"), &err));
                    }
                    w.sends.set(w.sends.get() - 1);
                    return w.reload_quiet();
                }
                w.sends.set(w.sends.get() - 1);
            });
        };
        let (on_click, on_time) = (do_send.clone(), do_send);
        send.connect_clicked(move |_| on_click(None));
        // As in Meron, one menu for sending later and the full editor. The
        // times to send at take the place of its choices.
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .css_classes(["menu-list"])
            .build();
        let times = crate::outbox::send_times(self, &popover, move |at| on_time(Some(at)));
        let later = choice("alarm-symbolic", t("scheduled.sendLater"));
        later.set_visible(crate::outbox::can_send_later(self));
        send.bind_property("sensitive", &later, "sensitive")
            .sync_create()
            .build();
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 0);
        choices.append(&later);
        choices.append(&full);
        let views = gtk::Stack::builder()
            .vhomogeneous(false)
            .hhomogeneous(false)
            .build();
        views.add_named(&choices, Some("choices"));
        views.add_named(&times, Some("times"));
        popover.set_child(Some(&views));
        let shown = views.downgrade();
        popover.connect_show(move |_| {
            if let Some(views) = shown.upgrade() {
                views.set_visible_child_name("choices");
            }
        });
        let shown = views.downgrade();
        later.connect_clicked(move |_| {
            if let Some(views) = shown.upgrade() {
                views.set_visible_child_name("times");
            }
        });
        let closing = popover.downgrade();
        full.connect_clicked(move |_| {
            if let Some(popover) = closing.upgrade() {
                popover.popdown();
            }
        });
        let actions = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(t("chat.moreActions"))
            .valign(gtk::Align::Center)
            .direction(gtk::ArrowType::Up)
            .popover(&popover)
            .css_classes(["flat", "circular"])
            .build();
        let w = Rc::downgrade(self);
        crate::forms::submit_on_enter(&card, &send, move || {
            w.upgrade().is_some_and(|w| w.prefs.enter_sends())
        });

        // As in Meron: the text has the box's whole width, and the buttons a
        // line of their own below it, with whom the reply goes to against
        // the send button.
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.add_css_class("reply-bar");
        bar.append(&attach);
        bar.append(&actions);
        let [sign, padlock] = lock.buttons();
        bar.append(padlock);
        bar.append(sign);
        bar.append(&signs);
        if let Some(sender) = &sender {
            bar.append(sender);
        }
        let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        gap.set_hexpand(true);
        bar.append(&gap);
        if let Some(recipients) = &recipients {
            bar.append(recipients);
        }
        bar.append(&send);
        if let Some(message) = chosen {
            card.append(&chosen_strip(message, place));
        }
        card.append(attachments.widget());
        card.append(&scroll);
        card.append(lock.notes());
        card.append(&bar);
        attachments.accept_own_drops(&card, &self.toasts);
        place.files.replace(Some(attachments.downgrade()));
        // Now that all that follows it is there.
        buffer.set_text(&begun.text);
        can_send();
        card
    }
}

/// The addresses `account` sends from, empty for its own, each as it is shown:
/// with its name, and what it goes out through when not the account's server.
fn identities(account: &Value, accounts: &[Value]) -> Vec<(String, String)> {
    let named = |name: &str, email: &str| crate::compose::named_address(name, email);
    let own_name = str_of(account, "sender_name");
    let own = named(&own_name, &str_of(account, "email"));
    let aliases = account["aliases"].as_array().into_iter().flatten();
    let aliases = aliases.map(|alias| {
        let email = str_of(alias, "email");
        let name = match str_of(alias, "name") {
            name if name.trim().is_empty() => own_name.clone(),
            name => name,
        };
        let mut shown = named(&name, &email);
        if let Some(through) = crate::account_settings::through(alias, accounts) {
            let via = tf("composer.fields.sendsVia", &[("account", &through)]);
            shown = format!("{shown} · {via}");
        }
        (email, shown)
    });
    std::iter::once((String::new(), own))
        .chain(aliases)
        .collect()
}

/// The address a quick reply goes out from, opening a menu of the others, and
/// what goes back to the `usual` one. None with a single address, as in Meron.
/// `from` is the one chosen.
fn sender_line(
    identities: Vec<(String, String)>,
    usual: &str,
    from: Rc<RefCell<Option<String>>>,
    chosen: impl Fn() + 'static,
) -> Option<(gtk::Widget, Rc<dyn Fn()>)> {
    if identities.len() < 2 {
        return None;
    }
    let shown = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "dim-label"])
        .build();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::builder()
        .child(&list)
        .has_arrow(false)
        .css_classes(["menu-list"])
        .build();
    let button = gtk::MenuButton::builder()
        .child(&shown)
        .popover(&popover)
        .direction(gtk::ArrowType::Up)
        .valign(gtk::Align::Center)
        .tooltip_text(t("composer.actions.chooseSendAddress"))
        .css_classes(["flat", "recipients"])
        .build();
    let mut items = Vec::new();
    for (address, name) in identities {
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&check);
        row.append(&label(&name, &[]));
        let item = gtk::Button::builder()
            .child(&row)
            .css_classes(["flat"])
            .build();
        list.append(&item);
        items.push((item, address, name, check));
    }
    let show: Rc<dyn Fn()> = {
        let (from, usual) = (from.clone(), usual.to_string());
        let lines: Vec<_> = items
            .iter()
            .map(|(_, address, name, check)| (address.clone(), name.clone(), check.clone()))
            .collect();
        Rc::new(move || {
            let now = from.borrow().clone().unwrap_or_else(|| usual.clone());
            for (address, name, check) in &lines {
                let is_it = address.eq_ignore_ascii_case(&now);
                check.set_opacity(if is_it { 1.0 } else { 0.0 });
                if is_it {
                    shown.set_markup(&format!(
                        "<b>{}</b> {}",
                        glib::markup_escape_text(t("composer.fields.from")),
                        glib::markup_escape_text(name)
                    ));
                }
            }
        })
    };
    show();
    let chosen = Rc::new(chosen);
    for (item, address, ..) in items {
        let (from, show, chosen) = (from.clone(), show.clone(), chosen.clone());
        let menu = popover.downgrade();
        item.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
            from.replace(Some(address.clone()));
            show();
            chosen();
        });
    }
    let usual_again: Rc<dyn Fn()> = Rc::new(move || {
        from.take();
        show();
    });
    Some((button.upcast(), usual_again))
}

/// The message a quick reply answers, over its text: who wrote it, how it
/// begins, and a way back to answering the conversation.
fn chosen_strip(message: &Value, place: &Rc<ReplyBox>) -> gtk::Box {
    let line = if message["crypto"]["encrypted"] == true {
        t("crypto.encryptedNotQuoted").to_string()
    } else {
        let body = str_of(&crate::compose::without_quoted_tail(message), "body");
        let start: String = body.chars().take(400).collect();
        match start.split_whitespace().collect::<Vec<_>>().join(" ") {
            blank if blank.is_empty() => str_of(message, "subject"),
            start => start,
        }
    };
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    words.append(&label(
        &sender_name(message),
        &["caption-heading", "accent"],
    ));
    words.append(&label(&line, &["caption", "dim-label"]));
    let cancel = round_button("window-close-symbolic", t("buttons.cancel"));
    cancel.set_valign(gtk::Align::Center);
    let place = Rc::downgrade(place);
    cancel.connect_clicked(move |_| {
        if let Some(place) = place.upgrade() {
            place.answer(None);
        }
    });
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    strip.add_css_class("reply-chosen");
    strip.append(&gtk::Image::from_icon_name("mail-reply-sender-symbolic"));
    strip.append(&words);
    strip.append(&cancel);
    strip
}

/// Wait until `view` was on screen, in a window in use, for `seconds` in a
/// row. False when it goes away before.
pub(super) async fn looked_at(view: gtk::Box, seconds: u32) -> bool {
    let shown = view.downgrade();
    // Only what shows it keeps it from here.
    drop(view);
    let mut left = seconds;
    while left > 0 {
        glib::timeout_future_seconds(1).await;
        let Some(view) = shown.upgrade().filter(|view| view.root().is_some()) else {
            return false;
        };
        let in_use = view
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|window| window.is_active());
        left = if view.is_mapped() && in_use {
            left - 1
        } else {
            seconds
        };
    }
    true
}

/// Whether a quick reply in `widget` has something not yet sent.
pub fn has_unsent_reply(widget: &gtk::Widget) -> bool {
    if widget.has_css_class(UNSENT) {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if has_unsent_reply(&widget) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

/// Whether `widget` is in a quick reply with nothing in it yet, which Esc on
/// the board may close, as Meron does: there is nothing to lose.
pub fn in_empty_reply(widget: &gtk::Widget) -> bool {
    let mut at = Some(widget.clone());
    while let Some(widget) = at {
        if widget.has_css_class("quick-reply") {
            return !widget.has_css_class(UNSENT);
        }
        // A chat keeps what is written in it.
        if widget.has_css_class("chat-pane") {
            return true;
        }
        at = widget.parent();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reply_to_everyone_can_be_one_to_the_sender_alone() {
        let extras = vec!["bo@b.test".to_string(), "cy@b.test".to_string()];
        let copies = Copies::new(extras.clone(), true);
        assert_eq!(copies.now(), extras);
        assert!(!copies.picked.get());
        copies.set_all(false);
        assert!(copies.now().is_empty() && copies.picked.get());
        // Only that one reply.
        copies.start_over();
        assert_eq!(copies.now(), extras);
        assert!(!copies.picked.get());
    }

    #[test]
    fn a_reply_to_the_sender_copies_in_who_is_picked() {
        let extras = vec!["bo@b.test".to_string(), "cy@b.test".to_string()];
        let copies = Copies::new(extras.clone(), false);
        assert!(copies.now().is_empty());
        copies.add(&extras[1]);
        copies.add(&extras[1]);
        assert_eq!(copies.now(), extras[1..]);
        assert!(copies.picked.get() && !copies.has(&extras[0]));
        copies.set_all(true);
        assert_eq!(copies.now(), extras);
        copies.start_over();
        assert!(copies.now().is_empty());
    }

    #[test]
    fn a_reply_copies_in_whom_the_account_always_does() {
        let account = json!({ "compose_defaults": {
            "reply_to": "team@a.test",
            "cc": "Records <records@a.test>, bo@b.test",
            "bcc": "archive@a.test, dee@b.test",
        }});
        let reply = Draft {
            cc: "cy@b.test".into(),
            ..Draft::to("Bo <BO@b.test>")
        };
        let defaults = Defaults::of(&account);
        let plain = addressed(&reply, &[], &defaults);
        assert_eq!(plain.to, "Bo <BO@b.test>");
        assert_eq!(plain.cc, "cy@b.test, Records <records@a.test>");
        assert_eq!(plain.bcc, "archive@a.test, dee@b.test");
        assert_eq!(plain.reply_to, "team@a.test");
        // Those Reply All would add, one hidden from the rest excepted.
        assert!(plain.goes_to("Dee <DEE@b.test>") && !plain.goes_to("eve@b.test"));
        let wide = addressed(&reply, &["eve@b.test".into()], &defaults);
        assert_eq!(wide.cc, "cy@b.test, eve@b.test, Records <records@a.test>");
        assert_eq!(addressed(&reply, &[], &Defaults::default()), reply);
    }

    #[test]
    fn a_reply_offers_every_address_of_its_account() {
        let account = json!({
            "id": "ann", "email": "ann@a.test", "sender_name": "Ann",
            "aliases": [
                { "email": "sales@a.test", "name": "Sales" },
                { "email": "desk@a.test", "smtp": { "host": "smtp.b.test" } },
            ],
        });
        let offered = identities(&account, std::slice::from_ref(&account));
        let addresses: Vec<&str> = offered.iter().map(|(from, _)| from.as_str()).collect();
        assert_eq!(addresses, ["", "sales@a.test", "desk@a.test"]);
        assert_eq!(offered[0].1, "Ann <ann@a.test>");
        assert_eq!(offered[1].1, "Sales <sales@a.test>");
        assert!(offered[2].1.starts_with("Ann <desk@a.test> · "));
        assert!(offered[2].1.contains("smtp.b.test"));
    }
}
