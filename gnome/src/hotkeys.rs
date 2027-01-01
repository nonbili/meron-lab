//! The keyboard shortcuts, as in Meron: the same ones by default, changed in
//! Preferences, and kept where Meron keeps its own, so a change made in one
//! app holds in the others. Those with Ctrl or Alt work anywhere; a single
//! key only where nothing is being typed and no dialog is open.

use super::chat_sources::is_chat;
use super::i18n::{Msg, msg, t, tf};
use super::settings::SettingsDialog;
use super::{Window, str_of};
use adw::prelude::*;
use gtk::glib::translate::from_glib;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const OVERRIDES: &str = "shortcut_overrides";

/// The names of the buttons in a conversation that a key presses.
pub const ARCHIVE: &str = "key-archive";
pub const DELETE: &str = "key-delete";
pub const STAR: &str = "key-star";
pub const UNREAD: &str = "key-unread";
pub const DETAILS: &str = "key-details";
pub const FORMATTING: &str = "key-formatting";
pub const REPLY: &str = "key-reply";
pub const REPLY_ALL: &str = "key-reply-all";
pub const FORWARD: &str = "key-forward";
pub const FULL_EDITOR: &str = "key-full-editor";
pub const FIND: &str = "key-find";
/// The quick reply's text, and the view a conversation scrolls in.
pub const QUICK_REPLY: &str = "key-quick-reply";
pub const SCROLLED: &str = "key-scrolled";

/// A key with what is held, as Meron stores it: `key` as a browser names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chord {
    ctrl: bool,
    shift: bool,
    alt: bool,
    key: String,
}

const fn bare(key: &'static str) -> Usual {
    Usual {
        ctrl: false,
        shift: false,
        key,
    }
}

const fn ctrl(key: &'static str) -> Usual {
    Usual {
        ctrl: true,
        shift: false,
        key,
    }
}

const fn shifted(usual: Usual) -> Usual {
    Usual {
        shift: true,
        ..usual
    }
}

struct Usual {
    ctrl: bool,
    shift: bool,
    key: &'static str,
}

pub struct Shortcut {
    /// Meron's name for it.
    pub id: &'static str,
    title: Msg,
    pub group: Msg,
    usual: Usual,
    /// The window action it runs.
    action: &'static str,
}

const fn key(
    id: &'static str,
    title: Msg,
    group: Msg,
    usual: Usual,
    action: &'static str,
) -> Shortcut {
    Shortcut {
        id,
        title,
        group,
        usual,
        action,
    }
}

/// How long the arrow keys leave a conversation in a list alone before it opens.
const RESTS: std::time::Duration = std::time::Duration::from_millis(150);

const GENERAL: Msg = msg("settings.sections.general");
const CONVERSATIONS: Msg = msg("shortcuts.threads");
const GO_TO: Msg = msg("settings.sections.sideNav");

pub const GROUPS: [Msg; 3] = [GENERAL, CONVERSATIONS, GO_TO];

pub static SHORTCUTS: [Shortcut; 33] = [
    key(
        "palette.open",
        msg("palette.label"),
        GENERAL,
        ctrl("k"),
        "palette",
    ),
    key(
        "compose.new",
        msg("composer.actions.newMessage"),
        GENERAL,
        ctrl("n"),
        "compose",
    ),
    key("eml.open", msg("eml.open"), GENERAL, ctrl("o"), "open-eml"),
    key(
        "mail.sync",
        msg("threads.actions.syncMailbox"),
        GENERAL,
        shifted(ctrl("r")),
        "sync",
    ),
    key(
        "search.global",
        msg("threads.searchMessages"),
        GENERAL,
        shifted(ctrl("f")),
        "search",
    ),
    key(
        "view.toggle",
        msg("shortcuts.toggleView"),
        GENERAL,
        shifted(ctrl("v")),
        "toggle-view",
    ),
    key(
        "settings.open",
        msg("settings.label"),
        GENERAL,
        ctrl(","),
        "preferences",
    ),
    key(
        "shortcuts.help",
        msg("shortcuts.title"),
        GENERAL,
        shifted(ctrl("?")),
        "shortcuts",
    ),
    key(
        "app.quit",
        msg("store.newer.quit"),
        GENERAL,
        ctrl("q"),
        "quit",
    ),
    key(
        "thread.next",
        msg("shortcuts.nextThread"),
        CONVERSATIONS,
        bare("j"),
        "next-thread",
    ),
    key(
        "thread.prev",
        msg("shortcuts.previousThread"),
        CONVERSATIONS,
        bare("k"),
        "previous-thread",
    ),
    key(
        "thread.archive",
        msg("notification.actionArchive"),
        CONVERSATIONS,
        bare("e"),
        "press-archive",
    ),
    key(
        "thread.star",
        msg("chat.star"),
        CONVERSATIONS,
        bare("s"),
        "press-star",
    ),
    key(
        "thread.unread",
        msg("threads.actions.markAsUnread"),
        CONVERSATIONS,
        bare("u"),
        "press-unread",
    ),
    key(
        "thread.delete",
        msg("buttons.delete"),
        CONVERSATIONS,
        shifted(bare("#")),
        "press-delete",
    ),
    key(
        "tab.close",
        msg("chat.closeTab"),
        CONVERSATIONS,
        ctrl("w"),
        "close-tab",
    ),
    key(
        "search.thread",
        msg("chat.searchThread"),
        CONVERSATIONS,
        ctrl("f"),
        "find",
    ),
    key(
        "message.pageDown",
        msg("shortcuts.pageDown"),
        CONVERSATIONS,
        bare(" "),
        "page-down",
    ),
    key(
        "message.pageUp",
        msg("shortcuts.pageUp"),
        CONVERSATIONS,
        shifted(bare(" ")),
        "page-up",
    ),
    key(
        "thread.details",
        msg("chat.conversationDetails"),
        CONVERSATIONS,
        bare("i"),
        "press-details",
    ),
    key(
        "thread.viewMode",
        msg("settings.account.renderHtmlMessages"),
        CONVERSATIONS,
        bare("h"),
        "press-formatting",
    ),
    key(
        "reply.focus",
        msg("chat.actions.reply"),
        CONVERSATIONS,
        bare("r"),
        "quick-reply",
    ),
    key(
        "reply.all",
        msg("chat.actions.replyAll"),
        CONVERSATIONS,
        bare("a"),
        "press-reply-all",
    ),
    key(
        "compose.replyFull",
        msg("shortcuts.replyFull"),
        CONVERSATIONS,
        ctrl("e"),
        "press-full-editor",
    ),
    key(
        "view.rail1",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("1"),
        "rail-1",
    ),
    key(
        "view.rail2",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("2"),
        "rail-2",
    ),
    key(
        "view.rail3",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("3"),
        "rail-3",
    ),
    key(
        "view.rail4",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("4"),
        "rail-4",
    ),
    key(
        "view.rail5",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("5"),
        "rail-5",
    ),
    key(
        "view.rail6",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("6"),
        "rail-6",
    ),
    key(
        "view.rail7",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("7"),
        "rail-7",
    ),
    key(
        "view.rail8",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("8"),
        "rail-8",
    ),
    key(
        "view.rail9",
        msg("shortcuts.sideNavItem"),
        GO_TO,
        ctrl("9"),
        "rail-9",
    ),
];

/// The other names browsers and GDK have for the same keys.
const NAMES: [(&str, gdk::Key); 16] = [
    (" ", gdk::Key::space),
    ("Enter", gdk::Key::Return),
    ("Tab", gdk::Key::Tab),
    ("Backspace", gdk::Key::BackSpace),
    ("Delete", gdk::Key::Delete),
    ("Insert", gdk::Key::Insert),
    ("Escape", gdk::Key::Escape),
    ("Home", gdk::Key::Home),
    ("End", gdk::Key::End),
    ("PageUp", gdk::Key::Page_Up),
    ("PageDown", gdk::Key::Page_Down),
    ("ArrowUp", gdk::Key::Up),
    ("ArrowDown", gdk::Key::Down),
    ("ArrowLeft", gdk::Key::Left),
    ("ArrowRight", gdk::Key::Right),
    ("Tab", gdk::Key::ISO_Left_Tab),
];

/// The key that types `c`.
fn key_of(c: char) -> gdk::Key {
    // SAFETY: any character has a key value, and any key value makes a Key.
    unsafe { from_glib(gdk::ffi::gdk_unicode_to_keyval(c.into())) }
}

/// What the key at `code` types on a US keyboard, by the codes of X11.
fn us_key(code: u32) -> Option<char> {
    [(24, "qwertyuiop"), (38, "asdfghjkl"), (52, "zxcvbnm")]
        .iter()
        .find_map(|(first, row)| row.chars().nth(code.checked_sub(*first)? as usize))
}

/// The Latin letter on a key that types one of another script, as on a
/// Russian keyboard: shortcuts are named by those. By the user's own Latin
/// layout where they have one. None where the key needs no such help.
pub fn latin(key: gdk::Key, code: u32) -> Option<gdk::Key> {
    let other = |c: char| c.is_alphabetic() && !c.is_ascii() && !('\u{c0}'..'\u{250}').contains(&c);
    key.to_unicode().filter(|c| other(*c))?;
    let latin = |key: &gdk::Key| key.to_unicode().is_some_and(|c| c.is_ascii_alphabetic());
    let layouts = gdk::Display::default().and_then(|display| display.map_keycode(code));
    layouts
        .into_iter()
        .flatten()
        .filter(|(at, _)| at.level() == 0)
        .map(|(_, key)| key)
        .find(latin)
        .or_else(|| us_key(code).map(key_of))
}

impl Chord {
    /// One stored, where it is whole.
    fn read(value: &Value) -> Option<Chord> {
        let key = value["key"].as_str().filter(|key| !key.is_empty())?;
        let held = |name: &str| value[name] == true;
        Some(Chord {
            ctrl: held("mod"),
            shift: held("shift"),
            alt: held("alt"),
            key: key.to_string(),
        })
    }

    fn stored(&self) -> Value {
        let mut value = json!({ "key": self.key });
        for (name, held) in [("mod", self.ctrl), ("shift", self.shift), ("alt", self.alt)] {
            if held {
                value[name] = json!(true);
            }
        }
        value
    }

    /// The key pressed. None for a modifier alone, or a key that types
    /// nothing and has no name here.
    fn pressed(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<Chord> {
        // With Super and the like, it is the desktop's.
        let others = gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::HYPER_MASK
            | gdk::ModifierType::META_MASK;
        if modifiers.intersects(others) {
            return None;
        }
        let named = NAMES
            .iter()
            .find(|(_, known)| *known == key)
            .map(|(name, _)| name.to_string());
        let function = || {
            let name = key.name()?;
            let number = name.strip_prefix('F')?;
            number.parse::<u8>().is_ok().then(|| name.to_string())
        };
        let typed = || {
            let typed = key.to_unicode().filter(|c| !c.is_control())?;
            Some(typed.to_lowercase().to_string())
        };
        Some(Chord {
            ctrl: modifiers.contains(gdk::ModifierType::CONTROL_MASK),
            shift: modifiers.contains(gdk::ModifierType::SHIFT_MASK),
            alt: modifiers.contains(gdk::ModifierType::ALT_MASK),
            key: named.or_else(function).or_else(typed)?,
        })
    }

    fn is_bare(&self) -> bool {
        !self.ctrl && !self.alt
    }

    /// Whether Shift is part of which character the key types, so whether it
    /// is held says nothing more: "?" is Shift+/ on one keyboard and a key of
    /// its own on another.
    fn shift_is_in_key(&self) -> bool {
        let mut chars = self.key.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_alphanumeric() && c != ' ')
    }

    fn matches(&self, other: &Chord) -> bool {
        self.key.to_lowercase() == other.key.to_lowercase()
            && (self.ctrl, self.alt) == (other.ctrl, other.alt)
            && (self.shift == other.shift || self.shift_is_in_key())
    }

    /// As GTK writes it.
    pub fn accelerator(&self) -> String {
        let key = NAMES
            .iter()
            .find(|(name, _)| *name == self.key)
            .map(|(_, key)| *key)
            .or_else(|| {
                let mut chars = self.key.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Some(key_of(c)),
                    _ => None,
                }
            });
        let name = key.and_then(|key| key.name()).map(|name| name.to_string());
        let mut text = String::new();
        if self.ctrl {
            text.push_str("<Control>");
        }
        if self.alt {
            text.push_str("<Alt>");
        }
        if self.shift && !self.shift_is_in_key() {
            text.push_str("<Shift>");
        }
        text.push_str(name.as_deref().unwrap_or(&self.key));
        text
    }

    /// As people read it.
    fn label(&self) -> String {
        gtk::accelerator_parse(self.accelerator()).map_or_else(
            || self.key.clone(),
            |(key, modifiers)| gtk::accelerator_get_label(key, modifiers).to_string(),
        )
    }
}

impl Shortcut {
    /// What it does. Those to an item of the siderail differ by its number.
    pub fn title(&self) -> String {
        match self.id.strip_prefix("view.rail") {
            Some(n) => tf("shortcuts.sideNavItem", &[("n", &n)]),
            None => self.title.t().to_string(),
        }
    }

    fn usual(&self) -> Chord {
        Chord {
            ctrl: self.usual.ctrl,
            shift: self.usual.shift,
            alt: false,
            key: self.usual.key.to_string(),
        }
    }

    /// What it is set to: `overrides` has those changed.
    pub fn chord(&self, overrides: &Value) -> Chord {
        Chord::read(&overrides[self.id]).unwrap_or_else(|| self.usual())
    }
}

/// The shortcut a chord belongs to.
fn steps_rows(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(key, Key::Up | Key::Down | Key::KP_Up | Key::KP_Down)
}

fn holder(chord: &Chord, overrides: &Value) -> Option<&'static Shortcut> {
    SHORTCUTS
        .iter()
        .find(|known| known.chord(overrides).matches(chord))
}

/// `overrides` with `shortcut` on `chord`, or as usual again.
fn changed(overrides: &Value, shortcut: &Shortcut, chord: Option<Chord>) -> Value {
    let mut all = overrides.as_object().cloned().unwrap_or_default();
    match chord.filter(|chord| *chord != shortcut.usual()) {
        Some(chord) => all.insert(shortcut.id.to_string(), chord.stored()),
        None => all.remove(shortcut.id),
    };
    Value::Object(all)
}

/// What the button of a conversation's action `id`, by Meron's name for it, is
/// called: as the key for it finds it, where there is one.
pub fn tool_name(id: &str) -> String {
    match id {
        "reply" => REPLY.into(),
        "replyAll" => REPLY_ALL.into(),
        "forward" => FORWARD.into(),
        "archive" => ARCHIVE.into(),
        "delete" => DELETE.into(),
        "star" => STAR.into(),
        id => format!("tool-{id}"),
    }
}

/// The first widget in `root` called `name`, menus included.
pub fn named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    let mut look = vec![root.clone()];
    while let Some(widget) = look.pop() {
        if widget.widget_name() == name {
            return Some(widget);
        }
        let mut child = widget.last_child();
        while let Some(next) = child {
            child = next.prev_sibling();
            look.push(next);
        }
    }
    None
}

/// Whether what is typed goes into `focus`.
fn in_side_panel(focus: &gtk::Widget) -> bool {
    let mut at = Some(focus.clone());
    while let Some(widget) = at {
        if widget.has_css_class("side-panel") {
            return true;
        }
        at = widget.parent();
    }
    false
}

fn is_typing(focus: &gtk::Widget) -> bool {
    focus.is::<gtk::Text>() || focus.is::<gtk::TextView>() || super::web_page::is_page(focus)
}

impl Window {
    /// The keys an action is on now, as GTK writes them.
    pub fn accelerator(&self, id: &str) -> String {
        let overrides = self.prefs.get(OVERRIDES);
        SHORTCUTS
            .iter()
            .find(|known| known.id == id)
            .map(|known| known.chord(&overrides).accelerator())
            .unwrap_or_default()
    }

    /// The conversation in front, to act on. None where none is on screen,
    /// or a message being written is.
    pub fn conversation_in_front(&self) -> Option<gtk::Widget> {
        self.tabs
            .selected_page()
            .filter(|_| self.reader_shown())
            .map(|page| page.child().upcast())
    }

    /// Press the button called `name` in the conversation in front.
    fn press(self: &Rc<Self>, name: &str) -> bool {
        // Those picked together come first, then the one the keyboard is on
        // in a list: that is the one highlighted, whichever is open.
        if self.press_for_picks(name) || self.press_for_row(name) {
            return true;
        }
        let button = self
            .conversation_in_front()
            .and_then(|page| named(&page, name))
            .and_downcast::<gtk::Button>()
            .filter(|button| button.is_sensitive());
        if let Some(button) = &button {
            button.emit_clicked();
        }
        button.is_some()
    }

    /// Look through the chat open among the chats.
    fn find_in_chat(self: &Rc<Self>) -> bool {
        let open = self.chats.view.place.visible_child();
        let button = open
            .filter(|_| self.on_chats())
            .and_then(|open| named(&open, FIND))
            .and_downcast::<gtk::Button>()
            .filter(|button| button.is_sensitive());
        if let Some(button) = &button {
            button.emit_clicked();
        }
        button.is_some()
    }

    /// The actions the keys run, and the keys themselves.
    pub fn wire_hotkeys(self: &Rc<Self>) {
        self.action("search", |w| {
            if w.on_board() {
                w.board.search.grab_focus();
            } else if w.on_chats() {
                w.chats.view.focus_search();
            } else {
                w.search.grab_focus();
            }
        });
        self.action("find", |w| {
            // Without a conversation to look in, the mail is searched.
            if !w.press(FIND) && !w.find_in_chat() {
                w.run_action("search");
            }
        });
        self.action("toggle-view", |w| {
            let board = !w.on_board();
            w.show_board(board);
        });
        self.action("next-thread", |w| w.step_thread(1));
        self.action("previous-thread", |w| w.step_thread(-1));
        self.action("page-down", |w| w.page_conversation(1.0));
        self.action("page-up", |w| w.page_conversation(-1.0));
        self.action("quick-reply", |w| {
            let Some(page) = w.conversation_in_front() else {
                return;
            };
            if let Some(text) = named(&page, QUICK_REPLY) {
                // Hidden, for who has something else at the bottom.
                let mut around = Some(text.clone());
                while let Some(widget) = around.filter(|widget| *widget != page) {
                    widget.set_visible(true);
                    around = widget.parent();
                }
                text.grab_focus();
            }
        });
        self.action("press-reply-all", |w| {
            if !w.press(REPLY_ALL) {
                w.press(REPLY);
            }
        });
        for (action, name) in [
            ("press-archive", ARCHIVE),
            ("press-delete", DELETE),
            ("press-star", STAR),
            ("press-unread", UNREAD),
            ("press-details", DETAILS),
            ("press-formatting", FORMATTING),
            ("press-full-editor", FULL_EDITOR),
        ] {
            self.action(action, move |w| {
                w.press(name);
            });
        }
        for slot in 1..=9 {
            self.action(&format!("rail-{slot}"), move |w| w.go_to_rail(slot));
        }

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, code, modifiers| {
            let named = latin(key, code);
            let pressed = |w: Rc<Self>| {
                w.link_key(named.unwrap_or(key), modifiers)
                    || w.plain_paste(named.unwrap_or(key), modifiers)
                    || w.bare_key(key, modifiers)
                    || named.is_some_and(|key| w.bare_key(key, modifiers))
            };
            match w.upgrade().is_some_and(pressed) {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        let w = Rc::downgrade(self);
        keys.connect_key_released(move |_, key, _, _| {
            if let Some(w) = w.upgrade()
                && steps_rows(key)
                && w.row_stepping.take()
            {
                w.open_where_it_rests();
            }
        });
        self.window.add_controller(keys);
        self.follow_hotkeys();
    }

    /// Put the shortcuts on the keys they are set to.
    pub fn follow_hotkeys(&self) {
        let Some(app) = self.window.application() else {
            return;
        };
        let overrides = self.prefs.get(OVERRIDES);
        for shortcut in &SHORTCUTS {
            let chord = shortcut.chord(&overrides);
            let accelerator = chord.accelerator();
            // A single key would be taken from what is being typed.
            let keys: Vec<&str> = if chord.is_bare() {
                Vec::new()
            } else {
                vec![&accelerator]
            };
            app.set_accels_for_action(&format!("win.{}", shortcut.action), &keys);
        }
    }

    /// Ctrl+K adds a link in formatted text, as in Meron, before it is the
    /// command palette's. Whether it did.
    fn link_key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let held = modifiers & gtk::accelerator_get_default_mod_mask();
        key.to_lower() == gdk::Key::k
            && held == gdk::ModifierType::CONTROL_MASK
            && gtk::prelude::GtkWindowExt::focus(&self.window)
                .is_some_and(|focus| focus.activate_action("rich.link", None).is_ok())
    }

    /// Ctrl+Shift+V pastes without formatting where one writes, as in many
    /// apps, before it switches the view. Whether it did.
    fn plain_paste(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let held = modifiers & gtk::accelerator_get_default_mod_mask();
        if key.to_lower() != gdk::Key::v
            || held != gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK
        {
            return false;
        }
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let Some(focus) = focus.filter(is_typing) else {
            return false;
        };
        let Some(view) = focus.downcast_ref::<gtk::TextView>() else {
            // One line has no formatting to begin with.
            return focus.activate_action("clipboard.paste", None).is_ok();
        };
        let view = view.clone();
        glib::spawn_future_local(async move {
            if let Ok(Some(text)) = view.clipboard().read_text_future().await {
                let (buffer, editable) = (view.buffer(), view.is_editable());
                buffer.begin_user_action();
                buffer.delete_selection(true, editable);
                buffer.insert_interactive_at_cursor(&text, editable);
                buffer.end_user_action();
                view.scroll_mark_onscreen(&buffer.get_insert());
            }
        });
        true
    }

    /// A key pressed in the window. Whether it was a shortcut.
    fn bare_key(self: &Rc<Self>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        if key == gdk::Key::Escape {
            // It closes the conversation: none opens by itself after it.
            self.row_steps.set(self.row_steps.get() + 1);
            self.row_stepping.set(false);
        }
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focus.as_ref().is_some_and(is_typing) || self.window.visible_dialog().is_some() {
            return false;
        }
        // A menu that is open has the keys.
        let in_menu = |focus: &gtk::Widget| focus.ancestor(gtk::Popover::static_type()).is_some();
        if focus.as_ref().is_some_and(in_menu) || self.on_calendar() || self.on_chats() {
            return false;
        }
        if key == gdk::Key::Escape && self.is_picking() {
            self.clear_picks();
            return true;
        }
        if key == gdk::Key::Menu
            || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK))
        {
            return self.offer_focused();
        }
        let held = modifiers & gtk::accelerator_get_default_mod_mask();
        let set = |chord: Chord| holder(&chord, &self.prefs.get(OVERRIDES)).is_some();
        if steps_rows(key)
            && held.is_empty()
            && !self.is_picking()
            && !Chord::pressed(key, modifiers).is_some_and(set)
            && self.focused_row().is_some()
        {
            // The list takes the key, and moves by it. What it stops on opens
            // once the key is let go.
            self.row_steps.set(self.row_steps.get() + 1);
            self.row_stepping.set(true);
            return false;
        }
        let Some(chord) = Chord::pressed(key, modifiers).filter(Chord::is_bare) else {
            return false;
        };
        // Space presses the button it is on.
        let pressing = |focus: &gtk::Widget| {
            focus.is::<gtk::Button>()
                || focus.is::<gtk::CheckButton>()
                || focus.is::<gtk::Switch>()
                // A minimized column of the board, pressed like one.
                || focus.has_css_class("minimized")
                // Of the side panel, which has days, tasks and more to choose.
                || in_side_panel(focus)
        };
        if chord.key == " " && focus.as_ref().is_some_and(pressing) {
            return false;
        }
        let set = holder(&chord, &self.prefs.get(OVERRIDES));
        // Delete, unless it was given to a shortcut, is only for a
        // conversation picked in a list.
        if set.is_none() && chord.key == "Delete" && !chord.shift {
            let in_list = |focus: &gtk::Widget| {
                focus
                    .ancestor(gtk::ListBox::static_type())
                    .is_some_and(|list| list.has_css_class("thread-list"))
            };
            return focus.as_ref().is_some_and(in_list) && self.press(DELETE);
        }
        let Some(shortcut) = set else {
            return false;
        };
        self.run_action(shortcut.action);
        true
    }

    fn run_action(&self, name: &str) {
        let _ = WidgetExt::activate_action(&self.window, &format!("win.{name}"), None);
    }

    /// Open the conversation `step` places on in the list shown: the mail
    /// list, or the board's column the open one is in.
    fn step_thread(self: &Rc<Self>, step: i32) {
        let (list, threads) = if self.on_board() {
            let Some(found) = self.board_list_in_use() else {
                return;
            };
            found
        } else {
            (self.thread_list.clone(), self.threads.borrow().clone())
        };
        let mut next = match list.selected_row() {
            Some(row) => row.index() + step,
            None => 0,
        };
        // Chats are stepped over: one opens to be written in, which takes the
        // keys.
        let chat_at = |at: i32| {
            let row = usize::try_from(at).ok().and_then(|at| threads.get(at));
            row.is_some_and(is_chat)
        };
        while chat_at(next) {
            next += step;
        }
        let Some(row) = list.row_at_index(next) else {
            return;
        };
        let Some(thread) = usize::try_from(next).ok().and_then(|at| threads.get(at)) else {
            return;
        };
        list.select_row(Some(&row));
        row.grab_focus();
        self.open_row(&row, thread.clone());
    }

    /// Open the conversation the arrow keys leave the keyboard on, as in Meron,
    /// but none of those passed on the way, which would be read by it.
    fn open_where_it_rests(self: &Rc<Self>) {
        let step = self.row_steps.get() + 1;
        self.row_steps.set(step);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(RESTS, move || {
            let Some(w) = w.upgrade().filter(|w| w.row_steps.get() == step) else {
                return;
            };
            // In a narrow window it would take the place of the list.
            if w.is_picking() || (!w.on_board() && w.inner.is_collapsed()) {
                return;
            }
            let Some((_, row, thread)) = w.focused_row() else {
                return;
            };
            // A chat opens to be written in, and a draft in the editor, which
            // both take the keys.
            let draft = str_of(&thread, "folder_role") == "drafts"
                && str_of(&thread, "account_id") != "local";
            let id = str_of(&thread, "thread_id");
            // Another passed before may be about to take the place of it.
            let picked = w.open_thread_id.borrow().clone();
            let stays = picked.is_none_or(|picked| picked == id);
            let front = w.tabs.selected_page().filter(|_| w.reader_shown());
            let shown = front.and_then(|page| page.keyword());
            if is_chat(&thread) || draft || (stays && shown.is_some_and(|open| open == id)) {
                return;
            }
            w.open_row(&row, thread);
            row.grab_focus();
        });
    }

    fn page_conversation(&self, pages: f64) {
        let scrolled = self
            .conversation_in_front()
            .and_then(|page| named(&page, SCROLLED));
        if let Some(scrolled) = scrolled {
            let _ = scrolled.activate_action("reading.page", Some(&pages.to_variant()));
        }
    }

    /// Add to the tooltips of the strip's items the keys that open them.
    pub fn show_rail_keys(&self) {
        let overrides = self.prefs.get(OVERRIDES);
        let keys = SHORTCUTS
            .iter()
            .filter(|known| known.id.starts_with("view.rail"))
            .map(|known| known.chord(&overrides).label());
        let rows = (0..)
            .map_while(|at| self.mailboxes.row_at_index(at))
            // Its own: the strip may be out of sight itself.
            .filter(|row| row.get_visible());
        for (row, keys) in rows.zip(keys) {
            let name = row.tooltip_text().unwrap_or_default();
            row.set_tooltip_text(Some(&format!("{name} ({keys})")));
        }
    }

    /// Open the strip's item in `slot`, counted from 1 among those shown.
    fn go_to_rail(&self, slot: usize) {
        let mut at = 0;
        let mut left = slot;
        while let Some(row) = self.mailboxes.row_at_index(at) {
            if row.is_visible() {
                left -= 1;
                if left == 0 {
                    self.mailboxes.select_row(Some(&row));
                    row.emit_activate();
                    return;
                }
            }
            at += 1;
        }
    }

    /// Preferences: a row that leads to the shortcuts, to change them.
    pub fn hotkeys_row(self: &Rc<Self>, dialog: &SettingsDialog) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(t("shortcuts.title"))
            .activatable(true)
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let (w, dialog) = (Rc::downgrade(self), dialog.downgrade());
        row.connect_activated(move |_| {
            if let (Some(w), Some(dialog)) = (w.upgrade(), dialog.upgrade()) {
                dialog.push_subpage(&w.hotkeys_page());
            }
        });
        row
    }

    fn hotkeys_page(self: &Rc<Self>) -> adw::NavigationPage {
        let page = adw::PreferencesPage::new();
        for title in GROUPS {
            let group = adw::PreferencesGroup::builder().title(title.t()).build();
            for shortcut in SHORTCUTS.iter().filter(|known| known.group == title) {
                group.add(&self.hotkey_row(shortcut));
            }
            page.add(&group);
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        adw::NavigationPage::new(&view, t("shortcuts.title"))
    }

    fn hotkey_row(self: &Rc<Self>, shortcut: &'static Shortcut) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(shortcut.title())
            .activatable(true)
            .build();
        let keys = gtk::Label::builder().css_classes(["dim-label"]).build();
        let reset = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text(t("shortcuts.resetOne"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        row.add_suffix(&keys);
        row.add_suffix(&reset);
        let show = {
            let (w, keys, reset) = (Rc::downgrade(self), keys.downgrade(), reset.downgrade());
            Rc::new(move || {
                let (Some(w), Some(keys), Some(reset)) =
                    (w.upgrade(), keys.upgrade(), reset.upgrade())
                else {
                    return;
                };
                let chord = shortcut.chord(&w.prefs.get(OVERRIDES));
                keys.set_label(&chord.label());
                reset.set_visible(chord != shortcut.usual());
            })
        };
        show();
        let put = {
            let w = Rc::downgrade(self);
            Rc::new(move |chord: Option<Chord>| {
                let (w, show) = (w.clone(), show.clone());
                glib::spawn_future_local(async move {
                    let Some(w) = w.upgrade() else { return };
                    let overrides = w.prefs.get(OVERRIDES);
                    let next = chord.clone().unwrap_or_else(|| shortcut.usual());
                    if let Some(taken) =
                        holder(&next, &overrides).filter(|taken| taken.id != shortcut.id)
                    {
                        w.say_in_front(&tf("shortcuts.conflict", &[("name", &taken.title())]));
                        return;
                    }
                    if w.change_pref(OVERRIDES, changed(&overrides, shortcut, chord))
                        .await
                    {
                        show();
                    }
                });
            })
        };
        let putting = put.clone();
        reset.connect_clicked(move |_| putting(None));
        row.connect_activated(move |row| {
            let put = put.clone();
            let row = row.clone();
            glib::spawn_future_local(async move {
                if let Some(chord) = ask_keys(&row, &shortcut.title()).await {
                    put(Some(chord));
                }
            });
        });
        row
    }
}

/// The next keys pressed. None when canceled, as Esc does.
async fn ask_keys(over: &impl IsA<gtk::Widget>, title: &str) -> Option<Chord> {
    let ask = adw::AlertDialog::new(Some(title), Some(t("shortcuts.pressKeys")));
    ask.add_response("cancel", t("buttons.cancel"));
    ask.set_close_response("cancel");
    let got: Rc<RefCell<Option<Chord>>> = Rc::default();
    let done = Rc::new(Cell::new(false));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (asking, taking) = (ask.downgrade(), got.clone());
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if matches!(
            key,
            gdk::Key::Escape | gdk::Key::Tab | gdk::Key::ISO_Left_Tab
        ) || done.get()
        {
            return glib::Propagation::Proceed;
        }
        if let Some(chord) = Chord::pressed(key, modifiers) {
            done.set(true);
            taking.replace(Some(chord));
            if let Some(ask) = asking.upgrade() {
                ask.close();
            }
        }
        glib::Propagation::Stop
    });
    ask.add_controller(keys);
    ask.choose_future(Some(over)).await;
    got.take()
}

/// Lets `page-down` and `page-up` move what `widget` shows.
pub fn pages(widget: &impl IsA<gtk::Widget>, page: impl Fn(f64) + 'static) {
    let group = gio::SimpleActionGroup::new();
    let action = gio::SimpleAction::new("page", Some(glib::VariantTy::DOUBLE));
    action.connect_activate(move |_, pages| {
        if let Some(pages) = pages.and_then(|pages| pages.get::<f64>()) {
            page(pages);
        }
    });
    group.add_action(&action);
    widget.insert_action_group("reading", Some(&group));
    widget.set_widget_name(SCROLLED);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> gdk::ModifierType {
        gdk::ModifierType::empty()
    }

    #[test]
    fn every_group_is_listed_once() {
        for (at, group) in GROUPS.iter().enumerate() {
            let same = |other: &Msg| other.t() == group.t();
            assert!(!GROUPS[at + 1..].iter().any(same), "{group}");
        }
        for shortcut in &SHORTCUTS {
            assert!(GROUPS.contains(&shortcut.group), "{}", shortcut.id);
        }
    }

    #[test]
    fn no_two_shortcuts_share_their_usual_keys() {
        let here: Vec<&Shortcut> = SHORTCUTS.iter().collect();
        for (at, one) in here.iter().enumerate() {
            for other in &here[at + 1..] {
                assert_ne!(one.id, other.id);
                assert!(
                    !one.usual().matches(&other.usual()),
                    "{} {}",
                    one.id,
                    other.id
                );
            }
        }
    }

    /// Meron's own table, so the two stay the same.
    #[test]
    fn the_usual_keys_are_merons() {
        let path = concat!(env!("MERON_DIR"), "/desktop/frontend/src/lib/shortcuts.ts");
        let source = std::fs::read_to_string(path).unwrap();
        for shortcut in &SHORTCUTS {
            // One Meron got later than the commit this is built against.
            let Some(line) = source
                .lines()
                .find(|line| line.trim().starts_with(&format!("'{}': {{", shortcut.id)))
            else {
                continue;
            };
            let usual = shortcut.usual();
            assert_eq!(line.contains("mod: true"), usual.ctrl, "{line}");
            assert_eq!(line.contains("shift: true"), usual.shift, "{line}");
            assert!(line.contains(&format!("key: '{}'", usual.key)), "{line}");
        }
    }

    #[test]
    fn a_key_pressed_finds_its_shortcut() {
        let none_set = json!({});
        let find = |key, held| {
            let chord = Chord::pressed(key, held).unwrap();
            holder(&chord, &none_set).map(|found| found.id)
        };
        let (ctrl, shift) = (
            gdk::ModifierType::CONTROL_MASK,
            gdk::ModifierType::SHIFT_MASK,
        );
        assert_eq!(find(gdk::Key::j, none()), Some("thread.next"));
        assert_eq!(find(gdk::Key::J, shift), None);
        assert_eq!(find(gdk::Key::f, ctrl), Some("search.thread"));
        assert_eq!(find(gdk::Key::F, ctrl | shift), Some("search.global"));
        assert_eq!(find(gdk::Key::space, shift), Some("message.pageUp"));
        // Whichever way the keyboard types them.
        assert_eq!(find(gdk::Key::numbersign, shift), Some("thread.delete"));
        assert_eq!(find(gdk::Key::numbersign, none()), Some("thread.delete"));
        assert!(Chord::pressed(gdk::Key::Shift_L, none()).is_none());
    }

    #[test]
    fn a_russian_keyboard_has_the_letters_of_a_us_one() {
        assert_eq!(
            [us_key(44), us_key(28), us_key(58)],
            ['j', 't', 'm'].map(Some)
        );
        assert_eq!([us_key(10), us_key(36), us_key(59)], [None; 3]);
        // What a Latin layout types is taken as it is.
        for key in [gdk::Key::j, gdk::Key::eacute, gdk::Key::slash, gdk::Key::F5] {
            assert_eq!(latin(key, 44), None);
        }
    }

    #[test]
    fn a_change_is_kept_as_meron_keeps_it() {
        let next = SHORTCUTS.iter().find(|s| s.id == "thread.next").unwrap();
        let chord = Chord::pressed(gdk::Key::Down, gdk::ModifierType::ALT_MASK).unwrap();
        let all = changed(
            &json!({ "tab.close": { "key": "x" } }),
            next,
            Some(chord.clone()),
        );
        assert_eq!(
            all,
            json!({ "tab.close": { "key": "x" }, "thread.next": { "key": "ArrowDown", "alt": true } })
        );
        assert_eq!(next.chord(&all), chord);
        assert_eq!(chord.accelerator(), "<Alt>Down");
        assert_eq!(
            changed(&all, next, None),
            json!({ "tab.close": { "key": "x" } })
        );
        assert_eq!(changed(&Value::Null, next, Some(next.usual())), json!({}));
        // One that isn't whole is as if it weren't there.
        assert_eq!(
            next.chord(&json!({ "thread.next": { "mod": true } })),
            next.usual()
        );
    }

    #[test]
    fn keys_are_written_as_gtk_reads_them() {
        for (id, written) in [
            ("palette.open", "<Control>k"),
            ("mail.sync", "<Control><Shift>r"),
            ("shortcuts.help", "<Control>question"),
            ("settings.open", "<Control>comma"),
            ("message.pageDown", "space"),
            ("thread.delete", "numbersign"),
            ("view.rail1", "<Control>1"),
        ] {
            let shortcut = SHORTCUTS.iter().find(|s| s.id == id).unwrap();
            assert_eq!(shortcut.usual().accelerator(), written);
        }
    }
}
