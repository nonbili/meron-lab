//! The box a chat's messages are written in, answered and changed: with marks
//! for looks, as in `**bold**`, names suggested after an `@`, and files.

use super::chat_bubble::sender_of;
use super::chat_media::{duration, pause_all};
use super::chat_pane::{Pane, id_of};
use super::chats::{self, Unsent, kind_text, masked_text, message_text};
use super::i18n::{Msg, msg, plain, send_with, t, tf, with_keys};
use super::recorder::{self, Recording, Voice};
use super::{Window, ask, label, str_of};
use crate::attachments::{Attached, Attachments};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// How long after the last change a draft is saved.
const SAVE_AFTER: Duration = Duration::from_millis(500);
/// How often the others are told again that one is writing, and how long
/// without a key it takes for that to be over.
const TELL_AGAIN: Duration = Duration::from_secs(4);
const IDLE: Duration = Duration::from_secs(5);
const URL_START: &str = "https://";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Bold,
    Italic,
    Strikethrough,
    Code,
    Spoiler,
    Link,
    Quote,
}

const LOOKS: [(Look, Msg, &str); 7] = [
    (Look::Bold, msg("composer.toolbar.bold"), "Ctrl+B"),
    (Look::Italic, msg("composer.toolbar.italic"), "Ctrl+I"),
    (
        Look::Strikethrough,
        msg("composer.toolbar.strikethrough"),
        "Ctrl+Shift+X",
    ),
    (Look::Code, msg("chats.look_code"), ""),
    (Look::Spoiler, msg("chats.look_spoiler"), ""),
    (Look::Link, msg("chats.look_link"), ""),
    (Look::Quote, msg("composer.toolbar.quote"), ""),
];

fn look_icon(look: Look) -> &'static str {
    match look {
        Look::Bold => "format-text-bold-symbolic",
        Look::Italic => "format-text-italic-symbolic",
        Look::Strikethrough => "format-text-strikethrough-symbolic",
        Look::Code => "text-x-generic-symbolic",
        Look::Spoiler => "view-conceal-symbolic",
        Look::Link => "meron-link-symbolic",
        Look::Quote => "format-indent-more-symbolic",
    }
}

/// What a change to the text puts where, and what is selected after it. In
/// characters, as text buffers count.
#[derive(Debug, PartialEq)]
struct Change {
    start: usize,
    end: usize,
    text: String,
    select: (usize, usize),
}

/// Give what is selected a look, or take it away again.
fn format(text: &str, from: usize, to: usize, look: Look) -> Change {
    let all: Vec<char> = text.chars().collect();
    let string = |chars: &[char]| chars.iter().collect::<String>();
    if look == Look::Quote {
        let start = all[..from]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |at| at + 1);
        let end = all[to..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(all.len(), |at| to + at);
        let whole = string(&all[start..end]);
        let quoted = whole.split('\n').all(|line| line.starts_with("> "));
        let changed: Vec<String> = whole
            .split('\n')
            .map(|line| match line.strip_prefix("> ") {
                Some(bare) if quoted => bare.to_string(),
                _ => format!("> {line}"),
            })
            .collect();
        let changed = changed.join("\n");
        let after = start + changed.chars().count();
        return Change {
            start,
            end,
            text: changed,
            select: (after, after),
        };
    }
    // Marks go right next to the words.
    let selected = &all[from..to];
    let blank =
        |chars: &mut dyn Iterator<Item = &char>| chars.take_while(|c| c.is_whitespace()).count();
    let (start, end) = if selected.iter().all(|c| c.is_whitespace()) {
        (from, to)
    } else {
        (
            from + blank(&mut selected.iter()),
            to - blank(&mut selected.iter().rev()),
        )
    };
    let words = &all[start..end];
    let count = words.len();
    let change = |text: String, select: (usize, usize)| Change {
        start,
        end,
        text,
        select,
    };
    let mark: Vec<char> = match look {
        Look::Bold => "**",
        Look::Italic => "_",
        Look::Strikethrough => "~~",
        Look::Spoiler => "||",
        Look::Code if words.contains(&'\n') => {
            let block = format!("```\n{}\n```", string(words));
            return change(block, (start + 4, start + 4 + count));
        }
        Look::Code => "`",
        Look::Link | Look::Quote => {
            let at = start + count + 3;
            let select = if count > 0 {
                (at, at + URL_START.len())
            } else {
                (start + 1, start + 1)
            };
            return change(format!("[{}]({URL_START})", string(words)), select);
        }
    }
    .chars()
    .collect();
    let size = mark.len();
    if all[..start].ends_with(&mark) && all[end..].starts_with(&mark) {
        return Change {
            start: start - size,
            end: end + size,
            text: string(words),
            select: (start - size, end - size),
        };
    }
    if count > 2 * size && words.starts_with(&mark) && words.ends_with(&mark) {
        let bare = &words[size..count - size];
        return change(string(bare), (start, start + bare.len()));
    }
    let mark = string(&mark);
    change(
        format!("{mark}{}{mark}", string(words)),
        (start + size, end + size),
    )
}

/// The name being typed at `caret`, and where its `@` is.
fn mention_at(text: &str, caret: usize) -> Option<(usize, String)> {
    let before: Vec<char> = text.chars().take(caret).collect();
    let at = before.iter().rposition(|c| *c == '@')?;
    let typed = &before[at + 1..];
    let begins = at == 0
        || before[at - 1].is_whitespace()
        || "([{<\"'*_~|".contains(before[at - 1])
        // Scripts that put no space before a word.
        || before[at - 1] >= '\u{2E80}';
    let fits = typed.len() <= 40 && !typed.iter().any(|c| c.is_whitespace());
    (begins && fits).then(|| (at, typed.iter().collect()))
}

/// Those whose names are still in the text: one taken out again doesn't mean
/// anybody when typed later.
fn still_named(all: &[(String, String)], text: &str) -> Vec<(String, String)> {
    let named = all.iter().filter(|(name, _)| text.contains(name));
    named.cloned().collect()
}

fn mention_params(all: &[(String, String)]) -> Value {
    all.iter()
        .map(|(text, id)| json!({ "text": text, "id": id }))
        .collect()
}

/// A file as `chat.send` takes it, a picture with its size.
fn file_param(file: &Attached, voices: &HashMap<String, Voice>) -> Value {
    if let Some(voice) = voices.get(&file.path) {
        return json!({
            "path": file.path, "name": file.name, "mime": voice.mime,
            "voice": true, "duration_ms": voice.duration_ms,
        });
    }

    let size = file.mime.starts_with("image/").then(|| {
        let info = gtk::gdk_pixbuf::Pixbuf::file_info(&file.path);
        info.map(|(_, width, height)| (width, height))
    });
    let (width, height) = size.flatten().unwrap_or_default();
    json!({
        "path": file.path, "name": file.name, "mime": file.mime,
        "width": width, "height": height,
    })
}

/// The account, chat and thread a draft's key names.
fn draft_of(key: &str) -> Option<(&str, i64, &str)> {
    let (chat, thread) = key.split_once('#').unwrap_or((key, ""));
    let (account, id) = chat.rsplit_once(':')?;
    Some((account, id.parse().ok()?, thread))
}

pub struct Composer {
    w: Weak<Window>,
    pane: Weak<Pane>,
    /// What names its draft, also once the pane is gone.
    key: String,
    root: gtk::Box,
    /// What the message answers, or that one is being changed.
    about: gtk::Box,
    text: gtk::TextView,
    hint: gtk::Label,
    attach: gtk::Button,
    looks: gtk::Box,
    record: gtk::Button,
    /// Whether there is what it takes to record.
    can_record: Cell<bool>,
    /// Takes the place of `line` while a voice message is recorded.
    strip: gtk::Box,
    line: gtk::Box,
    recording: RefCell<Option<Rc<Recording>>>,
    send: gtk::Button,
    files: Attachments,
    /// The message being changed, and whom the names put in meanwhile mean.
    editing: RefCell<Option<Value>>,
    added: RefCell<Vec<(String, String)>>,
    /// Whom every name put in here means, for when undoing brings one back.
    known: RefCell<Vec<(String, String)>>,
    /// The text is halfway through a change that takes words out and puts them
    /// back.
    changing: Cell<bool>,
    /// An input method is putting together a character.
    composing: Cell<bool>,
    /// The text is being put there, not typed.
    putting: Cell<bool>,
    save: RefCell<Option<glib::SourceId>>,
    told: Cell<Option<Instant>>,
    idle: RefCell<Option<glib::SourceId>>,
    suggest: gtk::Popover,
    names: gtk::ListBox,
    members: RefCell<Vec<Value>>,
    /// Where the `@` of the name being typed is, and where it ends.
    naming: Cell<(usize, usize)>,
    /// Counts the questions for names: only the last one's answer matters.
    asked: Cell<u64>,
    asking: Cell<bool>,
}

impl Composer {
    pub fn new(w: &Rc<Window>, pane: &Rc<Pane>) -> Rc<Composer> {
        let text = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(9)
            .bottom_margin(9)
            .left_margin(6)
            .right_margin(4)
            .accepts_tab(false)
            .build();
        text.update_property(&[gtk::accessible::Property::Label(t("chats.placeholder"))]);
        let hint = label(t("chats.placeholder"), &["dim-label"]);
        hint.set_margin_start(6);
        hint.set_margin_top(9);
        hint.set_valign(gtk::Align::Start);
        hint.set_can_target(false);
        let overlay = gtk::Overlay::builder().child(&text).build();
        overlay.add_overlay(&hint);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(200)
            .hexpand(true)
            .child(&overlay)
            .build();
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .valign(gtk::Align::End)
                .css_classes(["flat", "circular"])
                .build()
        };
        let attach = button(
            "mail-attachment-symbolic",
            t("composer.actions.attachFiles"),
        );
        let send = button("meron-send-symbolic", &send_with("Enter"));
        send.add_css_class("suggested-action");
        send.remove_css_class("flat");
        let looks = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        looks.set_valign(gtk::Align::End);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        line.append(&attach);
        line.append(&looks);
        let record = button("audio-input-microphone-symbolic", t("chats.recordVoice"));
        record.set_visible(false);
        line.append(&scroll);
        line.append(&record);
        line.append(&send);
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        strip.add_css_class("chat-recording");
        strip.set_visible(false);

        let key = pane.draft_key();
        let unsent = w.chats.unsent.borrow().get(&key).cloned();
        let unsent = unsent.unwrap_or_default();
        let files = Attachments::new(unsent.files.clone());
        let about = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        about.add_css_class("reply-chosen");
        about.set_visible(false);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("quick-reply");
        card.append(&about);
        card.append(files.widget());
        card.append(&line);
        card.append(&strip);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&card);

        let names = gtk::ListBox::new();
        names.add_css_class("navigation-sidebar");
        let listed = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(220)
            .child(&names)
            .build();
        let suggest = gtk::Popover::builder()
            .child(&listed)
            // The text keeps the keyboard.
            .autohide(false)
            .can_focus(false)
            .has_arrow(false)
            .position(gtk::PositionType::Top)
            .halign(gtk::Align::Start)
            .build();
        suggest.set_parent(&root);

        let this = Rc::new(Composer {
            w: Rc::downgrade(w),
            pane: Rc::downgrade(pane),
            key,
            root,
            about,
            text: text.clone(),
            hint,
            attach: attach.clone(),
            looks,
            record: record.clone(),
            can_record: Cell::new(false),
            strip,
            line,
            recording: RefCell::default(),
            send: send.clone(),
            files: files.clone(),
            editing: RefCell::default(),
            added: RefCell::default(),
            known: RefCell::new(unsent.mentions.clone()),
            changing: Cell::new(false),
            composing: Cell::new(false),
            putting: Cell::new(false),
            save: RefCell::default(),
            told: Cell::new(None),
            idle: RefCell::default(),
            suggest,
            names: names.clone(),
            members: RefCell::default(),
            naming: Cell::new((0, 0)),
            asked: Cell::new(0),
            asking: Cell::new(false),
        });
        let weak = Rc::downgrade(&this);
        let run = |run: fn(&Rc<Composer>)| {
            let weak = weak.clone();
            move || {
                if let Some(this) = weak.upgrade() {
                    run(&this);
                }
            }
        };

        let buffer = text.buffer();
        let changed = run(Composer::typed);
        buffer.connect_changed(move |_| changed());
        for name in ["undo", "redo"] {
            let weak = Rc::downgrade(&this);
            buffer.connect_local(name, false, move |_| {
                if let Some(this) = weak.upgrade() {
                    this.changing.set(true);
                }
                None
            });
            let weak = Rc::downgrade(&this);
            buffer.connect_local(name, true, move |_| {
                if let Some(this) = weak.upgrade() {
                    this.changing.set(false);
                    this.settle_names(true);
                }
                None
            });
        }
        let weak = Rc::downgrade(&this);
        text.connect_preedit_changed(move |_, preedit| {
            if let Some(this) = weak.upgrade() {
                this.composing.set(!preedit.is_empty());
            }
        });
        let moved = run(Composer::moved);
        buffer.connect_cursor_position_notify(move |_| moved());
        let clicked = run(Composer::submit);
        send.connect_clicked(move |_| clicked());
        let start = run(Composer::start_recording);
        record.connect_clicked(move |_| start());
        // Out of sight, the microphone doesn't stay on.
        let hidden = run(|this| this.end_recording(false));
        this.strip.connect_unmap(move |_| hidden());
        let weak_this = Rc::downgrade(&this);
        glib::spawn_future_local(async move {
            let can = recorder::is_available().await;
            if let Some(this) = weak_this.upgrade().filter(|_| can) {
                this.can_record.set(true);
                this.about_changed();
            }
        });
        let weak_this = Rc::downgrade(&this);
        files.connect_changed(move || {
            if let Some(this) = weak_this.upgrade() {
                this.files_changed();
            }
        });
        files.accept_own_drops(&card, &w.toasts);
        files.accept_images(&text, w.core.profile.chat_files(), &w.toasts);
        let weak_this = Rc::downgrade(&this);
        attach.connect_clicked(move |_| {
            if let Some(this) = weak_this.upgrade()
                && let Some(w) = this.w.upgrade()
            {
                this.files.pick(&w.front_window(), &w.toasts);
            }
        });
        let weak_this = Rc::downgrade(&this);
        names.connect_row_activated(move |_, row| {
            if let Some(this) = weak_this.upgrade() {
                this.pick_name(row.index() as usize);
            }
        });
        // Enter picks a name while some are suggested.
        let weak_this = Rc::downgrade(&this);
        crate::forms::submit_on_enter(&card, &send, move || {
            weak_this
                .upgrade()
                .is_some_and(|this| !this.suggest.is_visible())
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_this = Rc::downgrade(&this);
        keys.connect_key_pressed(move |_, key, _, held| match weak_this.upgrade() {
            Some(this) if this.pressed(key, held) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        text.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let left = run(|this| this.stop_naming());
        focus.connect_leave(move |_| left());
        text.add_controller(focus);

        this.put_text(&unsent.text);
        if let Some(change) = &unsent.change {
            this.editing.replace(Some(change.message.clone()));
            this.added.replace(change.mentions.clone());
            this.put_text(&change.text);
        }
        this.chat_changed(&pane.chat.borrow());
        this.show_about();
        this.show_ready();
        this
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn files(&self) -> &Attachments {
        &self.files
    }

    /// Have the keyboard write here, unless something else is being typed.
    pub fn focus(&self) {
        let focus = self.root.root().and_then(|root| root.focus());
        let typing =
            focus.is_some_and(|focus| focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>());
        if !typing {
            self.text.grab_focus();
        }
    }

    fn key(&self) -> String {
        self.key.clone()
    }

    /// Change what is kept as unsent in this chat.
    fn keep(self: &Rc<Self>, change: impl FnOnce(&mut Unsent)) {
        let Some(w) = self.w.upgrade() else { return };
        change(w.chats.unsent.borrow_mut().entry(self.key()).or_default());
        self.save_soon();
    }

    fn unsent(&self) -> Unsent {
        let w = self.w.upgrade();
        let kept = w.and_then(|w| w.chats.unsent.borrow().get(&self.key()).cloned());
        kept.unwrap_or_default()
    }

    fn save_soon(self: &Rc<Self>) {
        if let Some(waiting) = self.save.take() {
            waiting.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(SAVE_AFTER, move || {
            if let Some(this) = weak.upgrade() {
                this.save.take();
                this.save_now();
            }
        });
        self.save.replace(Some(timer));
    }

    fn save_now(&self) {
        if let Some(w) = self.w.upgrade() {
            w.save_chat_draft(self.key());
        }
    }

    /// Save at once what is about to be.
    pub fn flush(&self) {
        if let Some(waiting) = self.save.take() {
            waiting.remove();
            self.save_now();
        }
    }

    /// The chat is closed: what is written stays, and nobody is typing.
    pub fn leave(self: &Rc<Self>) {
        self.end_recording(false);
        // Files still being looked at, or a picture being pasted, are kept too.
        if self.files.is_pending() {
            let (files, before) = (self.files.clone(), self.files.files());
            let (w, key) = (self.w.clone(), self.key());
            glib::spawn_future_local(async move {
                while files.is_pending() {
                    glib::timeout_future(Duration::from_millis(100)).await;
                }
                let mut late = files.files();
                late.retain(|file| !before.iter().any(|old| old.path == file.path));
                if let Some(w) = w.upgrade().filter(|_| !late.is_empty()) {
                    w.keep_chat_files(&key, late);
                }
            });
        }
        self.flush();
        self.stop_typing();
        self.stop_naming();
        if self.suggest.parent().is_some() {
            self.suggest.unparent();
        }
    }

    fn all_text(&self) -> String {
        let buffer = self.text.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).to_string()
    }

    fn put_text(&self, text: &str) {
        self.putting.set(true);
        self.text.buffer().set_text(&text.replace('\0', ""));
        self.putting.set(false);
        self.hint.set_visible(text.is_empty());
    }

    // --- What can be done -------------------------------------------------

    pub fn chat_changed(self: &Rc<Self>, chat: &Value) {
        let editing = self.editing.borrow().is_some();
        let takes_files = chat["can_send_files"] == true && !editing;
        self.attach.set_visible(takes_files);
        self.record
            .set_visible(takes_files && self.can_record.get());
        // There is nothing to send it with any more.
        if chat["can_send_files"] != true {
            self.end_recording(false);
        }
        self.files.set_locked(!takes_files || self.is_busy());
        self.files
            .widget()
            .set_visible(!editing && !self.files.is_empty());
        let account = self
            .w
            .upgrade()
            .and_then(|w| w.chats.account(&str_of(chat, "account_id")));
        // Whether there are links and quotes here.
        let blocks = account.is_some_and(|account| account["can_quote"] == true);
        let count = if !self.is_marked() {
            0
        } else if blocks {
            LOOKS.len()
        } else {
            LOOKS.len() - 2
        };
        let name = count.to_string();
        if self.looks.widget_name() == name {
            return;
        }
        self.looks.set_widget_name(&name);
        while let Some(old) = self.looks.first_child() {
            self.looks.remove(&old);
        }
        if count > 0 {
            let choices = LOOKS[..count].iter().map(|(look, name, _)| {
                let (weak, look) = (Rc::downgrade(self), *look);
                let run: Rc<dyn Fn()> = Rc::new(move || {
                    if let Some(this) = weak.upgrade() {
                        this.look(look);
                    }
                });
                (look_icon(look), name.t(), run)
            });
            let icon = "format-text-rich-symbolic";
            self.looks
                .append(&ask::menu(icon, t("chats.formatting"), choices.collect()));
        }
    }

    /// Whether marks in the text are looks. Some messages can't be typed
    /// again with all of theirs: only their words are changed then.
    fn is_marked(&self) -> bool {
        self.editing.borrow().as_ref().is_none_or(|message| {
            !str_of(message, "source").is_empty() || message_text(message).is_empty()
        })
    }

    fn is_busy(&self) -> bool {
        self.w
            .upgrade()
            .is_some_and(|w| w.chats.sending.borrow().contains(&self.key()))
    }

    fn is_ready(&self) -> bool {
        let editing = self.editing.borrow().is_some();
        let has_files = !editing && !self.files.is_empty();
        (!self.all_text().trim().is_empty() || has_files)
            && !self.is_busy()
            && self.recording.borrow().is_none()
            && (editing || !self.files.is_pending())
    }

    fn show_ready(&self) {
        self.send.set_sensitive(self.is_ready());
        self.record.set_sensitive(!self.is_busy());
        self.text.set_editable(!self.is_busy());
        let editing = self.editing.borrow().is_some();
        self.send.set_icon_name(if editing {
            "object-select-symbolic"
        } else {
            "meron-send-symbolic"
        });
        self.send.set_tooltip_text(Some(&if editing {
            t("chats.save").to_string()
        } else {
            send_with("Enter")
        }));
    }

    fn files_changed(self: &Rc<Self>) {
        let files = self.files.files();
        self.keep(|unsent| unsent.files = files);
        if let Some(w) = self.w.upgrade() {
            w.save_chat_files();
        }
        self.show_ready();
    }

    // --- Answering and changing ---------------------------------------------

    pub fn reply_to(self: &Rc<Self>, message: &Value) {
        if self.is_busy() {
            return;
        }
        self.stop_editing();
        self.keep(|unsent| unsent.reply_to = message.clone());
        self.show_about();
        self.text.grab_focus();
    }

    pub fn edit(self: &Rc<Self>, message: &Value) {
        if self.is_busy() || self.recording.borrow().is_some() {
            return;
        }
        self.stop_typing();
        self.editing.replace(Some(message.clone()));
        self.added.take();
        let text = match str_of(message, "source") {
            source if source.is_empty() => message_text(message),
            source => source,
        };
        self.put_text(&text);
        self.keep_change(text);
        self.about_changed();
        self.text.grab_focus();
    }

    /// Keep what a message is being changed to, for when the chat is opened
    /// again.
    fn keep_change(self: &Rc<Self>, text: String) {
        let change = self.editing.borrow().as_ref().map(|message| chats::Change {
            message: message.clone(),
            text,
            mentions: self.added.borrow().clone(),
        });
        self.keep(|unsent| unsent.change = change);
    }

    /// Back to the message that was being written.
    fn stop_editing(self: &Rc<Self>) {
        if self.editing.take().is_some() {
            self.added.take();
            self.keep(|unsent| unsent.change = None);
            self.put_text(&self.unsent().text);
            self.about_changed();
        }
    }

    fn about_changed(self: &Rc<Self>) {
        self.stop_naming();
        self.show_about();
        if let Some(pane) = self.pane.upgrade() {
            self.chat_changed(&pane.chat.borrow());
        }
        self.show_ready();
    }

    fn cancel(self: &Rc<Self>) {
        if self.is_busy() {
            return;
        }
        if self.editing.borrow().is_some() {
            self.stop_editing();
        } else {
            self.keep(|unsent| unsent.reply_to = Value::Null);
            self.show_about();
        }
        self.text.grab_focus();
    }

    fn show_about(self: &Rc<Self>) {
        while let Some(old) = self.about.first_child() {
            self.about.remove(&old);
        }
        let editing = self.editing.borrow().clone();
        let (title, message) = match editing {
            Some(message) => (t("chats.editing").to_string(), message),
            None => {
                let reply = self.unsent().reply_to;
                (
                    tf("chats.replyingTo", &[("name", &sender_of(&reply))]),
                    reply,
                )
            }
        };
        self.about.set_visible(message.is_object());
        if !message.is_object() {
            return;
        }
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_hexpand(true);
        words.append(&label(&title, &["caption-heading", "accent"]));
        let text = masked_text(&message);
        let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            text = kind_text(&str_of(&message["media"][0], "kind")).to_string();
        }
        if !text.is_empty() {
            words.append(&label(&text, &["caption", "dim-label"]));
        }
        let cancel = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(t("buttons.cancel"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.cancel();
            }
        });
        self.about.append(&words);
        self.about.append(&cancel);
    }

    /// The messages were read again; `all` of those kept are among them.
    pub fn messages_changed(self: &Rc<Self>, messages: &[Value], all: bool) {
        let date = |message: &Value| message["date"].as_i64().unwrap_or_default();
        let reply = self.unsent().reply_to;
        let Some(oldest) = messages.last().filter(|_| reply.is_object()) else {
            return;
        };
        match messages.iter().find(|one| id_of(one) == id_of(&reply)) {
            Some(now) if *now != reply => {
                self.keep(|unsent| unsent.reply_to = now.clone());
                self.show_about();
            }
            Some(_) => {}
            // Not known while it may be further back.
            None if !all && date(oldest) >= date(&reply) => {}
            // Deleted, or its time ran out.
            None => {
                self.keep(|unsent| unsent.reply_to = Value::Null);
                self.show_about();
                if let Some(w) = self.w.upgrade() {
                    w.say(t("chats.replyGone"));
                }
            }
        }
    }

    // --- Typing ---------------------------------------------------------------

    fn typed(self: &Rc<Self>) {
        let text = self.all_text();
        self.hint.set_visible(text.is_empty());
        if self.putting.get() {
            return;
        }
        if self.editing.borrow().is_none() {
            self.tell_typing(!text.trim().is_empty());
            self.keep(|unsent| unsent.text = text.clone());
        }
        if !self.changing.get() {
            self.settle_names(false);
        }
        self.show_ready();
        self.look_for_names(&text);
    }

    /// Forget the names that aren't in the text any more. If it was `undone`,
    /// those back in it mean who they did.
    fn settle_names(self: &Rc<Self>, undone: bool) {
        let text = self.all_text();
        let settle = |named: &mut Vec<(String, String)>| {
            if undone {
                for one in self.known.borrow().iter() {
                    if !named.iter().any(|(name, _)| *name == one.0) {
                        named.push(one.clone());
                    }
                }
            }
            *named = still_named(named, &text);
        };
        if self.editing.borrow().is_some() {
            settle(&mut self.added.borrow_mut());
            self.keep_change(text.clone());
        } else {
            self.keep(|unsent| settle(&mut unsent.mentions));
        }
    }

    // feature: chat.typing
    /// Tell the others in the chat while the user is writing.
    fn tell_typing(self: &Rc<Self>, typing: bool) {
        if !typing {
            return self.stop_typing();
        }
        if let Some(idle) = self.idle.take() {
            idle.remove();
        }
        let weak = Rc::downgrade(self);
        let idle = glib::timeout_add_local_once(IDLE, move || {
            if let Some(this) = weak.upgrade() {
                this.idle.take();
                this.stop_typing();
            }
        });
        self.idle.replace(Some(idle));
        if self.told.get().is_some_and(|at| at.elapsed() < TELL_AGAIN) {
            return;
        }
        self.told.set(Some(Instant::now()));
        self.tell(true);
    }

    fn stop_typing(&self) {
        if let Some(idle) = self.idle.take() {
            idle.remove();
        }
        if self.told.take().is_some() {
            self.tell(false);
        }
    }

    fn tell(&self, typing: bool) {
        let (Some(w), Some(pane)) = (self.w.upgrade(), self.pane.upgrade()) else {
            return;
        };
        let params = json!({ "account_id": pane.key.0, "chat_id": pane.key.1, "typing": typing });
        // Nothing depends on whether they hear of it.
        glib::spawn_future_local(async move {
            let _ = w.core.call("chat.typing", params).await;
        });
    }

    /// Whether the key was for more than the text.
    fn pressed(self: &Rc<Self>, key: gdk::Key, held: gdk::ModifierType) -> bool {
        // The key is for the input method.
        if self.composing.get() {
            return false;
        }
        let shift = held.contains(gdk::ModifierType::SHIFT_MASK);
        let control = held.contains(gdk::ModifierType::CONTROL_MASK)
            && !held.contains(gdk::ModifierType::ALT_MASK);
        if self.suggest.is_visible() && !control {
            let count = self.members.borrow().len();
            let at = self.names.selected_row().map_or(0, |row| row.index()) as usize;
            let next = match key {
                gdk::Key::Down => Some((at + 1) % count),
                gdk::Key::Up => Some((at + count - 1) % count),
                _ => None,
            };
            if let Some(next) = next {
                self.select_name(next);
                return true;
            }
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab if !shift => {
                    self.pick_name(at);
                    return true;
                }
                gdk::Key::Escape => {
                    self.stop_naming();
                    return true;
                }
                _ => {}
            }
        }
        let look = match key.to_lower() {
            _ if !control || !self.is_marked() => None,
            gdk::Key::b if !shift => Some(Look::Bold),
            gdk::Key::i if !shift => Some(Look::Italic),
            gdk::Key::x if shift => Some(Look::Strikethrough),
            _ => None,
        };
        if let Some(look) = look {
            self.look(look);
            return true;
        }
        if key == gdk::Key::Escape && self.about.is_visible() {
            self.cancel();
            return true;
        }
        false
    }

    fn look(self: &Rc<Self>, look: Look) {
        let buffer = self.text.buffer();
        let (from, to) = match buffer.selection_bounds() {
            Some((from, to)) => (from.offset() as usize, to.offset() as usize),
            None => {
                let at = buffer.cursor_position() as usize;
                (at, at)
            }
        };
        self.put(&format(&self.all_text(), from, to, look));
    }

    /// Change a part of the text so that it can be undone like typing.
    fn put(self: &Rc<Self>, change: &Change) {
        if self.is_busy() {
            return;
        }
        let buffer = self.text.buffer();
        let at = |offset: usize| buffer.iter_at_offset(offset as i32);
        self.changing.set(true);
        buffer.begin_user_action();
        let (mut start, mut end) = (at(change.start), at(change.end));
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &change.text);
        buffer.end_user_action();
        self.changing.set(false);
        self.settle_names(false);
        buffer.select_range(&at(change.select.1), &at(change.select.0));
        self.text.grab_focus();
    }

    // --- Mentions ----------------------------------------------------------------

    fn stop_naming(&self) {
        self.asked.set(self.asked.get() + 1);
        self.suggest.popdown();
    }

    /// Elsewhere, what is typed next isn't the name any more.
    fn moved(self: &Rc<Self>) {
        let buffer = self.text.buffer();
        let there = buffer.cursor_position() as usize == self.naming.get().1;
        if self.suggest.is_visible() && (!there || buffer.has_selection()) {
            self.stop_naming();
        }
    }

    // feature: chat.mentions
    /// Suggest whom to mention while an `@` is being typed.
    fn look_for_names(self: &Rc<Self>, text: &str) {
        let Some(pane) = self.pane.upgrade() else {
            return;
        };
        let caret = self.text.buffer().cursor_position() as usize;
        let found = mention_at(text, caret).filter(|_| pane.chat.borrow()["kind"] != "direct");
        let Some((start, typed)) = found else {
            return self.stop_naming();
        };
        let turn = self.asked.get() + 1;
        self.asked.set(turn);
        self.naming.set((start, caret));
        let this = self.clone();
        glib::spawn_future_local(async move {
            // One at a time: while one is on its way, wait for it and see
            // whether this still matters.
            while this.asking.get() {
                glib::timeout_future(Duration::from_millis(60)).await;
                if this.asked.get() != turn {
                    return;
                }
            }
            let Some(w) = this.w.upgrade() else { return };
            this.asking.set(true);
            let params = json!({ "account_id": pane.key.0, "chat_id": pane.key.1, "typed": typed });
            let answer = w.core.call("chat.members", params).await;
            this.asking.set(false);
            if this.asked.get() == turn {
                // Without them there is nothing to suggest, which is no
                // trouble.
                let members = answer.unwrap_or_default()["members"].take();
                this.suggest_names(members.as_array().cloned().unwrap_or_default());
            }
        });
    }

    fn suggest_names(&self, members: Vec<Value>) {
        if members.is_empty() || self.suggest.parent().is_none() {
            return self.suggest.popdown();
        }
        self.names.remove_all();
        for member in &members {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let (name, handle) = (str_of(member, "name"), str_of(member, "handle"));
            line.append(&label(&name, &["heading"]));
            if !handle.is_empty() && handle != name {
                let handle = format!("@{}", handle.trim_start_matches('@'));
                line.append(&label(&handle, &["dim-label"]));
            }
            self.names.append(&line);
        }
        self.members.replace(members);
        self.select_name(0);
        let buffer = self.text.buffer();
        let at = buffer.iter_at_offset(self.naming.get().0 as i32);
        let spot = self.text.iter_location(&at);
        let (x, y) =
            self.text
                .buffer_to_window_coords(gtk::TextWindowType::Widget, spot.x(), spot.y());
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        if let Some(at) = self.text.compute_point(&self.root, &point) {
            let (x, y) = (at.x() as i32, at.y() as i32);
            let spot = gdk::Rectangle::new(x, y, 1, spot.height());
            self.suggest.set_pointing_to(Some(&spot));
        }
        self.suggest.popup();
    }

    fn select_name(&self, at: usize) {
        let row = self.names.row_at_index(at as i32);
        self.names.select_row(row.as_ref());
        // Into view, without taking the keyboard from the text.
        if let Some(row) = row
            && let Some(bounds) = row.compute_bounds(&self.names)
            && let Some(position) = self.names.adjustment()
        {
            let (top, height) = (f64::from(bounds.y()), f64::from(bounds.height()));
            position.clamp_page(top, top + height);
        }
    }

    fn pick_name(self: &Rc<Self>, at: usize) {
        let member = self.members.borrow().get(at).cloned();
        let (start, end) = self.naming.get();
        self.stop_naming();
        let Some(member) = member else { return };
        let (text, id) = (str_of(&member, "text"), str_of(&member, "id"));
        let caret = start + text.chars().count() + 1;
        self.put(&Change {
            start,
            end,
            text: format!("{text} "),
            select: (caret, caret),
        });
        self.stop_naming();
        if id.is_empty() {
            return;
        }
        // After the text, which forgets the names that aren't in it.
        let add = |all: &mut Vec<(String, String)>| {
            all.retain(|(name, _)| *name != text);
            all.push((text.clone(), id.clone()));
        };
        add(&mut self.known.borrow_mut());
        if self.editing.borrow().is_some() {
            add(&mut self.added.borrow_mut());
            self.keep_change(self.all_text());
        } else {
            self.keep(|unsent| add(&mut unsent.mentions));
        }
    }

    // --- Sending -------------------------------------------------------------------

    // feature: chat.send
    fn submit(self: &Rc<Self>) {
        let (Some(w), Some(pane)) = (self.w.upgrade(), self.pane.upgrade()) else {
            return;
        };
        if !self.is_ready() {
            return;
        }
        self.stop_naming();
        self.stop_typing();
        let key = self.key();
        w.chats.sending.borrow_mut().insert(key.clone());
        self.files.set_locked(true);
        self.show_ready();
        let (editing, text) = (self.editing.borrow().clone(), self.all_text());
        let unsent = self.unsent();
        let (this, account) = (self.clone(), pane.key.0.clone());
        let (chat, thread) = (pane.key.1, pane.thread.clone());
        glib::spawn_future_local(async move {
            let done = match &editing {
                Some(message) => {
                    let mentions = still_named(&this.added.borrow(), &text);
                    let params = json!({
                        "account_id": account, "message_id": id_of(message), "text": text,
                        "markup": this.is_marked(), "mentions": mention_params(&mentions),
                    });
                    w.chat_command("chat.edit", params).await
                }
                None => match this.files.checked().await {
                    Ok(files) => {
                        let files: Vec<Value> = {
                            let voices = w.chats.voices.borrow();
                            files.iter().map(|file| file_param(file, &voices)).collect()
                        };
                        let mentions = still_named(&unsent.mentions, &text);
                        let mut params = json!({
                            "account_id": account, "chat_id": chat, "text": text,
                            "markup": true, "mentions": mention_params(&mentions),
                            "reply_to": id_of(&unsent.reply_to),
                            "files": files,
                        });
                        if !thread.is_empty() {
                            params["thread"] = json!(thread);
                        }
                        w.chat_command("chat.send", params).await
                    }
                    Err(err) => {
                        w.say(&plain(&err));
                        false
                    }
                },
            };
            w.chats.sending.borrow_mut().remove(&key);
            if !done {
                w.chats.unsendable.set(w.chats.unsendable.get() + 1);
            }
            if done && editing.is_none() {
                for file in &unsent.files {
                    w.chats.forget_voice(&file.path);
                }
                w.chats
                    .unsent
                    .borrow_mut()
                    .insert(key.clone(), Unsent::default());
                w.save_chat_draft(key.clone());
            }
            if done && let Some(unsent) = w.chats.unsent.borrow_mut().get_mut(&key) {
                unsent.change = None;
            }
            // The chat may have been left and opened again meanwhile.
            for pane in w.chats.open_panes() {
                if pane.draft_key() != key {
                    continue;
                }
                let composer = pane.composer.borrow().clone();
                if let Some(composer) = composer {
                    composer.sent(done, editing.as_ref());
                }
                if done && editing.is_none() {
                    pane.go_to_end();
                }
            }
        });
    }

    // --- Voice messages ----------------------------------------------------

    fn start_recording(self: &Rc<Self>) {
        let Some(w) = self.w.upgrade() else { return };
        if self.is_busy() || self.recording.borrow().is_some() {
            return;
        }
        // Or it would be heard in the message.
        for pane in w.chats.open_panes() {
            if let Some(root) = pane.root.upgrade() {
                pause_all(root.upcast_ref());
            }
        }
        let weak = Rc::downgrade(self);
        let folder = w.core.profile.chat_files();
        let begun = Recording::start(&folder, move || {
            if let Some(this) = weak.upgrade() {
                this.end_recording(false);
            }
        });
        let recording = match begun {
            Ok(recording) => recording,
            Err(err) => return w.say(&plain(&err)),
        };
        self.stop_naming();
        self.recording.replace(Some(recording));
        self.draw_strip();
        self.show_ready();
    }

    fn draw_strip(self: &Rc<Self>) {
        while let Some(old) = self.strip.first_child() {
            self.strip.remove(&old);
        }
        let dot = gtk::Image::from_icon_name("media-record-symbolic");
        dot.add_css_class("error");
        let time = label("0:00", &["numeric"]);
        time.set_hexpand(true);
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .css_classes(["circular"])
                .build()
        };
        let discard = button("user-trash-symbolic", t("composer.voiceNote.discard"));
        discard.add_css_class("flat");
        let send = button(
            "meron-send-symbolic",
            &with_keys("chats.mediaVoice", "Enter"),
        );
        send.add_css_class("suggested-action");
        for (button, sends) in [(&discard, false), (&send, true)] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    if sends {
                        this.end_recording(true);
                    } else {
                        this.drop_recording();
                    }
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(this) = weak.upgrade() {
                this.drop_recording();
            }
            glib::Propagation::Stop
        });
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.set_hexpand(true);
        line.append(&dot);
        line.append(&time);
        line.append(&discard);
        line.append(&send);
        line.add_controller(keys);
        self.strip.append(&line);
        self.show_strip(true);
        send.grab_focus();
        let (weak, time) = (Rc::downgrade(self), time.downgrade());
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let (Some(this), Some(time)) = (weak.upgrade(), time.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let Some(so_far) = this.recording.borrow().as_ref().map(|one| one.so_far()) else {
                return glib::ControlFlow::Break;
            };
            time.set_label(&duration(1000 * so_far.as_secs()));
            glib::ControlFlow::Continue
        });
    }

    fn show_strip(&self, recording: bool) {
        self.strip.set_visible(recording);
        self.line.set_visible(!recording);
    }

    /// Taken, so that it is dealt with once.
    fn take_recording(&self) -> Option<Rc<Recording>> {
        let recording = self.recording.take()?;
        let focused = self.strip.focus_child().is_some();
        self.show_strip(false);
        self.show_ready();
        if focused {
            self.text.grab_focus();
        }
        Some(recording)
    }

    fn drop_recording(&self) {
        if let Some(recording) = self.take_recording() {
            recording.cancel();
        }
    }

    /// Send what was said, as a message of its own. One that isn't sent waits
    /// among the files, as when the chat is left meanwhile.
    fn end_recording(self: &Rc<Self>, send: bool) {
        let Some(recording) = self.take_recording() else {
            return;
        };
        let (Some(w), Some((account, chat, thread))) = (self.w.upgrade(), draft_of(&self.key))
        else {
            return recording.cancel();
        };
        let key = self.key();
        let reply = id_of(&self.unsent().reply_to);
        let mut params = json!({
            "account_id": account, "chat_id": chat, "text": "", "markup": true,
            "mentions": [], "reply_to": reply,
        });
        if !thread.is_empty() {
            params["thread"] = json!(thread);
        }
        if send {
            w.chats.sending.borrow_mut().insert(key.clone());
            self.about_changed();
        }
        glib::spawn_future_local(async move {
            let voice = recording.stop().await;
            let sent = match &voice {
                Ok(voice) if send => {
                    let file = w.chats.keep_voice(voice);
                    params["files"] = json!([file_param(&file, &w.chats.voices.borrow())]);
                    w.chat_command("chat.send", params).await
                }
                _ => false,
            };
            if send {
                w.chats.sending.borrow_mut().remove(&key);
            }
            // What it answered is answered.
            if sent
                && let Some(unsent) = w.chats.unsent.borrow_mut().get_mut(&key)
                && id_of(&unsent.reply_to) == reply
            {
                unsent.reply_to = Value::Null;
            }
            // Before a file is put back: they take none while sending.
            let panes = w.chats.open_panes();
            for pane in panes.iter().filter(|pane| pane.draft_key() == key) {
                let composer = pane.composer.borrow().clone();
                if let Some(composer) = composer {
                    composer.about_changed();
                }
                if sent {
                    pane.go_to_end();
                }
            }
            match voice {
                Ok(voice) if sent => {
                    w.chats.forget_voice(&voice.path.to_string_lossy());
                    // The core forgets a draft with each message: the text
                    // still being written is saved again.
                    w.save_chat_draft(key);
                }
                Ok(voice) => {
                    let file = w.chats.keep_voice(&voice);
                    w.keep_chat_files(&key, vec![file]);
                }
                Err(err) => w.say(&plain(&err)),
            }
        });
    }

    /// What was written went out, or `done` says it didn't.
    fn sent(self: &Rc<Self>, done: bool, edited: Option<&Value>) {
        if done && edited.is_some() {
            self.stop_editing();
        } else if done {
            if self.editing.borrow().is_none() {
                self.put_text("");
            }
            self.files.set_locked(false);
            self.files.clear();
        }
        self.about_changed();
    }
}

impl chats::Chats {
    /// A recording as a file to send.
    fn keep_voice(&self, voice: &Voice) -> Attached {
        let path = voice.path.to_string_lossy().to_string();
        let name = voice.path.file_name().unwrap_or_default();
        self.voices.borrow_mut().insert(path.clone(), voice.clone());
        Attached {
            path,
            name: name.to_string_lossy().to_string(),
            mime: voice.mime.to_string(),
            size: std::fs::metadata(&voice.path).map_or(0, |file| file.len()),
        }
    }

    /// The core has a copy of its own.
    fn forget_voice(&self, path: &str) {
        if let Some(voice) = self.voices.borrow_mut().remove(path) {
            recorder::remove(&voice.path);
        }
    }
}

impl Window {
    // feature: chat.drafts
    /// Have the core keep what is written in a chat, for the next start. One
    /// after the other, so that an older text never replaces a newer one.
    pub fn save_chat_draft(self: &Rc<Self>, key: String) {
        self.save_chat_files();
        let unsaved = &self.chats.unsaved;
        if !unsaved.borrow().contains(&key) {
            unsaved.borrow_mut().push(key);
        }
        if self.chats.saving.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let next = w.chats.unsaved.borrow_mut().pop();
                let Some(key) = next else { break };
                w.send_chat_draft(&key).await;
            }
            w.chats.saving.set(false);
        });
    }

    /// Files that were still being looked at as their chat was left: they go to
    /// the box it is written in now, or wait for it.
    fn keep_chat_files(&self, key: &str, files: Vec<Attached>) {
        let panes = self.chats.open_panes();
        let pane = panes.iter().find(|pane| pane.draft_key() == key);
        let composer = pane.and_then(|pane| pane.composer.borrow().clone());
        if let Some(composer) = composer {
            let files = files.iter().map(|file| gio::File::for_path(&file.path));
            return composer.files.add(files.collect(), self.toasts.clone());
        }
        self.chats
            .unsent
            .borrow_mut()
            .entry(key.to_string())
            .or_default()
            .files
            .extend(files);
        self.save_chat_files();
    }

    async fn send_chat_draft(&self, key: &str) {
        let kept = self.chats.unsent.borrow().get(key).cloned();
        let (Some(kept), Some((account, chat, thread))) = (kept, draft_of(key)) else {
            return;
        };
        let params = json!({
            "account_id": account, "chat_id": chat, "thread": thread, "text": kept.text,
            "reply_to": id_of(&kept.reply_to), "mentions": mention_params(&kept.mentions),
        });
        // It is still here, and saved again with the next change.
        let _ = self.core.call("chat.saveDraft", params).await;
    }

    /// Save the chats' drafts that wait to be: the window may not be back.
    /// Whether there is any, or one on its way, or a message is.
    pub fn flush_chat_drafts(&self) -> bool {
        for pane in self.chats.open_panes() {
            if let Some(composer) = pane.composer.borrow().as_ref() {
                composer.flush();
            }
        }
        self.chats.is_busy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a look makes of a text whose selection is between the bars, with
    /// the selection it leaves marked the same way.
    fn looked(marked: &str, look: Look) -> String {
        let from = marked.chars().position(|c| c == '¦').unwrap();
        let text = marked.replace('¦', "");
        let to = marked.chars().count() - 1;
        let last = marked.chars().rev().position(|c| c == '¦').unwrap();
        let to = (to - last).saturating_sub(1).max(from);
        let change = format(&text, from, to, look);
        let all: Vec<char> = text.chars().collect();
        let mut out: Vec<char> = all[..change.start].to_vec();
        out.extend(change.text.chars());
        out.extend(&all[change.end..]);
        out.insert(change.select.1, '¦');
        out.insert(change.select.0, '¦');
        out.into_iter().collect()
    }

    #[test]
    fn a_look_is_put_around_the_words_and_taken_away_again() {
        assert_eq!(looked("a¦ é b ¦c", Look::Bold), "a **¦é b¦** c");
        assert_eq!(looked("a **¦é b¦** c", Look::Bold), "a ¦é b¦ c");
        assert_eq!(looked("¦**é b**¦", Look::Bold), "¦é b¦");
        assert_eq!(looked("¦¦", Look::Italic), "_¦¦_");
        assert_eq!(looked("¦a\nb¦", Look::Code), "```\n¦a\nb¦\n```");
        assert_eq!(looked("¦a¦", Look::Code), "`¦a¦`");
    }

    #[test]
    fn a_link_waits_for_its_address() {
        assert_eq!(looked("¦here¦", Look::Link), "[here](¦https://¦)");
        assert_eq!(looked("¦¦", Look::Link), "[¦¦](https://)");
    }

    #[test]
    fn whole_lines_are_quoted() {
        assert_eq!(looked("a\nb¦c\nd¦\ne", Look::Quote), "a\n> bc\n> d¦¦\ne");
        assert_eq!(looked("¦> a\n> b¦", Look::Quote), "a\nb¦¦");
    }

    #[test]
    fn a_name_is_looked_for_after_an_at_sign() {
        let at = |text: &str| mention_at(text, text.chars().count());
        assert_eq!(at("é @ad"), Some((2, "ad".to_string())));
        assert_eq!(at("@"), Some((0, String::new())));
        assert_eq!(at("你@b"), Some((1, "b".to_string())));
        assert_eq!(at("me@ex"), None);
        assert_eq!(at("@ada and"), None);
    }

    #[test]
    fn a_name_taken_out_means_nobody() {
        let all = [
            ("@Ada".to_string(), "a".to_string()),
            ("@Ben".to_string(), "b".to_string()),
        ];
        assert_eq!(still_named(&all, "hi @Ben!"), all[1..]);
    }

    #[test]
    fn a_draft_is_kept_by_its_chat_and_thread() {
        assert_eq!(draft_of("a-1:5"), Some(("a-1", 5, "")));
        assert_eq!(draft_of("a-1:5#$x:y#z"), Some(("a-1", 5, "$x:y#z")));
    }
}
