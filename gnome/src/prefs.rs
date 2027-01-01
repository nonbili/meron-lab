//! Meron's own settings, as this app follows them: read together with the
//! accounts, kept here for whatever draws by them, and changed from
//! Preferences. They live in the core, shared by every Meron app that uses
//! its profile, and synced between computers.

use super::i18n::{Msg, msg, t, tf};
use super::{Load, Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const READ_AFTER: &str = "mark_as_read_after";
pub const QUOTE: &str = "quote_replies";
pub const SEND_KEY: &str = "send_shortcut";
pub const DEFAULT_REPLY: &str = "default_reply";
pub const FORMAT: &str = "compose_format";
pub const SUGGEST: &str = "suggest_contacts_from";
pub const QUIET_HOURS: &str = "quiet_hours";
pub const CODES: &str = "detect_one_time_codes";
pub const REMOTE_SENDERS: &str = "remote_image_senders";
pub const AVATARS: &str = "show_thread_avatars";
pub const PREVIEW: &str = "thread_preview_line";
pub const BADGES: &str = "show_unread_account_badge";
pub const UNIFIED: &str = "show_unified_inbox_in_sidenav";
pub const ALL_CHATS: &str = "show_all_chats_in_sidenav";
pub const CALENDAR_IN_STRIP: &str = "show_calendar_in_sidenav";
pub const HIDDEN_ACCOUNTS: &str = "hidden_sidenav_accounts";
pub const WEEK_NUMBERS: &str = "calendar_week_numbers";
pub const DARK_BODIES: &str = "dark_message_bodies";
pub const MESSAGE_SCALE: &str = "message_font_scale";

pub const FOOTER: &str = "conversation_footer";
pub const TABS: &str = "conversation_tabs";
pub const LONG_WHOLE: &str = "chat_full_messages";
pub const LONG_SCROLLS: &str = "chat_scroll_long_messages";
pub const FITS_WIDE: &str = "auto_fit_messages";
pub const MESSAGE_FONT: &str = "message_font_family";
pub const CALENDAR: &str = "calendar_enabled";
pub const TASKS: &str = "tasks_enabled";
pub const DEFAULT_CALENDAR: &str = "default_calendar";
pub const LOCAL_CALENDAR: &str = "local_calendar_enabled";

pub const TIME_FORMAT: &str = "time_format";
pub const DATE_FORMAT: &str = "date_format";
pub const FIRST_DAY: &str = "first_day_of_week";

pub const LAYOUT: &str = "conversation_layout";
pub const TOOLBAR: &str = "conversation_toolbar";
pub const FOOTER_ACTIONS: &str = "conversation_footer_actions";

const KEYS: &[&str] = &[
    crate::i18n::LANGUAGE,
    TIME_FORMAT,
    DATE_FORMAT,
    FIRST_DAY,
    crate::hotkeys::OVERRIDES,
    READ_AFTER,
    QUOTE,
    SEND_KEY,
    DEFAULT_REPLY,
    FORMAT,
    SUGGEST,
    QUIET_HOURS,
    CODES,
    REMOTE_SENDERS,
    AVATARS,
    PREVIEW,
    BADGES,
    UNIFIED,
    ALL_CHATS,
    CALENDAR_IN_STRIP,
    HIDDEN_ACCOUNTS,
    WEEK_NUMBERS,
    DARK_BODIES,
    MESSAGE_SCALE,
    FOOTER,
    TABS,
    LONG_WHOLE,
    LONG_SCROLLS,
    FITS_WIDE,
    MESSAGE_FONT,
    CALENDAR,
    TASKS,
    DEFAULT_CALENDAR,
    LOCAL_CALENDAR,
    LAYOUT,
    TOOLBAR,
    FOOTER_ACTIONS,
    crate::views::VIEWS,
    crate::rail_order::ORDER,
];

/// What can stand at the top of a conversation, by Meron's names, in the
/// order those that don't are listed.
const TOOLS: [(&str, Msg); 10] = [
    ("archive", msg("notification.actionArchive")),
    ("spam", msg("threads.actions.markAsSpam")),
    ("delete", msg("buttons.delete")),
    ("unread", msg("threads.actions.markAsUnread")),
    ("tasks", msg("tasks.addFromMessage")),
    ("star", msg("chat.star")),
    ("print", msg("chat.actions.print")),
    ("saveEml", msg("chat.actions.saveAsEml")),
    ("openInNewWindow", msg("threads.actions.openInNewWindow")),
    ("mute", msg("chats.mute")),
];
const USUAL_TOOLS: [&str; 4] = ["archive", "delete", "tasks", "star"];
/// The same for the buttons under a conversation, in place of the reply box.
const FOOTER_TOOLS: [(&str, Msg); 15] = [
    ("reply", msg("chat.actions.reply")),
    ("replyAll", msg("chat.actions.replyAll")),
    ("forward", msg("chat.actions.forward")),
    ("archive", msg("notification.actionArchive")),
    ("delete", msg("buttons.delete")),
    ("move", msg("threads.moveConversation")),
    ("unread", msg("threads.actions.markAsUnread")),
    ("star", msg("chat.star")),
    ("tags", msg("tags.title")),
    ("tasks", msg("tasks.addFromMessage")),
    ("spam", msg("threads.actions.markAsSpam")),
    ("print", msg("chat.actions.print")),
    ("saveEml", msg("chat.actions.saveAsEml")),
    ("openInNewWindow", msg("threads.actions.openInNewWindow")),
    ("mute", msg("chats.mute")),
];
const USUAL_FOOTER_TOOLS: [&str; 4] = ["reply", "replyAll", "forward", "delete"];

/// A row of buttons the user picks, and puts in order.
#[derive(Clone, Copy)]
struct Buttons {
    key: &'static str,
    all: &'static [(&'static str, Msg)],
    usual: &'static [&'static str],
}

const TOOLBAR_BUTTONS: Buttons = Buttons {
    key: TOOLBAR,
    all: &TOOLS,
    usual: &USUAL_TOOLS,
};
const FOOTER_BUTTONS: Buttons = Buttons {
    key: FOOTER_ACTIONS,
    all: &FOOTER_TOOLS,
    usual: &USUAL_FOOTER_TOOLS,
};

/// The seconds Meron offers before an open conversation counts as read.
const READ_CHOICES: [i64; 6] = [0, 1, 2, 3, 5, -1];
const FORMATS: [&str; 3] = ["auto", "rich", "plain"];
const SUGGEST_CHOICES: [&str; 3] = ["everyone", "written", "none"];
const SCALES: [i64; 9] = [80, 90, 100, 110, 125, 150, 200, 300, 400];

const FOOTERS: [&str; 3] = ["reply", "actions", "none"];
/// The fonts Meron offers for messages by a name of its own, with what each
/// is here, as CSS and as Pango take them. Any other is a font's own name.
/// Some have names, others say what they are.
#[derive(Clone, Copy)]
enum FontName {
    Its(&'static str),
    Said(Msg),
}

impl FontName {
    fn t(self) -> &'static str {
        match self {
            FontName::Its(name) => name,
            FontName::Said(name) => name.t(),
        }
    }
}

const FONTS: [(&str, FontName, &str); 4] = [
    (
        "system",
        FontName::Said(msg("settings.appearance.fontSystem")),
        "system-ui, sans-serif",
    ),
    (
        "helvetica",
        FontName::Its("Helvetica"),
        "Helvetica Neue, Helvetica, Arial",
    ),
    (
        "georgia",
        FontName::Its("Georgia"),
        "Georgia, Times New Roman, serif",
    ),
    (
        "mono",
        FontName::Said(msg("settings.appearance.fontMono")),
        "monospace",
    ),
];

thread_local!(static SCALE: Cell<f64> = const { Cell::new(1.0) });
thread_local!(static FONT: RefCell<String> = const { RefCell::new(String::new()) });

/// The fonts messages are drawn in, the first there is; empty for the usual.
pub fn message_font() -> String {
    FONT.with_borrow(String::clone)
}

/// A font as the setting names it, as a list of families.
fn families(set: &str) -> String {
    let set = set.trim();
    let known = FONTS.iter().find(|(id, ..)| *id == set);
    known.map_or_else(
        // Nothing in a name may end it, in the page's style sheet.
        || set.replace(['"', '\'', '\\', ';', '{', '}', '<', '>'], ""),
        |(_, _, families)| families.to_string(),
    )
}

/// `families` as CSS takes them, each name quoted unless it is a generic one.
pub fn css_families(families: &str) -> String {
    families
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| match name {
            "system-ui" | "sans-serif" | "serif" | "monospace" => name.to_string(),
            _ => format!("\"{name}\""),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// How far apart a message's lines are, by the size of its text, as in Meron.
pub const MESSAGE_LEADING: f64 = 1.45;

/// The interface's own font, which messages are drawn in where nothing else is
/// chosen: its families, and its size in CSS pixels.
pub fn interface_font() -> (String, f64) {
    let name = gtk::Settings::default().and_then(|settings| settings.gtk_font_name());
    let font = gtk::pango::FontDescription::from_string(name.as_deref().unwrap_or_default());
    let family = font.family().unwrap_or_default().to_string();
    let size = f64::from(font.size()) / f64::from(gtk::pango::SCALE);
    let pixels = if font.is_size_absolute() {
        size
    } else {
        size * 96.0 / 72.0
    };
    // One that names no size is drawn at GNOME's usual 11 points.
    (family, if pixels > 0.0 { pixels } else { 44.0 / 3.0 })
}

/// How much the desktop enlarges text. WebKit does so to a page by itself.
fn text_scaling() -> f64 {
    let dpi = gtk::Settings::default().map_or(-1, |settings| settings.gtk_xft_dpi());
    if dpi > 0 {
        f64::from(dpi) / 1024.0 / 96.0
    } else {
        1.0
    }
}

/// How large message bodies are drawn, for the labels that show them.
pub fn message_scale() -> f64 {
    SCALE.get()
}

/// How tall a line of a message is, in a label or a page that sets no other.
pub fn message_line() -> f64 {
    interface_font().1 * text_scaling() * message_scale() * MESSAGE_LEADING
}

/// What becomes of a message too long to show whole, in the order offered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Long {
    #[default]
    Folds,
    Scrolls,
    Whole,
}

/// The settings as last read. One never set is missing, and has Meron's
/// default.
#[derive(Default)]
pub struct Prefs(RefCell<Value>);

impl Prefs {
    pub fn get(&self, key: &str) -> Value {
        self.0.borrow()[key].clone()
    }

    fn put(&self, key: &str, value: Value) {
        let mut all = self.0.borrow_mut();
        if !all.is_object() {
            *all = json!({});
        }
        all[key] = value;
    }

    fn on(&self, key: &str, usual: bool) -> bool {
        self.0.borrow()[key].as_bool().unwrap_or(usual)
    }

    /// Seconds a conversation is open before it counts as read; none when it
    /// never does by itself.
    pub fn read_after(&self) -> Option<u32> {
        let set = self.0.borrow()[READ_AFTER].as_i64().unwrap_or(0);
        u32::try_from(set).ok()
    }

    pub fn quotes(&self) -> bool {
        self.on(QUOTE, false)
    }

    /// How dates and times are written.
    fn formats(&self) -> crate::region::Formats {
        let set = |key: &str| str_of(&self.0.borrow(), key);
        crate::region::Formats::read(&set(TIME_FORMAT), &set(DATE_FORMAT), &set(FIRST_DAY))
    }

    /// Whether Enter alone sends a quick reply.
    pub fn enter_sends(&self) -> bool {
        self.0.borrow()[SEND_KEY] == "enter"
    }

    /// Whether the quick reply goes to everyone unless told otherwise, rather
    /// than to the sender alone.
    pub fn replies_to_all(&self) -> bool {
        self.0.borrow()[DEFAULT_REPLY] == "all"
    }

    /// What a message is written in: "rich" or "plain" text, or "auto", by its
    /// account and what it answers.
    pub fn format(&self) -> &'static str {
        let set = self.0.borrow()[FORMAT].clone();
        FORMATS
            .into_iter()
            .find(|choice| set == *choice)
            .unwrap_or("auto")
    }

    /// Whose addresses are suggested, as the core takes it.
    pub fn suggests_from(&self) -> &'static str {
        let set = self.0.borrow()[SUGGEST].clone();
        SUGGEST_CHOICES
            .into_iter()
            .find(|choice| set == *choice)
            .unwrap_or("everyone")
    }

    pub fn avatars(&self) -> bool {
        self.on(AVATARS, true)
    }

    pub fn preview_line(&self) -> bool {
        self.on(PREVIEW, false)
    }

    pub fn unified(&self) -> bool {
        self.on(UNIFIED, true)
    }

    pub fn all_chats(&self) -> bool {
        self.on(ALL_CHATS, true)
    }

    pub fn calendar_in_strip(&self) -> bool {
        self.on(CALENDAR_IN_STRIP, true)
    }

    /// The unread count by each account. Meron leaves it out unless asked;
    /// this app showed it from the start, so it takes a "no" to go.
    pub fn badges(&self) -> bool {
        self.on(BADGES, true)
    }

    /// The calendar new events start in, by its id or `LOCAL`; empty for the
    /// one the last went in.
    pub fn default_calendar(&self) -> String {
        str_of(&self.0.borrow(), DEFAULT_CALENDAR)
    }

    /// Whether the calendar on this computer is used, while a synced one can
    /// take events instead.
    pub fn local_calendar(&self) -> bool {
        self.on(LOCAL_CALENDAR, true)
    }

    pub fn week_numbers(&self) -> bool {
        self.on(WEEK_NUMBERS, false)
    }

    pub fn dark_bodies(&self) -> bool {
        self.on(DARK_BODIES, false)
    }

    /// How large message bodies are drawn; 1 is as they come.
    pub fn message_scale(&self) -> f64 {
        let percent = self.0.borrow()[MESSAGE_SCALE].as_i64().unwrap_or(100);
        percent.clamp(80, 400) as f64 / 100.0
    }

    /// What is at the bottom of a conversation: "reply", "actions" or "none".
    pub fn footer(&self) -> &'static str {
        let set = self.0.borrow()[FOOTER].clone();
        let known = FOOTERS.into_iter().find(|footer| set == *footer);
        known.unwrap_or("reply")
    }

    /// The smart folders, in order.
    pub fn views(&self) -> Vec<Value> {
        crate::views::readable(&self.0.borrow()[crate::views::VIEWS])
    }

    /// Whether messages stand one under the other rather than as in a chat.
    pub fn stacks(&self) -> bool {
        self.0.borrow()[LAYOUT] == "traditional"
    }

    /// What stands at the top of a conversation, in order.
    pub fn toolbar(&self) -> Vec<&'static str> {
        self.buttons(TOOLBAR_BUTTONS)
    }

    /// The buttons under a conversation, for who has those there, in order.
    pub fn footer_buttons(&self) -> Vec<&'static str> {
        self.buttons(FOOTER_BUTTONS)
    }

    fn buttons(&self, of: Buttons) -> Vec<&'static str> {
        if !self.0.borrow()[of.key].is_array() {
            return of.usual.to_vec();
        }
        let mut pinned = Vec::new();
        for set in self.list(of.key) {
            if let Some((id, _)) = of.all.iter().find(|(id, _)| *id == set)
                && !pinned.contains(id)
            {
                pinned.push(*id);
            }
        }
        pinned
    }

    /// Whether conversations open in tabs of their own.
    pub fn tabs(&self) -> bool {
        self.on(TABS, true)
    }

    pub fn long(&self) -> Long {
        match (self.on(LONG_WHOLE, false), self.on(LONG_SCROLLS, false)) {
            (true, _) => Long::Whole,
            (_, true) => Long::Scrolls,
            _ => Long::Folds,
        }
    }

    pub fn fits_wide(&self) -> bool {
        self.on(FITS_WIDE, false)
    }

    pub fn calendar(&self) -> bool {
        self.on(CALENDAR, true)
    }

    pub fn tasks(&self) -> bool {
        self.on(TASKS, true)
    }

    pub fn hides(&self, account: &str) -> bool {
        self.list(HIDDEN_ACCOUNTS).iter().any(|id| id == account)
    }

    pub fn trusts(&self, address: &str) -> bool {
        let address = address.trim().to_lowercase();
        !address.is_empty() && self.list(REMOTE_SENDERS).contains(&address)
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        self.0.borrow()[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    }
}

/// `list` with `item` in it, or without.
fn with_item(mut list: Vec<String>, item: &str, on: bool) -> Vec<String> {
    list.retain(|known| known != item);
    if on {
        list.push(item.to_string());
    }
    list
}

/// A time of day as the clock shows it, of one as Meron keeps it.
fn as_shown(kept: &str) -> String {
    crate::region::parse_time(kept).map_or_else(|| kept.to_string(), crate::region::time)
}

/// A time of day as Meron keeps it, from what was typed.
fn clock(typed: &str) -> Option<String> {
    crate::region::parse_time(typed).map(|time| time.format("%H:%M").to_string())
}

impl Window {
    /// Read the settings, as the core has them.
    pub async fn read_prefs(self: &Rc<Self>) {
        // Before any mail is drawn, which may load something.
        match self.app_proxy().await {
            Ok(proxy) => {
                self.mail_proxy.replace(Some(proxy));
                self.mail_proxies_changed();
            }
            Err(err) => eprintln!("meron-gnome: the proxy: {err}"),
        }
        let wanted = json!({ "keys": KEYS });
        match self.core.call("app.prefsGet", wanted).await {
            Ok(result) => {
                // Nothing is drawn by them before they are first read.
                let drawn = self.prefs.0.borrow().is_object();
                let formats = crate::region::formats();
                let local_calendar = self.prefs.local_calendar();
                self.prefs.0.replace(result["prefs"].clone());
                let language = self.prefs.get(crate::i18n::LANGUAGE);
                crate::i18n::keep(&self.core.profile.language, &language);
                self.follow_prefs();
                self.follow_hotkeys();
                self.restore_panel();
                // Changed on another device.
                if drawn && crate::region::formats() != formats {
                    self.write_dates_anew();
                }
                if drawn && self.prefs.local_calendar() != local_calendar {
                    self.local_calendar_changed();
                }
            }
            Err(err) => eprintln!("meron-gnome: app.prefsGet: {err}"),
        }
    }

    /// What a setting changes outside the lists, which are drawn by them.
    fn follow_prefs(self: &Rc<Self>) {
        if crate::region::set_formats(self.prefs.formats()) {
            crate::panels::name_weekdays(&self.panels.weekdays);
            self.panels.week.name_hours();
        }
        SCALE.set(self.prefs.message_scale());
        FONT.set(families(&str_of(&self.prefs.0.borrow(), MESSAGE_FONT)));
        crate::fold::set_long(self.prefs.long());
        self.follow_tabs();
        let (calendar, tasks) = (self.prefs.calendar(), self.prefs.tasks());
        self.calendar_button
            .set_visible(calendar && self.prefs.calendar_in_strip());
        crate::offer_tool("calendar", calendar);
        crate::offer_tool("tasks", tasks);
        if !calendar && self.on_calendar() {
            self.leave_full_calendar();
        }
        let panel = self.panel();
        if (panel == "calendar" && !calendar) || (panel == "tasks" && !tasks) {
            self.set_panel("");
        }
        for mini in [&self.panels.mini, &self.panels.full_mini] {
            mini.set_show_week_numbers(self.prefs.week_numbers());
        }
    }

    /// Draw again what shows dates and times, as they are written another way.
    /// The small months still begin their weeks as GTK has it.
    fn write_dates_anew(self: &Rc<Self>) {
        self.redraw_rows();
        self.load_chats();
        for pane in self.chats.open_panes() {
            pane.chat_changed();
        }
        self.layout_watches.tell();
        self.calendar_changed();
        if self.panel() == "tasks" {
            self.clone().load_tasks();
        }
    }

    /// Draw the lists' rows again, of mail already read.
    fn redraw_rows(self: &Rc<Self>) {
        if self.on_board() {
            self.open_board();
        } else {
            self.board.stale.set(true);
        }
        self.clone().load_threads(Load::Quiet);
    }

    /// Change a setting, and what is drawn by it. Whether it took. It reads as
    /// changed from the start, so a change made to it meanwhile adds to this
    /// one.
    pub async fn change_pref(self: &Rc<Self>, key: &str, value: Value) -> bool {
        let before = self.prefs.get(key);
        self.prefs.put(key, value.clone());
        if !self.set_pref(key, value.clone()).await {
            if self.prefs.get(key) == value {
                self.prefs.put(key, before);
            }
            return false;
        }
        self.follow_prefs();
        match key {
            AVATARS | PREVIEW => self.redraw_rows(),
            TIME_FORMAT | DATE_FORMAT | FIRST_DAY => self.write_dates_anew(),
            BADGES | UNIFIED | ALL_CHATS | HIDDEN_ACCOUNTS | crate::rail_order::ORDER => {
                self.redraw_strip();
                if key == crate::rail_order::ORDER
                    && let Some(settings) = self
                        .settings_dialog
                        .borrow()
                        .as_ref()
                        .and_then(|d| d.upgrade())
                {
                    settings.rebuild_sidebar();
                }
            }
            WEEK_NUMBERS if self.on_calendar() => self.load_full_calendar(),
            LOCAL_CALENDAR => self.local_calendar_changed(),
            crate::views::VIEWS => self.views_changed(),
            crate::hotkeys::OVERRIDES => {
                self.follow_hotkeys();
                self.redraw_strip();
            }
            // Those open show it at once.
            LAYOUT | LONG_WHOLE | LONG_SCROLLS => self.layout_watches.tell(),
            DEFAULT_REPLY | QUOTE => self.reply_watches.tell(),
            _ => {}
        }
        true
    }

    /// A switch for a setting. It goes back when the change doesn't take.
    pub fn pref_switch(
        self: &Rc<Self>,
        title: &str,
        hint: &str,
        key: &'static str,
        on: bool,
    ) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder()
            .title(title)
            .subtitle(hint)
            .active(on)
            .build();
        let w = Rc::downgrade(self);
        let undoing = Rc::new(Cell::new(false));
        row.connect_active_notify(move |row| {
            if undoing.get() {
                return;
            }
            let (Some(w), on) = (w.upgrade(), row.is_active()) else {
                return;
            };
            let (row, undoing) = (row.downgrade(), undoing.clone());
            glib::spawn_future_local(async move {
                if !w.change_pref(key, json!(on)).await
                    && let Some(row) = row.upgrade()
                {
                    undoing.set(true);
                    row.set_active(!on);
                    undoing.set(false);
                }
            });
        });
        row
    }

    /// A choice among a setting's `values`, called `names`.
    fn pref_choice(
        self: &Rc<Self>,
        title: &str,
        hint: &str,
        key: &'static str,
        names: &[String],
        values: Vec<Value>,
        now: &Value,
    ) -> adw::ComboRow {
        let at = values.iter().position(|value| value == now).unwrap_or(0);
        let w = Rc::downgrade(self);
        ask::combo(title, hint, names, at, move |at| {
            let (w, value) = (w.upgrade(), values[at].clone());
            async move {
                match w {
                    Some(w) => w.change_pref(key, value).await,
                    None => false,
                }
            }
        })
    }

    /// The same as [`Self::pref_choice`], with a button for each choice side by
    /// side, as Meron shows a setting with few of them.
    fn pref_toggles(
        self: &Rc<Self>,
        title: &str,
        hint: &str,
        key: &'static str,
        names: &[String],
        values: Vec<Value>,
        now: &Value,
    ) -> (adw::ActionRow, adw::ToggleGroup) {
        let at = values.iter().position(|value| value == now).unwrap_or(0);
        let w = Rc::downgrade(self);
        ask::toggles(title, hint, names, at, move |at| {
            let (w, value) = (w.upgrade(), values[at].clone());
            async move {
                match w {
                    Some(w) => w.change_pref(key, value).await,
                    None => false,
                }
            }
        })
    }

    /// The app's language, which it is in from its next start on.
    pub fn language_row(self: &Rc<Self>) -> adw::ComboRow {
        use crate::i18n::{LANGUAGE, LANGUAGES, keep};
        let mut names = vec![t("settings.language.system").to_string()];
        names.extend(LANGUAGES.iter().map(|(_, name)| name.to_string()));
        let mut values = vec![Value::Null];
        values.extend(LANGUAGES.iter().map(|(language, _)| json!(language)));
        let now = self.prefs.get(LANGUAGE);
        let at = values.iter().position(|value| *value == now).unwrap_or(0);
        let w = Rc::downgrade(self);
        ask::combo(
            t("settings.language.label"),
            t("settings.language.hint"),
            &names,
            at,
            move |at| {
                let (w, value) = (w.upgrade(), values[at].clone());
                async move {
                    let Some(w) = w else { return false };
                    if !w.change_pref(LANGUAGE, value.clone()).await {
                        return false;
                    }
                    if keep(&w.core.profile.language, &value) {
                        w.offer_restart();
                    }
                    true
                }
            },
        )
    }

    /// How dates and times are written, and the day a week begins on.
    pub fn format_rows(self: &Rc<Self>) -> [gtk::Widget; 3] {
        let system = || t("settings.timeFormat.system").to_string();
        let choice = |title: &str, key: &'static str, names: &[String], values: &[&str]| {
            let values = values.iter().map(|value| json!(value)).collect();
            self.pref_choice(title, "", key, names, values, &self.prefs.get(key))
        };
        let (time, _) = self.pref_toggles(
            t("settings.timeFormat.label"),
            "",
            TIME_FORMAT,
            &[
                system(),
                t("settings.timeFormat.12").into(),
                t("settings.timeFormat.24").into(),
            ],
            vec![json!("system"), json!("12"), json!("24")],
            &self.prefs.get(TIME_FORMAT),
        );
        let date = choice(
            t("settings.dateFormat.label"),
            DATE_FORMAT,
            &[
                system(),
                "MM/DD/YYYY".into(),
                "DD/MM/YYYY".into(),
                "YYYY-MM-DD".into(),
            ],
            &["system", "mdy", "dmy", "ymd"],
        );
        // Monday first.
        let monday = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).expect("valid date");
        let mut days = vec![system()];
        days.extend((0..7).map(|day| {
            let day = monday + chrono::Duration::days(day);
            crate::i18n::date(day, "%A")
        }));
        let first = choice(
            t("settings.firstDayOfWeek.label"),
            FIRST_DAY,
            &days,
            &["system", "1", "2", "3", "4", "5", "6", "0"],
        );
        [time.upcast(), date.upcast(), first.upcast()]
    }

    fn offer_restart(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let front = w.front();
            let restart = ask::confirm(
                &front,
                t("gnome.settings.restartTitle"),
                t("gnome.settings.restartHint"),
                t("gnome.settings.restart"),
                false,
            );
            if restart.await {
                w.updates.start_again(None);
                w.quit();
            }
        });
    }

    /// Preferences, "Messages": layout, toolbar, typography, translation, privacy.
    pub fn messages_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("settings.sections.messages"))
            .name("messages")
            .icon_name("mail-unread-symbolic")
            .build();
        let prefs = &self.prefs;

        let appearance = adw::PreferencesGroup::builder()
            .title(t("settings.pages.appearance"))
            .build();
        appearance.add(
            &self
                .pref_toggles(
                    t("settings.appearance.conversationLayout"),
                    t("settings.appearance.conversationLayoutHint"),
                    LAYOUT,
                    &[
                        t("settings.appearance.conversationLayoutChat"),
                        t("settings.appearance.conversationLayoutTraditional"),
                    ]
                    .map(str::to_string),
                    vec![json!("chat"), json!("traditional")],
                    &json!(if prefs.stacks() {
                        "traditional"
                    } else {
                        "chat"
                    }),
                )
                .0,
        );
        let names: Vec<String> = READ_CHOICES
            .iter()
            .map(|seconds| match seconds {
                0 => t("settings.messages.markAsReadImmediately").to_string(),
                -1 => t("settings.messages.markAsReadNever").to_string(),
                n => tf("settings.messages.markAsReadSeconds", &[("count", &n)]),
            })
            .collect();
        appearance.add(&self.pref_choice(
            t("settings.messages.markAsReadAfter"),
            "",
            READ_AFTER,
            &names,
            READ_CHOICES.iter().map(|value| json!(value)).collect(),
            &json!(prefs.read_after().map_or(-1, i64::from)),
        ));
        appearance.add(&self.pref_switch(
            t("settings.messages.conversationTabs"),
            t("settings.messages.conversationTabsHint"),
            TABS,
            prefs.tabs(),
        ));
        let long_names = |names: [&str; 3]| names.map(str::to_string);
        let w = Rc::downgrade(self);
        appearance.add(
            &ask::toggles(
                t("settings.appearance.chatLongMessages"),
                t("settings.appearance.chatLongMessagesHint"),
                &long_names([
                    t("settings.appearance.chatLongMessagesFold"),
                    t("settings.appearance.chatLongMessagesScroll"),
                    t("settings.appearance.chatLongMessagesFull"),
                ]),
                prefs.long() as usize,
                move |at| {
                    let w = w.upgrade();
                    async move {
                        // Two settings in Meron, the second of which only counts
                        // while the first is off.
                        match w {
                            Some(w) => {
                                w.change_pref(LONG_SCROLLS, json!(at == Long::Scrolls as usize))
                                    .await
                                    && w.change_pref(LONG_WHOLE, json!(at == Long::Whole as usize))
                                        .await
                            }
                            None => false,
                        }
                    }
                },
            )
            .0,
        );
        page.add(&appearance);

        // Read as a conversation opens; the ones above show at once.
        let at_opening = adw::PreferencesGroup::builder()
            .description(t("gnome.settings.layoutHint"))
            .build();
        at_opening.add(&self.pref_switch(
            t("settings.appearance.darkMessageBodies"),
            t("settings.appearance.darkMessageBodiesHint"),
            DARK_BODIES,
            prefs.dark_bodies(),
        ));
        at_opening.add(&self.pref_switch(
            t("settings.appearance.autoFitMessages"),
            t("settings.appearance.autoFitMessagesHint"),
            FITS_WIDE,
            prefs.fits_wide(),
        ));
        let (footer, footers) = self.pref_toggles(
            t("settings.appearance.conversationFooter"),
            t("settings.appearance.conversationFooterHint"),
            FOOTER,
            &long_names([
                t("settings.appearance.conversationFooterReply"),
                t("settings.appearance.conversationFooterActions"),
                t("settings.appearance.conversationFooterNone"),
            ]),
            FOOTERS.iter().map(|value| json!(value)).collect(),
            &json!(prefs.footer()),
        );
        at_opening.add(&footer);
        page.add(&at_opening);

        let toolbar_group = adw::PreferencesGroup::builder()
            .title(t("settings.appearance.conversationToolbar"))
            .build();
        let toolbar = adw::ExpanderRow::builder()
            .title(t("settings.appearance.conversationToolbar"))
            .subtitle(t("settings.appearance.conversationToolbarHint"))
            .build();
        let pinned = Rc::new(RefCell::new(prefs.toolbar()));
        self.fill_buttons(TOOLBAR_BUTTONS, &toolbar, &pinned, &Rc::default());
        toolbar_group.add(&toolbar);
        // Only for who has buttons there.
        let below = adw::ExpanderRow::builder()
            .title(t("settings.appearance.conversationFooterButtons"))
            .visible(prefs.footer() == "actions")
            .build();
        let pinned = Rc::new(RefCell::new(prefs.footer_buttons()));
        self.fill_buttons(FOOTER_BUTTONS, &below, &pinned, &Rc::default());
        toolbar_group.add(&below);
        footers.connect_active_notify(move |footers| {
            let chosen = FOOTERS.get(footers.active() as usize);
            below.set_visible(chosen == Some(&"actions"));
        });
        page.add(&toolbar_group);

        let typography = adw::PreferencesGroup::builder()
            .title(t("settings.sections.typography"))
            .build();
        let now = (prefs.message_scale() * 100.0).round() as i64;
        let mut scales = SCALES.to_vec();
        if !scales.contains(&now) {
            // Set in between by another Meron app.
            scales.push(now);
            scales.sort();
        }
        let scale_names: Vec<String> = scales.iter().map(|scale| format!("{scale}%")).collect();
        typography.add(&self.pref_choice(
            t("settings.appearance.messageTextSize"),
            t("settings.appearance.messageTextSizeSystemHint"),
            MESSAGE_SCALE,
            &scale_names,
            scales.iter().map(|value| json!(value)).collect(),
            &json!(now),
        ));
        typography.add(&self.message_font_row());
        page.add(&typography);

        page.add(&self.translation_group());
        page.add(&self.privacy_group());
        page.add(&self.remote_senders_group());
        page
    }

    /// What can be in a row of buttons: what is, in its order, then the rest,
    /// each with a switch. `chosen` has each change at once, so one
    /// made while another is being kept adds to it.
    fn fill_buttons(
        self: &Rc<Self>,
        of: Buttons,
        list: &adw::ExpanderRow,
        chosen: &Rc<RefCell<Vec<&'static str>>>,
        rows: &Rc<RefCell<Vec<adw::ActionRow>>>,
    ) {
        for row in rows.take() {
            list.remove(&row);
        }
        let pinned = chosen.borrow().clone();
        let change = {
            let (w, list) = (Rc::downgrade(self), list.downgrade());
            let (chosen, rows) = (chosen.clone(), rows.clone());
            Rc::new(move |edit: &dyn Fn(&mut Vec<&'static str>)| {
                edit(&mut chosen.borrow_mut());
                let (w, list) = (w.clone(), list.clone());
                let (chosen, rows) = (chosen.clone(), rows.clone());
                glib::spawn_future_local(async move {
                    let Some(w) = w.upgrade() else { return };
                    let draw = || {
                        if let Some(list) = list.upgrade() {
                            w.fill_buttons(of, &list, &chosen, &rows);
                        }
                    };
                    draw();
                    let tools = chosen.borrow().clone();
                    if !w.change_pref(of.key, json!(tools)).await {
                        chosen.replace(w.prefs.buttons(of));
                        draw();
                    }
                });
            })
        };
        let rest = of.all.iter().filter(|(id, _)| !pinned.contains(id));
        let all = pinned
            .iter()
            .filter_map(|id| of.all.iter().find(|(tool, _)| tool == id))
            .chain(rest);
        for (at, (id, title)) in all.enumerate() {
            let row = adw::ActionRow::builder().title(title.t()).build();
            let is_pinned = at < pinned.len();
            for (icon, tooltip, to) in [
                ("go-up-symbolic", t("rules.moveUp"), at.checked_sub(1)),
                ("go-down-symbolic", t("rules.moveDown"), Some(at + 1)),
            ] {
                let to = to.filter(|to| *to < pinned.len());
                let button = gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(tooltip)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat", "circular"])
                    .visible(is_pinned)
                    .sensitive(to.is_some())
                    .build();
                let change = change.clone();
                button.connect_clicked(move |_| {
                    change(&|pinned| {
                        let at = pinned.iter().position(|pinned| pinned == id);
                        if let (Some(at), Some(to)) = (at, to.filter(|to| *to < pinned.len())) {
                            pinned.swap(at, to);
                        }
                    });
                });
                row.add_suffix(&button);
            }
            let switch = gtk::Switch::builder()
                .valign(gtk::Align::Center)
                .active(is_pinned)
                .build();
            let change = change.clone();
            switch.connect_active_notify(move |switch| {
                let on = switch.is_active();
                change(&|pinned| {
                    pinned.retain(|pinned| pinned != id);
                    if on {
                        pinned.push(id);
                    }
                });
            });
            row.add_suffix(&switch);
            row.set_activatable_widget(Some(&switch));
            list.add_row(&row);
            rows.borrow_mut().push(row);
        }
    }

    /// The font of message bodies: a usual one, or any on this computer.
    fn message_font_row(self: &Rc<Self>) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(t("settings.appearance.messageFont"))
            .subtitle(t("settings.appearance.messageFontHint"))
            .build();
        let menu = gtk::MenuButton::builder()
            .valign(gtk::Align::Center)
            .build();
        menu.add_css_class("flat");
        let show = {
            let menu = menu.downgrade();
            move |set: &str| {
                let known = FONTS.iter().find(|(id, ..)| *id == set);
                if let Some(menu) = menu.upgrade() {
                    menu.set_label(match known {
                        Some((_, name, _)) => name.t(),
                        None if set.is_empty() => t("settings.appearance.fontDefault"),
                        None => set,
                    });
                }
            }
        };
        show(&str_of(&self.prefs.0.borrow(), MESSAGE_FONT));
        let choose: Rc<dyn Fn(String)> = {
            let w = Rc::downgrade(self);
            Rc::new(move |font: String| {
                let (w, show) = (w.clone(), show.clone());
                glib::spawn_future_local(async move {
                    if let Some(w) = w.upgrade()
                        && w.change_pref(MESSAGE_FONT, json!(font)).await
                    {
                        show(&font);
                    }
                });
            })
        };
        let mut choices: Vec<ask::Choice> = Vec::new();
        for (id, name) in std::iter::once(("", t("settings.appearance.fontDefault")))
            .chain(FONTS.iter().map(|(id, name, _)| (*id, name.t())))
        {
            let choose = choose.clone();
            choices.push(("", name, Rc::new(move || choose(id.to_string()))));
        }
        let window = self.window.downgrade();
        choices.push((
            "",
            t("settings.appearance.fontCustom"),
            Rc::new(move || {
                let (window, choose) = (window.upgrade(), choose.clone());
                glib::spawn_future_local(async move {
                    let dialog = gtk::FontDialog::builder()
                        .title(t("settings.appearance.messageFont"))
                        .build();
                    // Closed without choosing, nothing changes.
                    if let Ok(family) = dialog
                        .choose_family_future(window.as_ref(), None::<&gtk::pango::FontFamily>)
                        .await
                    {
                        choose(family.name().to_string());
                    }
                });
            }),
        ));
        menu.set_popover(Some(&ask::popover(choices)));
        row.add_suffix(&menu);
        row
    }

    /// What the strip at the left shows.
    pub fn sidebar_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let prefs = &self.prefs;
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.sideNav"))
            .build();
        group.add(&self.pref_switch(
            t("kanban.columns.unifiedInbox"),
            "",
            UNIFIED,
            prefs.unified(),
        ));
        // There only where the strip would show it.
        if self.offers_all_chats() {
            group.add(&self.pref_switch(t("chats.title"), "", ALL_CHATS, prefs.all_chats()));
        }
        group.add(&self.pref_switch(
            t("calendar.title"),
            "",
            CALENDAR_IN_STRIP,
            prefs.calendar_in_strip(),
        ));
        group.add(&self.pref_switch(
            t("settings.appearance.showUnreadAccountBadge"),
            t("settings.appearance.showUnreadAccountBadgeHint"),
            BADGES,
            prefs.badges(),
        ));
        let accounts = adw::ExpanderRow::builder()
            .title(t("settings.calendars.accounts"))
            .subtitle(t("settings.account.showInSideNavHint"))
            .build();
        for account in self.accounts.borrow().iter() {
            let id = str_of(account, "id");
            let row = adw::SwitchRow::builder()
                .title(crate::account_name(account))
                .use_markup(false)
                .active(!prefs.hides(&id))
                .build();
            self.shows_in_strip(&row, &id);
            accounts.add_row(&row);
        }
        group.add(&accounts);
        group
    }

    /// Leave an account out of the strip, or put it back. Whether it took.
    pub fn hide_from_strip(
        self: &Rc<Self>,
        id: &str,
        hidden: bool,
    ) -> impl Future<Output = bool> + use<> {
        let next = with_item(self.prefs.list(HIDDEN_ACCOUNTS), id, hidden);
        let w = self.clone();
        async move { w.change_pref(HIDDEN_ACCOUNTS, json!(next)).await }
    }

    /// Have a switch say whether an account is in the strip. It goes back when
    /// the change doesn't take.
    pub fn shows_in_strip(self: &Rc<Self>, row: &adw::SwitchRow, id: &str) {
        let (w, id) = (Rc::downgrade(self), id.to_string());
        let putting_back = Rc::new(Cell::new(false));
        row.connect_active_notify(move |row| {
            let Some(w) = w.upgrade().filter(|_| !putting_back.get()) else {
                return;
            };
            let shown = row.is_active();
            // Has each change at once, so one made while another is being kept
            // adds to it.
            let hiding = w.hide_from_strip(&id, !shown);
            let (row, putting_back) = (row.clone(), putting_back.clone());
            glib::spawn_future_local(async move {
                if !hiding.await {
                    putting_back.set(true);
                    row.set_active(!shown);
                    putting_back.set(false);
                }
            });
        });
    }

    /// The hours no new mail is told of, each a row to change.
    pub fn quiet_hours_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.notifications"))
            .description(t("settings.quietHours.hint"))
            .build();
        let ranges = Rc::new(RefCell::new(self.stored_quiet_hours()));
        self.fill_quiet_hours(&group, &ranges, &Rc::default());
        group
    }

    fn stored_quiet_hours(&self) -> Vec<Value> {
        self.prefs
            .get(QUIET_HOURS)
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// `ranges` has each change at once: a time is kept as its entry is left,
    /// which may be for a button that changes them too.
    fn fill_quiet_hours(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        ranges: &Rc<RefCell<Vec<Value>>>,
        rows: &Rc<RefCell<Vec<gtk::Widget>>>,
    ) {
        for row in rows.take() {
            group.remove(&row);
        }
        // Keeps the ranges as they are now. The rows are only drawn again when
        // there are more or fewer: a time may be being typed in one.
        let keep = {
            let (w, group) = (Rc::downgrade(self), group.downgrade());
            let (ranges, rows) = (ranges.clone(), rows.clone());
            Rc::new(move |redraw: bool| {
                let (w, group) = (w.clone(), group.clone());
                let (ranges, rows) = (ranges.clone(), rows.clone());
                glib::spawn_future_local(async move {
                    let Some(w) = w.upgrade() else { return };
                    let draw = || {
                        if let Some(group) = group.upgrade() {
                            w.fill_quiet_hours(&group, &ranges, &rows);
                        }
                    };
                    if redraw {
                        draw();
                    }
                    let now = ranges.borrow().clone();
                    if !w.change_pref(QUIET_HOURS, json!(now)).await {
                        ranges.replace(w.stored_quiet_hours());
                        draw();
                    }
                });
            })
        };
        let drawn = ranges.borrow().clone();
        for (at, range) in drawn.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(t("settings.quietHours.from"))
                .build();
            for (key, tooltip) in [
                ("start", t("settings.quietHours.from")),
                ("end", t("settings.quietHours.until")),
            ] {
                let entry = gtk::Entry::builder()
                    .text(as_shown(&str_of(range, key)))
                    .tooltip_text(tooltip)
                    .width_chars(8)
                    .max_width_chars(8)
                    .valign(gtk::Align::Center)
                    .build();
                // Kept once it is a time: with Enter, or as the entry is left.
                let commit = {
                    let (keep, ranges, entry) = (keep.clone(), ranges.clone(), entry.downgrade());
                    let rows = rows.clone();
                    move || {
                        let Some(entry) = entry.upgrade() else { return };
                        // Left because its row is taken away: `at` may be
                        // another's by now.
                        if rows.borrow().is_empty() || entry.root().is_none() {
                            return;
                        }
                        let Some(was) = ranges.borrow().get(at).map(|range| str_of(range, key))
                        else {
                            return;
                        };
                        let time = clock(&entry.text()).unwrap_or_else(|| was.clone());
                        entry.set_text(&as_shown(&time));
                        if time != was {
                            ranges.borrow_mut()[at][key] = json!(time);
                            keep(false);
                        }
                    }
                };
                let leaving = gtk::EventControllerFocus::new();
                let left = commit.clone();
                leaving.connect_leave(move |_| left());
                entry.add_controller(leaving);
                entry.connect_activate(move |_| commit());
                if key == "end" {
                    row.add_suffix(&gtk::Label::new(Some("until")));
                }
                row.add_suffix(&entry);
            }
            let on = gtk::Switch::builder()
                .active(range["enabled"] != false)
                .valign(gtk::Align::Center)
                .tooltip_text(t("settings.quietHours.add"))
                .build();
            let (keeping, changed) = (keep.clone(), ranges.clone());
            on.connect_active_notify(move |on| {
                if let Some(range) = changed.borrow_mut().get_mut(at) {
                    range["enabled"] = json!(on.is_active());
                }
                keeping(false);
            });
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(t("settings.quietHours.remove"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let (keeping, left) = (keep.clone(), ranges.clone());
            remove.connect_clicked(move |_| {
                if at < left.borrow().len() {
                    left.borrow_mut().remove(at);
                }
                keeping(true);
            });
            row.add_suffix(&on);
            row.add_suffix(&remove);
            group.add(&row);
            rows.borrow_mut().push(row.upcast());
        }
        let add = adw::ButtonRow::builder()
            .title(t("settings.quietHours.add"))
            .start_icon_name("list-add-symbolic")
            .build();
        let ranges = ranges.clone();
        add.connect_activated(move |_| {
            let range = json!({ "enabled": true, "start": "22:00", "end": "07:00" });
            ranges.borrow_mut().push(range);
            keep(true);
        });
        group.add(&add);
        rows.borrow_mut().push(add.upcast());
    }

    /// Privacy: one-time code detection.
    fn privacy_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.privacy"))
            .build();
        group.add(&self.pref_switch(
            t("settings.privacy.detectCodes"),
            t("settings.privacy.detectCodesHint"),
            CODES,
            self.prefs.on(CODES, false),
        ));
        group
    }

    /// Senders whose remote content always loads.
    fn remote_senders_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let senders = self.prefs.list(REMOTE_SENDERS);
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.privacy.remoteSenders"))
            .description(if senders.is_empty() {
                t("settings.privacy.noRemoteSenders")
            } else {
                t("settings.privacy.remoteSendersHint")
            })
            .build();
        for sender in senders {
            let row = adw::ActionRow::builder()
                .title(&sender)
                .use_markup(false)
                .build();
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(t("settings.privacy.removeRemoteSender"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let (w, line, list) = (Rc::downgrade(self), row.downgrade(), group.downgrade());
            remove.connect_clicked(move |_| {
                let (w, line, list) = (w.clone(), line.clone(), list.clone());
                let sender = sender.clone();
                glib::spawn_future_local(async move {
                    if let Some(w) = w.upgrade()
                        && w.trust_sender(&sender, false).await
                        && let (Some(line), Some(list)) = (line.upgrade(), list.upgrade())
                    {
                        list.remove(&line);
                    }
                });
            });
            row.add_suffix(&remove);
            group.add(&row);
        }
        group
    }

    /// Always load remote content from `sender`, or no longer.
    pub async fn trust_sender(self: &Rc<Self>, sender: &str, on: bool) -> bool {
        let sender = sender.trim().to_lowercase();
        let senders = with_item(self.prefs.list(REMOTE_SENDERS), &sender, on);
        self.change_pref(REMOTE_SENDERS, json!(senders)).await
    }

    /// Preferences, "Composer": composing messages.
    pub fn composer_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("settings.sections.composer"))
            .name("composer")
            .icon_name("document-edit-symbolic")
            .build();
        let prefs = &self.prefs;
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.sections.general"))
            .build();
        let (default_reply, _) = self.pref_toggles(
            t("settings.composer.defaultReply"),
            t("settings.composer.defaultReplyHint"),
            DEFAULT_REPLY,
            &[
                t("chat.actions.reply").into(),
                t("chat.actions.replyAll").into(),
            ],
            vec![json!("reply"), json!("all")],
            &json!(if prefs.replies_to_all() {
                "all"
            } else {
                "reply"
            }),
        );
        group.add(&default_reply);
        group.add(&self.pref_switch(
            t("settings.composer.quoteReplies"),
            t("settings.composer.quoteRepliesHint"),
            QUOTE,
            prefs.quotes(),
        ));
        let hint = |enter: bool| match enter {
            true => t("settings.composer.sendShortcutEnterHint").to_string(),
            false => tf(
                "settings.composer.sendShortcutModHint",
                &[("shortcut", &"Ctrl+Enter")],
            ),
        };
        let (send_with, keys) = self.pref_toggles(
            t("settings.composer.sendMessageWith"),
            &hint(prefs.enter_sends()),
            SEND_KEY,
            &["Ctrl+Enter".into(), "Enter".into()],
            vec![json!("mod_enter"), json!("enter")],
            &json!(if prefs.enter_sends() {
                "enter"
            } else {
                "mod_enter"
            }),
        );
        let row = send_with.downgrade();
        keys.connect_active_notify(move |keys| {
            if let Some(row) = row.upgrade() {
                row.set_subtitle(&hint(keys.active() == 1));
            }
        });
        group.add(&send_with);
        group.add(&self.pref_choice(
            t("settings.composer.format"),
            t("settings.composer.formatHint"),
            FORMAT,
            &[
                t("settings.composer.formatAuto").into(),
                t("composer.modes.richText").into(),
                t("composer.modes.plainText").into(),
            ],
            FORMATS.iter().map(|value| json!(value)).collect(),
            &json!(prefs.format()),
        ));
        group.add(&self.pref_choice(
            t("settings.composer.suggestFrom"),
            t("settings.composer.suggestFromHint"),
            SUGGEST,
            &[
                t("settings.composer.suggestFromEveryone").into(),
                t("settings.composer.suggestFromWritten").into(),
                t("settings.composer.suggestFromNone").into(),
            ],
            SUGGEST_CHOICES.iter().map(|value| json!(value)).collect(),
            &json!(prefs.suggests_from()),
        ));
        page.add(&group);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(value: Value) -> Prefs {
        Prefs(RefCell::new(value))
    }

    #[test]
    fn a_setting_never_set_has_merons_default() {
        for unset in [Value::Null, json!({}), json!({ SEND_KEY: 3, AVATARS: "x" })] {
            let prefs = prefs(unset);
            assert_eq!(prefs.read_after(), Some(0));
            assert!(!prefs.quotes() && !prefs.enter_sends() && prefs.avatars());
            assert_eq!(prefs.suggests_from(), "everyone");
            assert_eq!(prefs.format(), "auto");
            assert!(!prefs.replies_to_all());
            assert_eq!(prefs.message_scale(), 1.0);
        }
    }

    #[test]
    fn a_conversation_is_laid_out_as_set() {
        let unset = prefs(json!({ FOOTER: "sideways" }));
        assert_eq!(unset.footer(), "reply");
        assert_eq!(unset.long(), Long::Folds);
        assert!(unset.tabs() && unset.calendar() && unset.tasks() && !unset.fits_wide());
        let set = prefs(json!({ FOOTER: "none", LONG_SCROLLS: true, TABS: false }));
        assert_eq!(set.footer(), "none");
        assert_eq!(set.long(), Long::Scrolls);
        assert!(!set.tabs());
        assert!(!set.stacks() && prefs(json!({ LAYOUT: "traditional" })).stacks());
        assert_eq!(unset.toolbar(), USUAL_TOOLS);
        // None at all is a choice too, and what isn't known is left out.
        assert!(prefs(json!({ TOOLBAR: [] })).toolbar().is_empty());
        let pinned = prefs(json!({ TOOLBAR: ["star", "launch", "print", "star"] }));
        assert_eq!(pinned.toolbar(), ["star", "print"]);
        let unread = prefs(json!({ TOOLBAR: ["unread", "archive", "reply"] }));
        assert_eq!(unread.toolbar(), ["unread", "archive"]);
        assert_eq!(unset.footer_buttons(), USUAL_FOOTER_TOOLS);
        let below = prefs(json!({ FOOTER_ACTIONS: ["move", "reply", "launch", "move"] }));
        assert_eq!(below.footer_buttons(), ["move", "reply"]);
        // Shown whole, there is nothing to scroll.
        let both = prefs(json!({ LONG_SCROLLS: true, LONG_WHOLE: true }));
        assert_eq!(both.long(), Long::Whole);
    }

    #[test]
    fn a_font_is_named_by_meron_or_by_itself() {
        assert_eq!(families(""), "");
        assert_eq!(families("mono"), "monospace");
        assert_eq!(css_families(&families("mono")), "monospace");
        assert_eq!(css_families(&families("Fira Sans")), "\"Fira Sans\"");
        assert_eq!(
            css_families(&families("georgia")),
            "\"Georgia\", \"Times New Roman\", serif"
        );
        // Nothing gets out of the name.
        assert_eq!(
            css_families(&families("A\"; } body { display: none")),
            "\"A  body  display: none\""
        );
    }

    #[test]
    fn settings_are_read_as_meron_writes_them() {
        let prefs = prefs(json!({
            READ_AFTER: -1,
            SUGGEST: "written",
            MESSAGE_SCALE: 1000,
            HIDDEN_ACCOUNTS: ["a@example.org"],
            REMOTE_SENDERS: ["news@example.org"],
        }));
        assert_eq!(prefs.read_after(), None);
        assert_eq!(prefs.suggests_from(), "written");
        assert_eq!(prefs.message_scale(), 4.0);
        assert!(prefs.hides("a@example.org") && !prefs.hides("b@example.org"));
        assert!(prefs.trusts(" News@Example.org ") && !prefs.trusts(""));
        prefs.put(READ_AFTER, json!(3));
        assert_eq!(prefs.read_after(), Some(3));
    }

    #[test]
    fn a_list_holds_an_item_once() {
        let list = |items: &[&str]| {
            items
                .iter()
                .map(|item| item.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(with_item(list(&["a", "b"]), "a", true), list(&["b", "a"]));
        assert_eq!(with_item(list(&["a", "b"]), "a", false), list(&["b"]));
    }

    #[test]
    fn quiet_hours_are_kept_as_the_core_reads_them() {
        assert_eq!(clock("7:05").as_deref(), Some("07:05"));
        assert_eq!(clock("25:00"), None);
        assert_eq!(clock("soon"), None);
    }
}
