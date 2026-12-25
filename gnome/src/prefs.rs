//! Meron's own settings, as this app follows them: read together with the
//! accounts, kept here for whatever draws by them, and changed from
//! Preferences. They live in the core, shared by every Meron app that uses
//! its profile, and synced between computers.

use super::{Load, Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const READ_AFTER: &str = "mark_as_read_after";
pub const QUOTE: &str = "quote_replies";
pub const SEND_KEY: &str = "send_shortcut";
pub const SUGGEST: &str = "suggest_contacts_from";
pub const QUIET_HOURS: &str = "quiet_hours";
pub const CODES: &str = "detect_one_time_codes";
pub const REMOTE_SENDERS: &str = "remote_image_senders";
pub const AVATARS: &str = "show_thread_avatars";
pub const PREVIEW: &str = "thread_preview_line";
pub const BADGES: &str = "show_unread_account_badge";
pub const UNIFIED: &str = "show_unified_inbox_in_sidenav";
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

pub const LAYOUT: &str = "conversation_layout";
pub const TOOLBAR: &str = "conversation_toolbar";

const KEYS: [&str; 29] = [
    crate::hotkeys::OVERRIDES,
    READ_AFTER,
    QUOTE,
    SEND_KEY,
    SUGGEST,
    QUIET_HOURS,
    CODES,
    REMOTE_SENDERS,
    AVATARS,
    PREVIEW,
    BADGES,
    UNIFIED,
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
    LAYOUT,
    TOOLBAR,
    crate::views::VIEWS,
    crate::rail_order::ORDER,
];

/// What can stand at the top of a conversation, by Meron's names, in the
/// order those that don't are listed.
const TOOLS: [(&str, &str); 8] = [
    ("archive", "Archive"),
    ("spam", "Mark as Spam"),
    ("delete", "Delete"),
    ("tasks", "Add to Tasks"),
    ("star", "Star"),
    ("print", "Print"),
    ("saveEml", "Save as File"),
    ("openInNewWindow", "Open in New Window"),
];
const USUAL_TOOLS: [&str; 4] = ["archive", "delete", "tasks", "star"];

/// The seconds Meron offers before an open conversation counts as read.
const READ_CHOICES: [i64; 6] = [0, 1, 2, 3, 5, -1];
const SUGGEST_CHOICES: [&str; 3] = ["everyone", "written", "none"];
const SCALES: [i64; 9] = [80, 90, 100, 110, 125, 150, 200, 300, 400];

const FOOTERS: [&str; 3] = ["reply", "actions", "none"];
/// The fonts Meron offers for messages by a name of its own, with what each
/// is here, as CSS and as Pango take them. Any other is a font's own name.
const FONTS: [(&str, &str, &str); 4] = [
    ("system", "System", "system-ui, sans-serif"),
    ("helvetica", "Helvetica", "Helvetica Neue, Helvetica, Arial"),
    ("georgia", "Georgia", "Georgia, Times New Roman, serif"),
    ("mono", "Monospace", "monospace"),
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

/// How large message bodies are drawn, for the labels that show them.
pub fn message_scale() -> f64 {
    SCALE.get()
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

    /// Whether Enter alone sends a quick reply.
    pub fn enter_sends(&self) -> bool {
        self.0.borrow()[SEND_KEY] == "enter"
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

    pub fn calendar_in_strip(&self) -> bool {
        self.on(CALENDAR_IN_STRIP, true)
    }

    /// The unread count by each account. Meron leaves it out unless asked;
    /// this app showed it from the start, so it takes a "no" to go.
    pub fn badges(&self) -> bool {
        self.on(BADGES, true)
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
        if !self.0.borrow()[TOOLBAR].is_array() {
            return USUAL_TOOLS.to_vec();
        }
        let mut pinned = Vec::new();
        for set in self.list(TOOLBAR) {
            if let Some((id, _)) = TOOLS.iter().find(|(id, _)| *id == set)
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

/// A time of day as Meron keeps it, from what was typed.
fn clock(typed: &str) -> Option<String> {
    crate::task_editor::parse_time(typed).map(|time| time.format("%H:%M").to_string())
}

impl Window {
    /// Read the settings, as the core has them.
    pub async fn read_prefs(self: &Rc<Self>) {
        let wanted = json!({ "keys": KEYS });
        match self.core.call("app.prefsGet", wanted).await {
            Ok(result) => {
                self.prefs.0.replace(result["prefs"].clone());
                self.follow_prefs();
                self.follow_hotkeys();
            }
            Err(err) => eprintln!("meron-gnome: app.prefsGet: {err}"),
        }
    }

    /// What a setting changes outside the lists, which are drawn by them.
    fn follow_prefs(self: &Rc<Self>) {
        SCALE.set(self.prefs.message_scale());
        FONT.set(families(&str_of(&self.prefs.0.borrow(), MESSAGE_FONT)));
        crate::fold::set_long(self.prefs.long());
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
        self.panels
            .mini
            .set_show_week_numbers(self.prefs.week_numbers());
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
            AVATARS | PREVIEW => {
                if self.on_board() {
                    self.open_board();
                } else {
                    self.board.stale.set(true);
                }
                self.clone().load_threads(Load::Quiet);
            }
            BADGES | UNIFIED | HIDDEN_ACCOUNTS | crate::rail_order::ORDER => self.redraw_strip(),
            WEEK_NUMBERS if self.on_calendar() => self.clone().load_full_calendar(),
            crate::views::VIEWS => self.views_changed(),
            crate::hotkeys::OVERRIDES => self.follow_hotkeys(),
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

    /// Preferences, "Messages": reading them.
    pub fn messages_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title("Messages")
            .name("messages")
            .icon_name("mail-unread-symbolic")
            .build();
        let prefs = &self.prefs;

        let reading = adw::PreferencesGroup::builder().title("Reading").build();
        let names: Vec<String> = READ_CHOICES
            .iter()
            .map(|seconds| match seconds {
                0 => "Immediately".to_string(),
                1 => "1 Second".to_string(),
                -1 => "Never".to_string(),
                n => format!("{n} Seconds"),
            })
            .collect();
        reading.add(&self.pref_choice(
            "Mark as Read After",
            "How long a conversation is open first",
            READ_AFTER,
            &names,
            READ_CHOICES.iter().map(|value| json!(value)).collect(),
            &json!(prefs.read_after().map_or(-1, i64::from)),
        ));
        let now = (prefs.message_scale() * 100.0).round() as i64;
        let mut scales = SCALES.to_vec();
        if !scales.contains(&now) {
            // Set in between by another Meron app.
            scales.push(now);
            scales.sort();
        }
        let names: Vec<String> = scales.iter().map(|scale| format!("{scale}%")).collect();
        reading.add(&self.pref_choice(
            "Message Text Size",
            "Other text follows your system text size",
            MESSAGE_SCALE,
            &names,
            scales.iter().map(|value| json!(value)).collect(),
            &json!(now),
        ));
        reading.add(&self.pref_switch(
            "Fit Wide Messages",
            "Shrink formatted mail too wide for the conversation",
            FITS_WIDE,
            prefs.fits_wide(),
        ));
        reading.add(&self.message_font_row());
        reading.add(&self.pref_switch(
            "Dark Message Bodies",
            "Darken formatted mail while the app is dark. Images keep their colors.",
            DARK_BODIES,
            prefs.dark_bodies(),
        ));
        reading.add(&self.pref_switch(
            "Detect One-Time Codes",
            "Offer the code of a sign-in mail to copy",
            CODES,
            prefs.on(CODES, false),
        ));
        page.add(&reading);
        page.add(&self.conversation_group());

        let lists = adw::PreferencesGroup::builder()
            .title("Message Lists")
            .build();
        lists.add(&self.pref_switch(
            "Avatars",
            "Turn off for more compact rows",
            AVATARS,
            prefs.avatars(),
        ));
        lists.add(&self.pref_switch(
            "Preview Line",
            "How the message begins, below its subject",
            PREVIEW,
            prefs.preview_line(),
        ));
        page.add(&lists);
        page.add(&self.sidebar_group());
        page.add(&self.quiet_hours_group());
        page.add(&self.remote_senders_group());
        page
    }

    /// How a conversation is laid out.
    fn conversation_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let prefs = &self.prefs;
        let group = adw::PreferencesGroup::builder()
            .title("Conversations")
            .description("One already open changes when it is opened again")
            .build();
        group.add(&self.pref_choice(
            "Layout",
            "Bubbles, or full-width messages with older ones collapsed",
            LAYOUT,
            &["Chat", "Traditional"].map(str::to_string),
            vec![json!("chat"), json!("traditional")],
            &json!(if prefs.stacks() {
                "traditional"
            } else {
                "chat"
            }),
        ));
        let names = |names: [&str; 3]| names.map(str::to_string);
        let w = Rc::downgrade(self);
        group.add(&ask::combo(
            "Long Messages",
            "Fold to the first lines, scroll inside, or show in full",
            &names(["Fold", "Scroll", "Full"]),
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
        ));
        group.add(&self.pref_choice(
            "Bottom of Conversation",
            "A reply box, buttons to reply, forward and delete, or nothing",
            FOOTER,
            &names(["Reply Box", "Buttons", "Nothing"]),
            FOOTERS.iter().map(|value| json!(value)).collect(),
            &json!(prefs.footer()),
        ));
        group.add(&self.pref_switch(
            "Several Conversation Tabs",
            "Turn off to show one conversation at a time",
            TABS,
            prefs.tabs(),
        ));
        let toolbar = adw::ExpanderRow::builder()
            .title("Top of Conversation")
            .subtitle("What isn't there is in the conversation's menu")
            .build();
        let pinned = Rc::new(RefCell::new(prefs.toolbar()));
        self.fill_toolbar(&toolbar, &pinned, &Rc::default());
        group.add(&toolbar);
        group
    }

    /// What can be at the top of a conversation: what is, in its order, then
    /// the rest, each with a switch. `chosen` has each change at once, so one
    /// made while another is being kept adds to it.
    fn fill_toolbar(
        self: &Rc<Self>,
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
                            w.fill_toolbar(&list, &chosen, &rows);
                        }
                    };
                    draw();
                    let tools = chosen.borrow().clone();
                    if !w.change_pref(TOOLBAR, json!(tools)).await {
                        chosen.replace(w.prefs.toolbar());
                        draw();
                    }
                });
            })
        };
        let rest = TOOLS.iter().filter(|(id, _)| !pinned.contains(id));
        let all = pinned
            .iter()
            .filter_map(|id| TOOLS.iter().find(|(tool, _)| tool == id))
            .chain(rest);
        for (at, (id, title)) in all.enumerate() {
            let row = adw::ActionRow::builder().title(*title).build();
            let is_pinned = at < pinned.len();
            for (icon, tooltip, to) in [
                ("go-up-symbolic", "Move Up", at.checked_sub(1)),
                ("go-down-symbolic", "Move Down", Some(at + 1)),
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
            .title("Message Font")
            .subtitle("Mail that names its own fonts keeps them")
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
                        Some((_, name, _)) => name,
                        None if set.is_empty() => "Default",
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
        for (id, name) in
            std::iter::once(("", "Default")).chain(FONTS.iter().map(|(id, name, _)| (*id, *name)))
        {
            let choose = choose.clone();
            choices.push((name, Rc::new(move || choose(id.to_string()))));
        }
        let window = self.window.downgrade();
        choices.push((
            "Other…",
            Rc::new(move || {
                let (window, choose) = (window.upgrade(), choose.clone());
                glib::spawn_future_local(async move {
                    let dialog = gtk::FontDialog::builder().title("Message Font").build();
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
    fn sidebar_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let prefs = &self.prefs;
        let group = adw::PreferencesGroup::builder().title("Sidebar").build();
        group.add(&self.pref_switch("Unified Inbox", "", UNIFIED, prefs.unified()));
        group.add(&self.pref_switch("Calendar", "", CALENDAR_IN_STRIP, prefs.calendar_in_strip()));
        group.add(&self.pref_switch(
            "Unread Counts",
            "How many unread messages each account has",
            BADGES,
            prefs.badges(),
        ));
        let accounts = adw::ExpanderRow::builder()
            .title("Accounts")
            .subtitle("Mail of one left out is still in the unified inbox")
            .build();
        // Has each change at once, so one made while another is being kept
        // adds to it.
        let hidden = Rc::new(RefCell::new(prefs.list(HIDDEN_ACCOUNTS)));
        for account in self.accounts.borrow().iter() {
            let id = str_of(account, "id");
            let row = adw::SwitchRow::builder()
                .title(str_of(account, "display_name"))
                .use_markup(false)
                .active(!prefs.hides(&id))
                .build();
            let (w, hidden) = (Rc::downgrade(self), hidden.clone());
            let putting_back = Rc::new(Cell::new(false));
            row.connect_active_notify(move |row| {
                if putting_back.get() {
                    return;
                }
                let Some(w) = w.upgrade() else { return };
                let shown = row.is_active();
                let next = with_item(hidden.take(), &id, !shown);
                hidden.replace(next.clone());
                let (row, id) = (row.clone(), id.clone());
                let (hidden, putting_back) = (hidden.clone(), putting_back.clone());
                glib::spawn_future_local(async move {
                    if !w.change_pref(HIDDEN_ACCOUNTS, json!(next)).await {
                        let before = with_item(hidden.take(), &id, shown);
                        hidden.replace(before);
                        putting_back.set(true);
                        row.set_active(!shown);
                        putting_back.set(false);
                    }
                });
            });
            accounts.add_row(&row);
        }
        group.add(&accounts);
        group
    }

    /// Leave an account out of the strip, or put it back.
    pub fn hide_from_strip(self: &Rc<Self>, id: &str, hidden: bool) {
        let next = with_item(self.prefs.list(HIDDEN_ACCOUNTS), id, hidden);
        let w = self.clone();
        glib::spawn_future_local(async move { w.change_pref(HIDDEN_ACCOUNTS, json!(next)).await });
    }

    /// The hours no new mail is told of, each a row to change.
    fn quiet_hours_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Quiet Hours")
            .description(
                "No new-mail notifications during these hours, every day. Mail still arrives.",
            )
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
            let row = adw::ActionRow::builder().title("From").build();
            for (key, tooltip) in [("start", "From"), ("end", "Until")] {
                let entry = gtk::Entry::builder()
                    .text(str_of(range, key))
                    .tooltip_text(tooltip)
                    .width_chars(5)
                    .max_width_chars(5)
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
                        entry.set_text(&time);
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
                .tooltip_text("Use This Range")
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
                .tooltip_text("Remove Range")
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
            .title("Add Range")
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

    /// The senders whose remote content loads, each to take off again.
    fn remote_senders_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let senders = self.prefs.list(REMOTE_SENDERS);
        let group = adw::PreferencesGroup::builder()
            .title("Remote Content")
            .description(if senders.is_empty() {
                "Senders you always allow from a message are listed here."
            } else {
                "Loaded from these senders in every account."
            })
            .build();
        for sender in senders {
            let row = adw::ActionRow::builder()
                .title(&sender)
                .use_markup(false)
                .build();
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("No Longer Allow")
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

    /// Preferences, "Writing": composing messages.
    pub fn writing_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title("Writing")
            .name("writing")
            .icon_name("document-edit-symbolic")
            .build();
        let prefs = &self.prefs;
        let group = adw::PreferencesGroup::new();
        group.add(&self.pref_switch(
            "Quote Original in Replies",
            "Include the message you're replying to below your reply",
            QUOTE,
            prefs.quotes(),
        ));
        group.add(&self.pref_choice(
            "Send Quick Replies With",
            "With Enter, Shift+Enter adds a new line",
            SEND_KEY,
            &["Ctrl+Enter".into(), "Enter".into()],
            vec![json!("mod_enter"), json!("enter")],
            &json!(if prefs.enter_sends() {
                "enter"
            } else {
                "mod_enter"
            }),
        ));
        group.add(&self.pref_choice(
            "Suggest Recipients From",
            "Contacts in your address books are always suggested",
            SUGGEST,
            &[
                "All Your Mail".into(),
                "People You've Written To".into(),
                "Address Books Only".into(),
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
