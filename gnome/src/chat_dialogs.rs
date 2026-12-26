//! The dialogs about chats: signing in to a service, having a device
//! verified, beginning a chat, who is in one, and where a message goes on to.

use super::chats::{self, ChatKey, can_compare, key_of, or_unknown, service_name};
use super::{Window, ask, label, scrolled, str_of};
use crate::sync_setup::qr_code;
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_secs(1);
/// How long typing has to pause before members are looked for.
const PAUSE: Duration = Duration::from_millis(250);

fn note(text: &str, classes: &[&str]) -> gtk::Label {
    let note = label(text, classes);
    note.set_wrap(true);
    note.set_ellipsize(gtk::pango::EllipsizeMode::None);
    note
}

fn pill(name: &str, main: bool) -> gtk::Button {
    let button = gtk::Button::builder()
        .label(name)
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    if main {
        button.add_css_class("suggested-action");
    }
    button
}

fn clear(place: &gtk::Box) {
    // An entry that goes while it is typed in is left first.
    if let Some(root) = place.root() {
        root.set_focus(None::<&gtk::Widget>);
    }
    while let Some(old) = place.first_child() {
        place.remove(&old);
    }
}

/// What a row of an account does.
type Act = Rc<dyn Fn(&Rc<Window>)>;

/// A dialog with nothing in it yet, and the place for what is.
fn shell(title: &str) -> (adw::Dialog, gtk::Box) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    body.set_width_request(372);
    body.set_margin_top(6);
    body.set_margin_bottom(24);
    body.set_margin_start(24);
    body.set_margin_end(24);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    view.set_content(Some(&scroll));
    let dialog = adw::Dialog::builder()
        .title(title)
        // Each step has a height of its own.
        .follows_content_size(true)
        .child(&view)
        .build();
    (dialog, body)
}

/// One line to fill in, whose button `send`s it.
fn answer_form(
    title: &str,
    secret: bool,
    action: &str,
    busy: bool,
    send: impl Fn(String) + 'static,
) -> gtk::Box {
    let entry: adw::EntryRow = if secret {
        adw::PasswordEntryRow::builder()
            .title(title)
            .build()
            .upcast()
    } else {
        adw::EntryRow::builder().title(title).build()
    };
    let group = adw::PreferencesGroup::new();
    group.add(&entry);
    let button = pill(action, true);
    button.set_sensitive(false);
    let ready = button.clone();
    entry.connect_changed(move |entry| ready.set_sensitive(!entry.text().trim().is_empty()));
    let pressed = button.clone();
    entry.connect_entry_activated(move |_| {
        if pressed.is_sensitive() {
            pressed.emit_clicked();
        }
    });
    let typed = entry.downgrade();
    button.connect_clicked(move |_| {
        if let Some(entry) = typed.upgrade() {
            send(entry.text().to_string());
        }
    });
    let form = gtk::Box::new(gtk::Orientation::Vertical, 14);
    form.append(&group);
    form.append(&button);
    form.set_sensitive(!busy);
    entry.connect_map(|entry| {
        entry.grab_focus();
    });
    form
}

/// What an answer is called, and what to say if the service asks for it again.
fn field_of(step: &Value) -> Option<(&'static str, &'static str)> {
    Some(match step["kind"].as_str()? {
        // Asked for as a code, which it isn't to the user.
        "code" if step["detail"] == "recovery" => {
            ("Recovery Key", "That recovery key isn’t right.")
        }
        "server" => (
            "Homeserver or Matrix ID",
            "There is no Matrix server by that name.",
        ),
        "username" => ("Username", "Enter your username."),
        "browser" => (
            "Address of the Last Page",
            "That address isn’t from the end of signing in.",
        ),
        "phone" => ("Phone Number", "That isn’t a valid phone number."),
        "code" => ("Code", "That code isn’t right."),
        "password" => ("Password", "That password isn’t right."),
        _ => return None,
    })
}

/// What to know before answering a step of signing in.
fn step_note(service: &str, step: &Value) -> String {
    let (name, detail) = (service_name(service), str_of(step, "detail"));
    match step["kind"].as_str().unwrap_or_default() {
        "phone" => "With the country code, as in +1 555 0100.".to_string(),
        "server" => "Where your account is, as in matrix.org, or your full ID, as in \
                     @you:example.org."
            .to_string(),
        "username" => "Your name on this server.".to_string(),
        "browser" => "If that page ends in an error, paste its address here.".to_string(),
        "code" => match detail.as_str() {
            "app" => "Telegram sent a code to your other devices.",
            "sms" => "A code was sent to your phone in a text message.",
            "call" => "You will get a call with the code.",
            "email" => "A code was sent to your email address.",
            "recovery" => {
                "Your account keeps older messages locked. Enter its recovery key, or the \
                 passphrase for it, to read them here and to have others trust Meron with new \
                 ones. In Element it is under Settings → Encryption."
            }
            _ => "Enter the code you were sent.",
        }
        .to_string(),
        "password" => {
            let mut says = if service == "matrix" {
                format!("The password of your {name} account.")
            } else {
                format!(
                    "Almost done. Enter your {name} two-step verification password: the one you \
                     set in {name}, not a login code."
                )
            };
            if !detail.is_empty() {
                says.push_str(&format!(" Hint: {detail}"));
            }
            says
        }
        _ => String::new(),
    }
}

fn resend_text(left: u64) -> String {
    match left {
        0 => "Send Another Code".to_string(),
        left => format!("Send Another Code in {left} s"),
    }
}

/// What a service's names for the failures people meet here mean.
fn failure_text(error: &str) -> String {
    let known = [
        (
            "CODE_EXPIRED",
            "That code has expired. Ask for another one.",
        ),
        (
            "SEND_CODE_UNAVAILABLE",
            "There is no other way left to send you a code. Try again later.",
        ),
        ("FLOOD", "Too many tries. Wait a while, then try again."),
        ("NUMBER_BANNED", "The service has banned this phone number."),
    ];
    let known = known.iter().find(|(name, _)| error.contains(name));
    known.map_or(error, |(_, says)| says).to_string()
}

/// Signing in to a service, step by step. Closing the dialog gives it up.
struct SignIn {
    w: Rc<Window>,
    service: String,
    dialog: adw::Dialog,
    body: gtk::Box,
    attempt: RefCell<String>,
    step: RefCell<Value>,
    /// When the service would send another code.
    resend_at: Cell<Option<Instant>>,
    error: RefCell<String>,
    /// Whether the error is more than a wrong answer.
    broken: Cell<bool>,
    busy: Cell<bool>,
    /// Counts what was asked, so that a late answer to something earlier is
    /// dropped.
    turn: Cell<u64>,
    /// The page to sign in on opens by itself, once.
    opened: RefCell<String>,
}

impl SignIn {
    fn next_turn(&self) -> u64 {
        self.turn.set(self.turn.get() + 1);
        self.turn.get()
    }

    async fn ask(&self, params: Value) -> Result<Value, String> {
        self.w.core.call("chat.signIn", params).await
    }

    fn give_up(&self, attempt: String) {
        if attempt.is_empty() {
            return;
        }
        let w = self.w.clone();
        glib::spawn_future_local(async move {
            let params = json!({ "input": "cancel", "attempt": attempt });
            let _ = w.core.call("chat.signIn", params).await;
        });
    }

    fn start(self: &Rc<Self>) {
        self.give_up(self.attempt.take());
        let turn = self.next_turn();
        self.step.take();
        self.error.take();
        self.broken.set(false);
        self.busy.set(false);
        self.opened.take();
        self.draw();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let params = json!({ "input": "start", "service": this.service });
            let next = this.ask(params).await;
            if this.turn.get() != turn {
                if let Ok(next) = next {
                    this.give_up(str_of(&next, "attempt"));
                }
                return;
            }
            match next {
                Ok(next) => this.advance(next).await,
                Err(err) => {
                    this.error.replace(failure_text(&err));
                    this.draw();
                }
            }
        });
    }

    async fn advance(self: &Rc<Self>, next: Value) {
        if next["kind"] == "done" {
            self.attempt.take();
            self.next_turn();
            self.w.reload_chats().await;
            self.dialog.close();
            self.w.show_chats_of(&str_of(&next, "attempt"));
            return;
        }
        self.attempt.replace(str_of(&next, "attempt"));
        // Drawn anew, it would lose what is being typed.
        if *self.step.borrow() != next || !self.error.borrow().is_empty() || self.busy.get() {
            self.step.replace(next.clone());
            let wait = next["resend_after"].as_u64().map(Duration::from_secs);
            self.resend_at.set(wait.map(|wait| Instant::now() + wait));
            self.busy.set(false);
            self.draw();
        }
        if next["kind"] == "browser" {
            let page = str_of(&next, "detail");
            if *self.opened.borrow() != page {
                super::open_uri(&self.w.window, &page);
                self.opened.replace(page);
            }
        }
        if matches!(next["kind"].as_str(), Some("qr" | "browser")) {
            self.poll();
        }
    }

    /// Ask whether the code on screen was scanned, or the page is done with;
    /// a code is also replaced now and then.
    fn poll(self: &Rc<Self>) {
        let (this, turn) = (self.clone(), self.next_turn());
        glib::spawn_future_local(async move {
            glib::timeout_future(POLL).await;
            if this.turn.get() != turn {
                return;
            }
            let attempt = this.attempt.borrow().clone();
            let next = this
                .ask(json!({ "input": "poll", "attempt": attempt }))
                .await;
            if this.turn.get() != turn {
                return;
            }
            match next {
                Ok(next) => {
                    if next["kind"] != this.step.borrow()["kind"] {
                        this.error.take();
                    }
                    // A wrong address stays said while the page is waited for.
                    if *this.step.borrow() == next {
                        return this.poll();
                    }
                    Box::pin(this.advance(next)).await;
                }
                Err(err) => {
                    this.error.replace(failure_text(&err));
                    this.broken.set(true);
                    this.draw();
                }
            }
        });
    }

    fn answer(self: &Rc<Self>, input: &str, value: &str) {
        let turn = self.next_turn();
        self.error.take();
        self.broken.set(false);
        self.busy.set(true);
        self.body.set_sensitive(false);
        let attempt = self.attempt.borrow().clone();
        let params = json!({ "input": input, "attempt": attempt, "value": value });
        let resent = input == "resend";
        let this = self.clone();
        glib::spawn_future_local(async move {
            let next = this.ask(params).await;
            if this.turn.get() != turn {
                return;
            }
            match next {
                Ok(next) => {
                    let asked = field_of(&this.step.borrow());
                    let same =
                        next["kind"] == this.step.borrow()["kind"] && field_of(&next) == asked;
                    if same && !resent {
                        let unknown = "This way of signing in isn’t supported yet.";
                        let wrong = asked.map_or(unknown, |(_, wrong)| wrong);
                        this.error.replace(wrong.to_string());
                    }
                    this.advance(next).await;
                }
                Err(err) => {
                    this.error.replace(failure_text(&err));
                    this.broken.set(true);
                    this.busy.set(false);
                    this.draw();
                }
            }
        });
    }

    /// A button to have another code sent, once the service would.
    fn offer_another_code(self: &Rc<Self>, at: Instant) {
        let button = self.other(&resend_text(0), |this| this.answer("resend", ""));
        let button = button.downgrade();
        let count = move || {
            let Some(button) = button.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let left = at.saturating_duration_since(Instant::now());
            let left = left.as_millis().div_ceil(1000) as u64;
            button.set_label(&resend_text(left));
            button.set_sensitive(left == 0);
            if left == 0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        };
        if count() == glib::ControlFlow::Continue {
            glib::timeout_add_local(Duration::from_millis(250), count);
        }
    }

    /// A button for another way on.
    fn other(self: &Rc<Self>, name: &str, run: impl Fn(&Rc<SignIn>) + 'static) -> gtk::Button {
        let button = pill(name, false);
        button.add_css_class("flat");
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                run(&this);
            }
        });
        self.body.append(&button);
        button
    }

    fn draw(self: &Rc<Self>) {
        clear(&self.body);
        self.body.set_sensitive(true);
        let step = self.step.borrow().clone();
        let error = self.error.borrow().clone();
        let kind = str_of(&step, "kind");
        if step.is_null() && error.is_empty() {
            let spinner = adw::Spinner::new();
            spinner.set_size_request(32, 32);
            self.body.append(&spinner);
            let says = format!("Connecting to {}…", service_name(&self.service));
            let says = label(&says, &["dim-label"]);
            says.set_halign(gtk::Align::Center);
            self.body.append(&says);
        }
        if kind == "qr" {
            self.body.append(&note(
                if self.service == "signal" {
                    "On your phone, open Signal, then Settings → Linked devices → Link new \
                     device, and scan this."
                } else {
                    "On your phone, open Telegram, then Settings → Devices → Add Device, and \
                     scan this."
                },
                &[],
            ));
            match qr_code(&str_of(&step, "detail"), "Sign-in code as a QR code") {
                Some(code) => self.body.append(&code),
                None => self
                    .body
                    .append(&note("The code is too long to show.", &["error"])),
            }
        }
        if kind == "browser" {
            let says = "Sign in on the page that opens in your browser, then come back here.";
            self.body.append(&note(says, &[]));
            let page = str_of(&step, "detail");
            self.other("Open the Page", move |this| {
                super::open_uri(&this.w.window, &page)
            });
        }
        if let Some((title, _)) = field_of(&step) {
            self.body
                .append(&note(&step_note(&self.service, &step), &[]));
            let recovery = step["detail"] == "recovery" && kind == "code";
            let secret = recovery || kind == "password";
            let input = if kind == "browser" { "callback" } else { &kind }.to_string();
            let weak = Rc::downgrade(self);
            self.body
                .append(&answer_form(title, secret, "Next", false, move |value| {
                    if let Some(this) = weak.upgrade() {
                        this.answer(&input, &value);
                    }
                }));
            if recovery {
                self.other("Go On Without It", |this| this.answer("code", ""));
            }
        } else if step.is_object() && kind != "qr" {
            let says = "This way of signing in isn’t supported yet.";
            self.body.append(&note(says, &["dim-label"]));
        }
        if !error.is_empty() {
            self.body.append(&note(&error, &["error"]));
        }
        if let Some(at) = self.resend_at.get().filter(|_| kind == "code") {
            self.offer_another_code(at);
        }
        if step["browser"] == true {
            self.other("Sign In with the Browser", |this| {
                this.answer("browser", "")
            });
        }
        if kind == "phone" {
            self.other("Use a QR Code", |this| this.answer("qr", ""));
        }
        if kind == "qr" && self.service == "telegram" && error.is_empty() {
            self.other("Use a Phone Number", |this| this.start());
        }
        if !error.is_empty() && (step.is_null() || kind == "qr") {
            self.other("Try Again", |this| this.start());
        } else if self.broken.get() {
            self.other("Start Over", |this| this.start());
        }
    }
}

/// Having other devices, and other people's, trust this one.
struct Verify {
    w: Rc<Window>,
    account: String,
    /// Whether it is to be verified, or only its older messages unlocked.
    /// Kept, as entering the key changes it.
    comparing: bool,
    asked: bool,
    dialog: adw::Dialog,
    body: gtk::Box,
    step: RefCell<Value>,
    error: RefCell<String>,
    busy: Cell<bool>,
    turn: Cell<u64>,
}

impl Verify {
    fn is_running(&self) -> bool {
        matches!(
            self.step.borrow()["kind"].as_str(),
            Some("waiting" | "compare" | "confirming")
        )
    }

    fn send(self: &Rc<Self>, input: &'static str, value: &str) {
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        if input != "poll" {
            self.busy.set(true);
            self.body.set_sensitive(false);
        }
        let params = json!({ "account_id": self.account, "input": input, "value": value });
        let this = self.clone();
        glib::spawn_future_local(async move {
            let next = this.w.core.call("chat.verify", params).await;
            if this.turn.get() != turn {
                return;
            }
            let asked = this.busy.replace(false);
            let (error, changed) = match next {
                Ok(next) => {
                    let changed = *this.step.borrow() != next;
                    this.step.replace(next);
                    (String::new(), changed)
                }
                Err(err) => (err, false),
            };
            let said = this.error.replace(error.clone());
            if asked || changed || said != error {
                this.draw();
            }
            if this.is_running() {
                glib::timeout_future(POLL).await;
                if this.turn.get() == turn {
                    this.send("poll", "");
                }
            }
        });
    }

    fn button(self: &Rc<Self>, name: &str, main: bool, run: fn(&Rc<Verify>)) -> gtk::Button {
        let button = pill(name, main);
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                run(&this);
            }
        });
        button
    }

    fn draw(self: &Rc<Self>) {
        clear(&self.body);
        self.body.set_sensitive(true);
        let step = self.step.borrow().clone();
        let says = |text: &str| self.body.append(&note(text, &[]));
        match step["kind"].as_str().unwrap_or_default() {
            "waiting" => says("Waiting for the other device. Accept the request there."),
            "confirming" => says("Now confirm on the other device."),
            "compare" => {
                says("Does the other device show the same, in the same order?");
                let line = adw::WrapBox::builder()
                    .child_spacing(12)
                    .line_spacing(12)
                    .align(0.5)
                    .build();
                for emoji in step["emoji"].as_array().into_iter().flatten() {
                    let one = gtk::Box::new(gtk::Orientation::Vertical, 4);
                    one.set_size_request(72, -1);
                    let symbol = gtk::Label::new(Some(&str_of(emoji, "symbol")));
                    symbol.add_css_class("title-1");
                    one.append(&symbol);
                    let name = gtk::Label::new(Some(&str_of(emoji, "name")));
                    name.add_css_class("caption");
                    one.append(&name);
                    line.append(&one);
                }
                self.body.append(&line);
                let answers = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                answers.set_halign(gtk::Align::Center);
                answers.append(&self.button("They Don’t Match", false, |this| {
                    this.send("different", "")
                }));
                answers.append(&self.button("They Match", true, |this| this.send("same", "")));
                self.body.append(&answers);
            }
            "done" => {
                says("This device is verified. Older messages open as their keys arrive.");
                self.body.append(&self.button("Close", true, |this| {
                    this.dialog.close();
                }));
            }
            kind => self.draw_choices(kind, &str_of(&step, "detail")),
        }
        let error = self.error.borrow().clone();
        if !error.is_empty() {
            self.body.append(&note(&error, &["error"]));
        }
    }

    fn draw_choices(self: &Rc<Self>, kind: &str, detail: &str) {
        let says = |text: &str, classes: &[&str]| self.body.append(&note(text, classes));
        if kind == "cancelled" {
            says(&format!("Verification was cancelled. {detail}"), &["error"]);
        } else if kind == "unlocked" {
            says(
                "Older messages open as their keys arrive. This device is still not verified: \
                 the recovery key has nothing to verify it with.",
                &[],
            );
        }
        if self.comparing {
            says(
                if self.asked {
                    "Another device you are signed in on asks to compare emoji. If that isn’t \
                     you, decline."
                } else {
                    "Compare emoji with another device you are signed in on, such as Element on \
                     your phone."
                },
                &[],
            );
            let compare = self.button("Compare Emoji", true, |this| this.send("start", ""));
            self.body.append(&compare);
            if self.asked {
                self.body.append(&self.button("Decline", false, |this| {
                    this.decline();
                    this.dialog.close();
                }));
            }
            self.body
                .append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        says(
            if self.comparing {
                "Or enter the recovery key of your account, or the passphrase for it."
            } else {
                "Enter the recovery key of your account, or the passphrase for it."
            },
            &[],
        );
        let weak = Rc::downgrade(self);
        self.body.append(&answer_form(
            "Recovery Key",
            true,
            "Use Recovery Key",
            false,
            move |key| {
                if let Some(this) = weak.upgrade() {
                    this.send("key", &key);
                }
            },
        ));
        if kind == "wrong_key" {
            says("That recovery key isn’t right.", &["error"]);
        }
    }

    /// The other device shouldn't be left waiting.
    fn decline(&self) {
        let w = self.w.clone();
        let params = json!({ "account_id": self.account, "input": "cancel", "value": "" });
        glib::spawn_future_local(async move {
            let _ = w.core.call("chat.verify", params).await;
        });
    }
}

/// A list to pick from, as in the dialogs of members and of chats.
fn picking_list() -> (gtk::SearchEntry, gtk::ListBox, gtk::Label) {
    let search = gtk::SearchEntry::new();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["thread-list"])
        .build();
    let state = note("Loading…", &["dim-label"]);
    (search, list, state)
}

/// The dialog of such a list: tall, with the search on top.
fn picking_dialog(
    title: &str,
    search: &gtk::SearchEntry,
    list: &gtk::ListBox,
    state: &gtk::Label,
) -> adw::Dialog {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let top = gtk::Box::new(gtk::Orientation::Vertical, 8);
    top.set_margin_start(12);
    top.set_margin_end(12);
    top.append(search);
    top.append(state);
    body.append(&top);
    let scroll = scrolled(list);
    scroll.set_vexpand(true);
    body.append(&scroll);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(420)
        .content_height(560)
        .child(&view)
        .build();
    // The search keeps Escape to itself.
    let closing = dialog.downgrade();
    search.connect_stop_search(move |_| {
        if let Some(dialog) = closing.upgrade() {
            dialog.close();
        }
    });
    dialog
}

impl Window {
    /// A line of such a list: an avatar, a name and what is said of it.
    fn picking_row(&self, avatar: &adw::Avatar, name: &str, below: &str) -> gtk::ListBoxRow {
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_valign(gtk::Align::Center);
        words.append(&label(name, &[]));
        if !below.is_empty() {
            words.append(&label(below, &["caption", "dim-label"]));
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        line.append(avatar);
        line.append(&words);
        gtk::ListBoxRow::builder().child(&line).build()
    }

    // feature: chat.accounts
    /// Sign in to an account on `service`.
    pub fn add_chat_account(self: &Rc<Self>, service: &str) {
        let title = format!("Add {} Account", service_name(service));
        let (dialog, body) = shell(&title);
        let this = Rc::new(SignIn {
            w: self.clone(),
            service: service.to_string(),
            dialog: dialog.clone(),
            body,
            attempt: RefCell::default(),
            step: RefCell::default(),
            resend_at: Cell::new(None),
            error: RefCell::default(),
            broken: Cell::new(false),
            busy: Cell::new(false),
            turn: Cell::new(0),
            opened: RefCell::default(),
        });
        this.start();
        let held = RefCell::new(Some(this));
        dialog.connect_closed(move |_| {
            if let Some(this) = held.take() {
                this.next_turn();
                this.give_up(this.attempt.take());
            }
        });
        dialog.present(Some(&self.front()));
    }

    // feature: chat.verify
    pub fn verify_chat_account(self: &Rc<Self>, id: &str) {
        let Some(account) = self.chats.account(id) else {
            return;
        };
        let comparing = can_compare(&account);
        let (dialog, body) = shell(if comparing {
            "Verify This Device"
        } else {
            "Unlock Older Messages"
        });
        let this = Rc::new(Verify {
            w: self.clone(),
            account: id.to_string(),
            comparing,
            asked: account["trust"] == "asked",
            dialog: dialog.clone(),
            body,
            step: RefCell::new(json!({ "kind": "idle" })),
            error: RefCell::default(),
            busy: Cell::new(false),
            turn: Cell::new(0),
        });
        this.draw();
        let held = RefCell::new(Some(this));
        dialog.connect_closed(move |_| {
            if let Some(this) = held.take() {
                this.turn.set(this.turn.get() + 1);
                let done = this.step.borrow()["kind"] == "done";
                if this.is_running() || (this.busy.get() && !done) {
                    this.decline();
                }
                this.w.load_chats();
            }
        });
        dialog.present(Some(&self.front()));
    }

    // feature: chat.join
    /// Write to somebody, or join a group.
    pub fn join_chat(self: &Rc<Self>) {
        let accounts: Vec<Value> = {
            let accounts = self.chats.accounts.borrow();
            let able = accounts.iter().filter(|one| one["can_join"] == true);
            able.cloned().collect()
        };
        if accounts.is_empty() {
            return;
        }
        let hint = |account: &Value| match account["service"].as_str() {
            Some("telegram") => {
                "A @username, a phone number with its country code, or a t.me link."
            }
            Some("signal") => "A username with its number, as in ada.42.",
            Some("matrix") => {
                "A person, as in @ada:example.org, a room, as in #room:example.org, or a link."
            }
            _ => "",
        };
        let listed = self.chats.listed_account();
        let at = accounts
            .iter()
            .position(|one| Some(&one["id"]) == listed.as_ref().map(|listed| &listed["id"]))
            .unwrap_or_default();
        let names: Vec<String> = accounts
            .iter()
            .map(|one| {
                let service = str_of(one, "service");
                format!("{} ({})", str_of(one, "name"), service_name(&service))
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let account = adw::ComboRow::builder()
            .title("Account")
            .model(&gtk::StringList::new(&names))
            .selected(at as u32)
            .visible(accounts.len() > 1)
            .build();
        let address = adw::EntryRow::builder().title("Address or Link").build();
        let group = adw::PreferencesGroup::builder()
            .description(format!(
                "Write to somebody, or join a group. {}",
                hint(&accounts[at])
            ))
            .build();
        group.add(&account);
        group.add(&address);
        let (about, all) = (group.downgrade(), accounts.clone());
        account.connect_selected_notify(move |row| {
            if let (Some(group), Some(one)) = (about.upgrade(), all.get(row.selected() as usize)) {
                let says = format!("Write to somebody, or join a group. {}", hint(one));
                group.set_description(Some(&says));
            }
        });
        let (w, typed, picked) = (self.clone(), address.downgrade(), account.downgrade());
        let (dialog, done) = crate::feeds::form("New Chat", "Continue", &[&group], move || {
            let at = picked.upgrade().map_or(0, |row| row.selected()) as usize;
            let account = accounts.get(at).map(|one| str_of(one, "id"));
            let address = typed.upgrade().map(|entry| entry.text().to_string());
            let w = w.clone();
            async move {
                let account = account.unwrap_or_default();
                let params =
                    json!({ "account_id": account, "address": address.unwrap_or_default() });
                let joined = w.core.call("chat.join", params).await?;
                w.reload_chats().await;
                match joined["chat_id"].as_i64().unwrap_or_default() {
                    0 => w.say("Joined. Its chats that you are in are listed under it."),
                    chat => w.open_chat(&(account, chat), 0),
                }
                Ok(())
            }
        });
        done.set_sensitive(false);
        let ready = done.clone();
        address.connect_changed(move |entry| {
            ready.set_sensitive(!entry.text().trim().is_empty());
        });
        address.connect_entry_activated(move |_| {
            if done.is_sensitive() {
                done.emit_clicked();
            }
        });
        dialog.present(Some(&self.window));
        address.grab_focus();
    }

    /// Who is in a chat.
    pub fn show_members(self: &Rc<Self>, chat: &Value) {
        let (search, list, state) = picking_list();
        search.set_placeholder_text(Some("Search members"));
        let dialog = picking_dialog("Members", &search, &list, &state);
        let key = key_of(chat);
        let members: Rc<RefCell<Vec<Value>>> = Rc::default();
        // Everybody, once the service has said who that is.
        let whole: Rc<Cell<bool>> = Rc::default();
        let turn: Rc<Cell<u64>> = Rc::default();
        let all: Rc<RefCell<Vec<Value>>> = Rc::default();
        let find: Rc<dyn Fn(Duration)> = {
            let (w, search) = (Rc::downgrade(self), search.downgrade());
            let (list, state, shown) = (list.downgrade(), state.clone(), members.clone());
            Rc::new(move |pause| {
                let (Some(w), Some(search), Some(list)) =
                    (w.upgrade(), search.upgrade(), list.upgrade())
                else {
                    return;
                };
                let words = search.text().trim().to_lowercase();
                turn.set(turn.get() + 1);
                let asked = turn.get();
                let (turn, whole, all) = (turn.clone(), whole.clone(), all.clone());
                let (state, shown, key) = (state.clone(), shown.clone(), key.clone());
                glib::spawn_future_local(async move {
                    let mut complete = true;
                    let found = if whole.get() {
                        all.borrow().clone()
                    } else {
                        glib::timeout_future(pause).await;
                        if turn.get() != asked {
                            return;
                        }
                        let params = json!({
                            "account_id": key.0, "chat_id": key.1, "typed": words, "all": true,
                        });
                        let answer = w.core.call("chat.members", params).await;
                        if turn.get() != asked {
                            return;
                        }
                        let answer = match answer {
                            Ok(answer) => answer,
                            Err(err) => {
                                state.set_label(&err);
                                state.set_visible(true);
                                return;
                            }
                        };
                        complete = answer["complete"] == true;
                        let found = answer["members"].as_array().cloned().unwrap_or_default();
                        if complete && words.is_empty() {
                            whole.set(true);
                            all.replace(found.clone());
                        }
                        found
                    };
                    let found: Vec<Value> = found
                        .into_iter()
                        .filter(|one| {
                            let names = str_of(one, "name") + "\n" + &str_of(one, "handle");
                            words.is_empty() || names.to_lowercase().contains(&words)
                        })
                        .collect();
                    list.remove_all();
                    for member in &found {
                        list.append(&w.member_row(member));
                    }
                    state.set_label(if found.is_empty() {
                        "Nothing found"
                    } else {
                        "Not everyone is listed. Search to find others."
                    });
                    state.set_visible(found.is_empty() || (!complete && words.is_empty()));
                    shown.replace(found);
                });
            })
        };
        find(Duration::ZERO);
        search.connect_changed(move |_| find(PAUSE));
        let (w, closing) = (Rc::downgrade(self), dialog.downgrade());
        let account = str_of(chat, "account_id");
        list.connect_row_activated(move |_, row| {
            let member = members.borrow().get(row.index() as usize).cloned();
            if let (Some(w), Some(mut member)) = (w.upgrade(), member) {
                member["account_id"] = json!(account);
                w.show_person_over(&member, closing.upgrade());
            }
        });
        dialog.present(Some(&self.window));
    }

    fn member_row(&self, member: &Value) -> gtk::ListBoxRow {
        let name = or_unknown(&str_of(member, "name"));
        let is_self = member["is_self"] == true;
        let avatar = self.chat_avatar(&name, &str_of(member, "avatar"), 32);
        let shown = if is_self {
            format!("{name} (You)")
        } else {
            name.clone()
        };
        let handle = Some(str_of(member, "handle")).filter(|handle| *handle != name);
        let handle = handle.unwrap_or_default();
        let row = self.picking_row(&avatar, &shown, &handle);
        row.set_activatable(!is_self);
        row
    }

    /// Somebody that was mentioned, wrote or is in a chat, and a way to write
    /// to them.
    pub fn show_person(self: &Rc<Self>, person: &Value) {
        self.show_person_over(person, None);
    }

    fn show_person_over(self: &Rc<Self>, person: &Value, over: Option<adw::Dialog>) {
        let (account, actor) = (str_of(person, "account_id"), str_of(person, "actor"));
        let name = or_unknown(&str_of(person, "name"));
        let (dialog, body) = shell(&name);
        let picture = self.chat_avatar(&name, &str_of(person, "avatar"), 72);
        body.append(&picture);
        let handle = match str_of(person, "handle") {
            handle if handle.is_empty() => str_of(person, "name"),
            handle => handle,
        };
        let handle = note(&handle, &["dim-label"]);
        handle.set_selectable(true);
        handle.set_halign(gtk::Align::Center);
        body.append(&handle);
        let error = note("", &["error"]);
        error.set_visible(false);
        body.append(&error);
        let known = self.chats.account(&account).unwrap_or_default();
        let service = str_of(&known, "service");
        let can_write = known["can_join"] == true
            && known["paused"] != true
            && chats::can_write_to(&service, &actor);
        if can_write {
            let write = pill("Send a Message", true);
            let (w, closing) = (self.clone(), dialog.downgrade());
            let over = over.as_ref().map(|over| over.downgrade());
            write.connect_clicked(move |write| {
                write.set_sensitive(false);
                error.set_visible(false);
                let params = json!({ "account_id": account, "actor": actor });
                let (w, account, error) = (w.clone(), account.clone(), error.clone());
                let (closing, over, write) = (closing.clone(), over.clone(), write.clone());
                glib::spawn_future_local(async move {
                    match w.core.call("chat.writeTo", params).await {
                        Ok(begun) => {
                            w.reload_chats().await;
                            // Whatever led here is over.
                            let dialogs = [Some(closing), over].into_iter().flatten();
                            for dialog in dialogs.filter_map(|dialog| dialog.upgrade()) {
                                dialog.close();
                            }
                            let chat = begun["chat_id"].as_i64().unwrap_or_default();
                            w.open_chat(&(account, chat), 0);
                        }
                        Err(err) => {
                            error.set_label(&err);
                            error.set_visible(true);
                            write.set_sensitive(true);
                        }
                    }
                });
            });
            body.append(&write);
        }
        dialog.present(Some(&self.front()));
    }

    // feature: chat.forward
    /// Pick the chat that a message goes on to.
    pub fn forward_chat(self: &Rc<Self>, account: &str, message: &Value) {
        let (search, list, state) = picking_list();
        search.set_placeholder_text(Some("Search chats"));
        let dialog = picking_dialog("Forward To", &search, &list, &state);
        let titles: Rc<RefCell<Vec<(ChatKey, String)>>> = Rc::default();
        let (filtering, typed) = (titles.clone(), search.downgrade());
        list.set_filter_func(move |row| {
            let words = typed.upgrade().map(|search| search.text().to_lowercase());
            let titles = filtering.borrow();
            let title = titles.get(row.index() as usize);
            title.is_some_and(|(_, title)| {
                title
                    .to_lowercase()
                    .contains(words.unwrap_or_default().trim())
            })
        });
        let filtered = list.downgrade();
        search.connect_changed(move |_| {
            if let Some(list) = filtered.upgrade() {
                list.invalidate_filter();
            }
        });
        let with_files = message["media"]
            .as_array()
            .is_some_and(|all| !all.is_empty());
        let (w, shown, says) = (self.clone(), titles.clone(), state.clone());
        let filling = list.downgrade();
        glib::spawn_future_local(async move {
            // The list on screen may be of the archived ones alone.
            let mut found = Vec::new();
            for archived in [false, true] {
                let read = w.core.call("chat.list", json!({ "archived": archived }));
                match read.await {
                    Ok(read) => found.extend(read["chats"].as_array().cloned().unwrap_or_default()),
                    Err(err) => return says.set_label(&err),
                }
            }
            let Some(list) = filling.upgrade() else {
                return;
            };
            let several = w.chats.accounts.borrow().len() > 1;
            for chat in found {
                let key = key_of(&chat);
                let fits = chat["can_send"] == true
                    && (chat["can_send_files"] == true || !with_files)
                    && !chats::is_waiting(&chat)
                    && !w.chats.is_paused(&key.0);
                if !fits {
                    continue;
                }
                let title = w.chats.title(&chat);
                let account = w.chats.account(&key.0).filter(|_| several);
                let below = account.map_or(String::new(), |account| {
                    let service = str_of(&account, "service");
                    format!("{} ({})", str_of(&account, "name"), service_name(&service))
                });
                // Known before the row is, which is asked about at once.
                shown.borrow_mut().push((key, title.clone()));
                let avatar = w.chat_avatar(&title, &str_of(&chat, "avatar"), 32);
                list.append(&w.picking_row(&avatar, &title, &below));
            }
            says.set_label("Nothing found");
            says.set_visible(shown.borrow().is_empty());
        });
        let (w, closing) = (self.clone(), dialog.downgrade());
        let (account, id) = (account.to_string(), message["id"].clone());
        list.connect_row_activated(move |list, row| {
            let to = titles.borrow().get(row.index() as usize).cloned();
            let Some((to, title)) = to else { return };
            list.set_sensitive(false);
            state.set_label("Forwarding…");
            state.set_visible(true);
            let params = json!({
                "account_id": account, "message_id": id,
                "to_account_id": to.0, "to_chat_id": to.1,
            });
            let (w, list, state) = (w.clone(), list.clone(), state.clone());
            let closing = closing.clone();
            glib::spawn_future_local(async move {
                match w.core.call("chat.forward", params).await {
                    Ok(_) => {
                        w.say(&format!("Forwarded to {title}"));
                        if let Some(dialog) = closing.upgrade() {
                            dialog.close();
                        }
                    }
                    Err(err) => {
                        // Closed while a file was fetched, say.
                        if !list.is_mapped() {
                            w.say(&err);
                        }
                        state.set_label(&err);
                        list.set_sensitive(true);
                    }
                }
            });
        });
        dialog.present(Some(&self.window));
    }

    /// The chat accounts on Preferences' page of accounts, for as long as it
    /// is open.
    pub fn keep_chat_accounts(self: &Rc<Self>, page: &adw::PreferencesPage) {
        let shown: Rc<RefCell<Option<adw::PreferencesGroup>>> = Rc::default();
        let drawn: Rc<RefCell<Vec<Value>>> = Rc::default();
        let (w, page) = (Rc::downgrade(self), page.downgrade());
        let fill: Rc<dyn Fn()> = Rc::new(move || {
            let (Some(w), Some(page)) = (w.upgrade(), page.upgrade()) else {
                return;
            };
            let now = drawn_from(&w.chats.accounts.borrow());
            if shown.borrow().is_some() && *drawn.borrow() == now {
                return;
            }
            drawn.replace(now);
            if let Some(old) = shown.take() {
                page.remove(&old);
            }
            let group = w.chat_accounts_group();
            page.add(&group);
            shown.replace(Some(group));
        });
        fill();
        self.chats.settings.replace(Some(fill));
    }

    /// Preferences: the chat accounts, adding one, and signing out.
    fn chat_accounts_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Chat Accounts")
            .build();
        let accounts = self.chats.accounts.borrow().clone();
        for account in &accounts {
            group.add(&self.chat_account_row(account));
        }
        let services = self.chats.services.borrow().clone();
        for service in services {
            let add = adw::ButtonRow::builder()
                .title(format!("Add {} Account…", service_name(&service)))
                .start_icon_name("list-add-symbolic")
                .build();
            let w = Rc::downgrade(self);
            add.connect_activated(move |row| {
                if let Some(w) = w.upgrade() {
                    close_preferences(row);
                    w.add_chat_account(&service);
                }
            });
            group.add(&add);
        }
        group
    }

    fn chat_account_row(self: &Rc<Self>, account: &Value) -> adw::ExpanderRow {
        let (id, name) = (str_of(account, "id"), str_of(account, "name"));
        let service = str_of(account, "service");
        let signed_out = account["signed_out"] == true;
        let problem = str_of(account, "problem");
        let state = if signed_out {
            "Signed out on another device. Sign in again to go on where you left off.".to_string()
        } else if !problem.is_empty() {
            problem
        } else {
            match account["trust"].as_str() {
                Some("verified") => "Verified".to_string(),
                Some("unverified") => {
                    "Not verified: others can’t tell that this device is yours.".to_string()
                }
                Some("asked") => "Another device wants to verify this one.".to_string(),
                _ => String::new(),
            }
        };
        let row = adw::ExpanderRow::builder()
            .use_markup(false)
            .title(&name)
            .subtitle(if state.is_empty() {
                service_name(&service).to_string()
            } else {
                format!("{} · {state}", service_name(&service))
            })
            .build();
        row.add_prefix(&self.chat_avatar(&name, &str_of(account, "avatar"), 32));
        let step = |step: i32| -> Rc<dyn Fn()> {
            let (w, id) = (Rc::downgrade(self), id.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    w.move_account(&id, step);
                }
            })
        };
        row.add_suffix(&ask::menu(
            "view-more-symbolic",
            "Account Order",
            vec![("Move Up", step(-1)), ("Move Down", step(1))],
        ));

        let act = |title: &str, run: Act| {
            let button = adw::ButtonRow::builder().title(title).build();
            let w = Rc::downgrade(self);
            button.connect_activated(move |_| {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            });
            row.add_row(&button);
            button
        };
        if signed_out && self.chats.services.borrow().contains(&service) {
            let service = service.clone();
            act(
                "Sign In Again…",
                Rc::new(move |w| w.add_chat_account(&service)),
            );
        }
        if !signed_out && (can_compare(account) || account["locked"] == true) {
            let title = if can_compare(account) {
                "Verify This Device…"
            } else {
                "Unlock Older Messages…"
            };
            let id = id.clone();
            act(title, Rc::new(move |w| w.verify_chat_account(&id)));
        }

        let (w, of) = (Rc::downgrade(self), id.clone());
        row.add_row(&self.wallpaper_choice(
            "Chat Background",
            &id,
            &account["wallpaper"],
            move |wallpaper| {
                let (w, id) = (w.upgrade(), of.clone());
                // What is left out stays: having none is a choice of its own.
                let chosen = match wallpaper {
                    Value::Null => json!({ "kind": "preset", "presetId": "plain" }),
                    wallpaper => wallpaper,
                };
                async move {
                    match w {
                        Some(w) => w.change_chat_account(&id, "wallpaper", chosen).await,
                        None => false,
                    }
                }
            },
        ));

        let switch = |title: &str, hint: &str, on: bool| {
            let switch = adw::SwitchRow::builder()
                .title(title)
                .subtitle(hint)
                .active(on)
                .build();
            row.add_row(&switch);
            switch
        };
        let shown = switch(
            "Show in Sidebar",
            "A hidden account stays among all chats",
            !self.prefs.hides(&id),
        );
        self.shows_in_strip(&shown, &id);
        let pause = if service == "signal" {
            "Stops checking for new messages; existing ones stay readable. Signal may unlink this \
             device if it stays paused for weeks."
        } else {
            "Stops checking for new messages; existing ones stay readable."
        };
        for (change, title, hint) in [
            (
                "muted",
                "Mute Notifications",
                "Messages still arrive and sync, without a notification",
            ),
            ("paused", "Pause Account", pause),
        ] {
            let switch = switch(title, hint, account[change] == true);
            let (w, id) = (Rc::downgrade(self), id.clone());
            let putting_back = Rc::new(Cell::new(false));
            switch.connect_active_notify(move |row| {
                let Some(w) = w.upgrade().filter(|_| !putting_back.get()) else {
                    return;
                };
                let (row, on) = (row.clone(), row.is_active());
                let (id, putting_back) = (id.clone(), putting_back.clone());
                glib::spawn_future_local(async move {
                    if !w.change_chat_account(&id, change, on).await {
                        putting_back.set(true);
                        row.set_active(!on);
                        putting_back.set(false);
                    }
                });
            });
        }
        let leaving = account.clone();
        let out = act("Sign Out…", Rc::new(move |w| w.sign_out_of_chat(&leaving)));
        out.add_css_class("destructive-action");
        row
    }

    fn sign_out_of_chat(self: &Rc<Self>, account: &Value) {
        let (w, account) = (self.clone(), account.clone());
        glib::spawn_future_local(async move {
            let (id, name) = (str_of(&account, "id"), str_of(&account, "name"));
            let service = str_of(&account, "service");
            let service = service_name(&service);
            let body = format!("Its messages are removed from Meron, and stay in {service}.");
            let title = format!("Sign Out of {name}?");
            if !ask::confirm(&w.front(), &title, &body, "Sign Out", true).await {
                return;
            }
            let leave = |anyway: bool| {
                let params = json!({ "account_id": id, "anyway": anyway });
                w.core.call("chat.signOut", params)
            };
            if let Err(err) = leave(false).await {
                // Leaving a session open there is for the user to decide.
                let body = format!(
                    "{service} couldn’t be told: {err}. Remove the account from Meron anyway?"
                );
                let title = "Couldn’t Sign Out";
                if !ask::confirm(&w.front(), title, &body, "Remove Anyway", true).await {
                    return;
                }
                if let Err(err) = leave(true).await {
                    return w.say_in_front(&err);
                }
            }
            w.forget_chat_account(&id);
            w.reload_chats().await;
        });
    }

    /// An account was signed out of: what is left of it here goes.
    fn forget_chat_account(self: &Rc<Self>, id: &str) {
        let chats = &self.chats;
        let open = chats.view.open.borrow().clone();
        if let Some(open) = open.filter(|(account, _)| account == id) {
            self.close_chat(&open);
        }
        self.close_chat_tabs(id, None);
        let own = format!("{id}:");
        chats
            .unsent
            .borrow_mut()
            .retain(|key, _| !key.starts_with(&own));
        if *chats.account.borrow() == id {
            chats.account.take();
        }
    }
}

/// What the accounts' rows are drawn from, save the switches, which show
/// themselves what they were set to.
fn drawn_from(accounts: &[Value]) -> Vec<Value> {
    let mut accounts = accounts.to_vec();
    for account in accounts.iter_mut().filter_map(Value::as_object_mut) {
        for key in ["muted", "paused", "unread", "wallpaper"] {
            account.remove(key);
        }
    }
    accounts
}

/// Close the preferences `row` is in, for a dialog that leads elsewhere.
fn close_preferences(row: &impl IsA<gtk::Widget>) {
    let dialog = row
        .ancestor(adw::PreferencesDialog::static_type())
        .and_downcast::<adw::PreferencesDialog>();
    if let Some(dialog) = dialog {
        dialog.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_key_is_not_asked_for_as_a_code() {
        let code = json!({ "kind": "code", "detail": "sms" });
        let recovery = json!({ "kind": "code", "detail": "recovery" });
        assert_eq!(field_of(&code).unwrap().0, "Code");
        assert_eq!(field_of(&recovery).unwrap().0, "Recovery Key");
        assert_ne!(field_of(&code), field_of(&recovery));
        assert_eq!(field_of(&json!({ "kind": "qr" })), None);
        assert_eq!(field_of(&Value::Null), None);
    }

    #[test]
    fn a_password_is_asked_for_as_its_service_means_it() {
        let step = json!({ "kind": "password", "detail": "cat" });
        let telegram = step_note("telegram", &step);
        assert!(telegram.contains("two-step") && telegram.ends_with("Hint: cat"));
        let plain = json!({ "kind": "password", "detail": "" });
        assert_eq!(
            step_note("matrix", &plain),
            "The password of your Matrix account."
        );
    }
}
