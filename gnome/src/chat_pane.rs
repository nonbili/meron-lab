//! An open chat: its messages, the oldest reached by scrolling up, and the
//! box to write in. It stays at the newest message while that is in view,
//! and reads the chat as it is seen there.

use super::chat_compose::Composer;
use super::chat_media::MediaView;
use super::chat_search::ChatSearch;
use super::chats::{self, ChatKey, Unsent};
use super::{Target, Window, ask, label, str_of};
use adw::prelude::*;
use chrono::{Datelike, Local, TimeZone};
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

const PAGE: usize = 50;
const MAX_PAGE: usize = 200;
/// Enough to fill a tall window.
const SCREENFUL: usize = 30;
/// How far back a search result is looked for: 10,000 messages.
const TARGET_PAGES: usize = 50;
/// How close to the oldest message, in pixels, to get the ones before it.
const NEAR_TOP: f64 = 400.0;
/// How close to the newest message still counts as being at it.
const NEAR_BOTTOM: f64 = 40.0;
const HIGHLIGHT: Duration = Duration::from_secs(2);
/// Messages of one sender this close together read as one turn.
const TURN_MS: i64 = 5 * 60_000;

/// Runs once a place comes into view.
type WhenSeen = (glib::WeakRef<gtk::Widget>, Box<dyn Fn()>);

/// Where the view stays as messages come and go.
#[derive(Clone, Copy, PartialEq)]
enum Keep {
    /// At the newest message.
    End,
    /// This far from it: older ones came in above.
    FromEnd(f64),
    Place,
}

pub struct Pane {
    w: Weak<Window>,
    pub key: ChatKey,
    /// The thread shown alone, or empty.
    pub thread: String,
    pub root: glib::WeakRef<gtk::Box>,
    pub chat: RefCell<Value>,
    /// Newest first, as the core gives them.
    pub messages: RefCell<Vec<Value>>,
    /// Asks for the page after them; empty at the oldest one stored.
    next: RefCell<String>,
    missing_newest: Cell<bool>,
    /// How many of the newest messages to show, if there are that many.
    depth: Cell<usize>,
    /// The oldest message shown when `depth` was last reached: how far back
    /// someone reading there needs.
    floor: RefCell<(usize, Value)>,
    /// One reading at a time, and whether one more is waiting.
    turn: (async_channel::Sender<()>, async_channel::Receiver<()>),
    waiting: Cell<bool>,
    loading: Cell<bool>,
    loaded: Cell<bool>,
    /// A message is still being looked for, so nothing is read yet.
    seeking: Cell<bool>,
    /// The message to bring into view once it is found: the last one asked for.
    target: Cell<i64>,
    /// The attachments, by message, place in it and ID, whose spoiler was lifted:
    /// they are drawn anew as they arrive.
    pub uncovered: RefCell<HashSet<(i64, usize, String)>>,
    /// The same for texts, by message, as they were then.
    pub uncovered_text: RefCell<HashMap<i64, Vec<Value>>>,
    /// The attachments shown, by message and place in it: what plays in one
    /// goes on as its message is drawn anew.
    pub media: RefCell<HashMap<(i64, usize), Rc<MediaView>>>,
    /// The newest message the service was told is read.
    marked: Cell<i64>,

    avatar: gtk::Box,
    title: gtk::Label,
    state: gtk::Label,
    /// The picture and name the avatar was drawn from.
    drawn_avatar: RefCell<Option<(String, String)>>,
    find: gtk::Button,
    search: Rc<ChatSearch>,
    /// Behind the messages, and what it was made from.
    behind: adw::Bin,
    drawn_behind: RefCell<Value>,
    menu: gtk::Box,
    /// The choices in the menu: unchanged, it stays, and so does its popover.
    drawn_menu: RefCell<Vec<String>>,
    error: gtk::Label,
    scroll: gtk::ScrolledWindow,
    column: gtk::Box,
    spinner: adw::Spinner,
    /// Each message's row, and what it was drawn from.
    rows: RefCell<HashMap<i64, (String, gtk::Box)>>,
    keep: Cell<Keep>,
    /// How much there was to scroll when it was last put there: a change that
    /// comes with another height isn't the user's.
    height: Cell<(f64, f64)>,
    settling: Cell<bool>,
    unseen: RefCell<Vec<WhenSeen>>,
    /// What answers an invitation, or says why nothing can be written.
    foot: gtk::Box,
    drawn_foot: RefCell<String>,
    pub composer: RefCell<Option<Rc<Composer>>>,
}

/// Held while the messages are read.
struct Turn(async_channel::Receiver<()>);

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = self.0.try_recv();
    }
}

fn day_of(message: &Value) -> Option<chrono::NaiveDate> {
    let ms = message["date"].as_i64()?;
    Some(Local.timestamp_millis_opt(ms).single()?.date_naive())
}

fn day_label(day: chrono::NaiveDate) -> String {
    let today = Local::now().date_naive();
    let shape = if day.year() == today.year() {
        "%A, %-d %B"
    } else {
        "%A, %-d %B %Y"
    };
    day.format(shape).to_string()
}

pub fn id_of(message: &Value) -> i64 {
    message["id"].as_i64().unwrap_or_default()
}

/// Whether `message` begins a turn, after the `older` one.
fn begins_turn(older: Option<&Value>, message: &Value) -> bool {
    let Some(older) = older else { return true };
    let date = |message: &Value| message["date"].as_i64().unwrap_or_default();
    day_of(older) != day_of(message)
        || !older["notice"].is_null()
        || older["outgoing"] != message["outgoing"]
        || older["sender_id"] != message["sender_id"]
        || date(message) - date(older) > TURN_MS
}

/// The newest message a chat can be read up to: one still being sent has no
/// place in it yet.
pub fn newest_of(messages: &[Value]) -> Option<i64> {
    messages
        .iter()
        .find(|message| matches!(message["state"].as_str(), Some("ok" | "undecryptable")))
        .map(id_of)
}

impl Pane {
    /// The chat's page, reading it now: at its newest message or at `target`.
    pub fn open(w: &Rc<Window>, key: ChatKey, thread: &str, target: i64) -> gtk::Box {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("chat-pane");
        let avatar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let title = label("", &["heading"]);
        let state = label("", &["caption", "dim-label"]);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        names.set_hexpand(true);
        names.set_valign(gtk::Align::Center);
        names.append(&title);
        names.append(&state);
        let menu = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        head.add_css_class("chat-head");
        head.append(&avatar);
        head.append(&names);
        let find = gtk::Button::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("Search in This Chat")
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .visible(false)
            .sensitive(false)
            .build();
        // Its key finds it by this.
        find.set_widget_name(crate::hotkeys::FIND);
        head.append(&find);
        head.append(&menu);
        let error = label("", &["error", "caption", "chat-notice"]);
        error.set_wrap(true);
        error.set_ellipsize(gtk::pango::EllipsizeMode::None);
        error.set_visible(false);

        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.add_css_class("chat-messages");
        column.set_valign(gtk::Align::End);
        let spinner = adw::Spinner::new();
        spinner.set_size_request(24, 24);
        spinner.set_halign(gtk::Align::Center);
        spinner.set_margin_top(12);
        column.append(&spinner);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&column)
            .build();
        let foot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let behind = adw::Bin::new();
        let messages = gtk::Overlay::builder().child(&behind).vexpand(true).build();
        messages.add_overlay(&scroll);
        messages.set_measure_overlay(&scroll, true);

        let pane = Rc::new_cyclic(|this: &Weak<Pane>| Pane {
            w: Rc::downgrade(w),
            chat: RefCell::new(w.chats.chat(&key).unwrap_or_default()),
            key,
            thread: thread.to_string(),
            root: root.downgrade(),
            messages: RefCell::default(),
            next: RefCell::default(),
            missing_newest: Cell::new(false),
            depth: Cell::new(PAGE),
            floor: RefCell::default(),
            turn: async_channel::bounded(1),
            waiting: Cell::new(false),
            loading: Cell::new(false),
            loaded: Cell::new(false),
            seeking: Cell::new(target != 0),
            target: Cell::new(target),
            uncovered: RefCell::default(),
            uncovered_text: RefCell::default(),
            media: RefCell::default(),
            marked: Cell::new(0),
            avatar,
            title,
            state,
            drawn_avatar: RefCell::default(),
            find: find.clone(),
            search: ChatSearch::new(this.clone()),
            behind,
            drawn_behind: RefCell::default(),
            menu,
            drawn_menu: RefCell::default(),
            error: error.clone(),
            scroll: scroll.clone(),
            column,
            spinner,
            rows: RefCell::default(),
            keep: Cell::new(Keep::End),
            height: Cell::new((0.0, 0.0)),
            settling: Cell::new(false),
            unseen: RefCell::default(),
            foot: foot.clone(),
            drawn_foot: RefCell::default(),
            composer: RefCell::default(),
        });
        root.append(&head);
        root.append(pane.search.widget());
        root.append(&error);
        root.append(&messages);
        root.append(&foot);
        let search = Rc::downgrade(&pane.search);
        find.connect_clicked(move |_| {
            if let Some(search) = search.upgrade() {
                search.open();
            }
        });
        w.chats.follow(&pane);
        pane.show_chat();

        let position = scroll.vadjustment();
        let this = Rc::downgrade(&pane);
        position.connect_changed(move |_| {
            let Some(this) = this.upgrade() else { return };
            this.put_back();
            // Once more when all have their place: this may be halfway.
            if !this.settling.replace(true) {
                let this = Rc::downgrade(&this);
                glib::idle_add_local_once(move || {
                    if let Some(this) = this.upgrade() {
                        this.settling.set(false);
                        this.put_back();
                        // Moved while it was laid out, the view shows it only
                        // when it is again.
                        if let Some(view) = this.scroll.child() {
                            view.queue_allocate();
                        }
                        let position = this.scroll.vadjustment();
                        this.height.set((position.upper(), position.page_size()));
                        this.scrolled();
                    }
                });
            }
        });
        let this = Rc::downgrade(&pane);
        position.connect_value_changed(move |_| {
            if let Some(this) = this.upgrade() {
                this.scrolled();
            }
        });
        // Coming back to the window, the chat in view is read.
        let this = Rc::downgrade(&pane);
        let active = w.window.connect_is_active_notify(move |_| {
            if let Some(this) = this.upgrade() {
                this.mark_read();
            }
        });
        // So it is once no dialog is over it any more.
        let this = Rc::downgrade(&pane);
        let uncovered = w.window.connect_visible_dialog_notify(move |_| {
            if let Some(this) = this.upgrade() {
                this.mark_read();
            }
        });
        let this = Rc::downgrade(&pane);
        root.connect_map(move |_| {
            let this = this.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = this.upgrade() {
                    this.mark_read();
                    this.look();
                }
            });
        });
        // The page holds the chat, for as long as it is there.
        let held = RefCell::new(Some((pane.clone(), [active, uncovered])));
        let window = w.window.downgrade();
        root.connect_destroy(move |_| {
            if let Some((pane, watching)) = held.take() {
                if let Some(composer) = pane.composer.take() {
                    composer.leave();
                }
                if let Some(window) = window.upgrade() {
                    for one in watching {
                        window.disconnect(one);
                    }
                }
            }
        });

        let this = pane.clone();
        glib::spawn_future_local(async move {
            this.while_loading(this.first_read(target)).await;
            this.sought(target);
        });
        root
    }

    pub fn window(&self) -> Option<Rc<Window>> {
        self.w.upgrade()
    }

    pub fn service(&self) -> String {
        self.window()
            .map(|w| w.chats.service(&self.key.0))
            .unwrap_or_default()
    }

    pub fn is_paused(&self) -> bool {
        self.window()
            .is_some_and(|w| w.chats.is_paused(&self.key.0))
    }

    pub fn can_download(&self) -> bool {
        let account = self.window().and_then(|w| w.chats.account(&self.key.0));
        account.is_some_and(|account| account["can_download"] == true)
    }

    /// What names it among the drafts: a thread has its own.
    pub fn draft_key(&self) -> String {
        let (account, chat) = &self.key;
        if self.thread.is_empty() {
            format!("{account}:{chat}")
        } else {
            format!("{account}:{chat}#{}", self.thread)
        }
    }

    /// The chat with what can be done in it now: nothing but reading while
    /// its account is paused.
    pub fn can(&self, what: &str) -> bool {
        self.chat.borrow()[what] == true && !self.is_paused()
    }

    fn params(&self) -> Value {
        let mut params = json!({ "account_id": self.key.0, "chat_id": self.key.1 });
        if !self.thread.is_empty() {
            params["thread"] = json!(self.thread);
        }
        params
    }

    // --- Reading the messages ---------------------------------------------

    async fn page(&self, before: &str, limit: usize) -> Result<Value, String> {
        let w = self.window().ok_or_default()?;
        let mut params = self.params();
        params["before"] = json!(before);
        params["limit"] = json!(limit);
        w.core.call("chat.messages", params).await
    }

    /// Read the messages again, at least `depth` back.
    async fn reload(self: &Rc<Self>, depth: usize) -> Result<(), String> {
        self.depth.set(self.depth.get().max(depth));
        let _ = self.turn.0.send(()).await;
        let _turn = Turn(self.turn.1.clone());
        self.waiting.set(false);
        let depth = self.depth.get();
        // Someone reading further back mustn't lose their place to newer
        // messages.
        let floor = {
            let floor = self.floor.borrow();
            let holds = self.keep.get() == Keep::End || depth > floor.0;
            (!holds).then(|| floor.1.clone())
        };
        let date = |message: &Value| message["date"].as_i64().unwrap_or_default();
        let reached = |message: &Value| {
            floor.as_ref().is_none_or(|oldest| {
                id_of(message) == id_of(oldest) || date(message) < date(oldest)
            })
        };
        let mut messages: Vec<Value> = Vec::new();
        let mut first: Option<Value> = None;
        let mut next = String::new();
        loop {
            let left = depth.saturating_sub(messages.len());
            let limit = if left > 0 { left.min(MAX_PAGE) } else { PAGE };
            let page = self.page(&next, limit).await?;
            messages.extend(page["messages"].as_array().cloned().unwrap_or_default());
            next = str_of(&page, "next");
            first.get_or_insert(page);
            let enough = messages.len() >= depth && messages.iter().any(reached);
            if next.is_empty() || enough {
                break;
            }
        }
        if floor.is_none() {
            let oldest = messages.last().cloned().unwrap_or_default();
            self.floor.replace((depth, oldest));
        }
        let first = first.unwrap_or_default();
        self.chat.replace(first["chat"].clone());
        self.missing_newest.set(first["missing_newest"] == true);
        self.next.replace(next);
        self.messages.replace(messages);
        if !self.loaded.replace(true) {
            self.restore(&first["draft"]);
        }
        self.show_error("");
        self.show_chat();
        self.draw();
        self.mark_read();
        self.search.changed();
        Ok(())
    }

    /// What was being written here before.
    fn restore(&self, draft: &Value) {
        let Some(w) = self.window() else { return };
        let mut unsent = w.chats.unsent.borrow_mut();
        if !draft.is_object() || unsent.contains_key(&self.draft_key()) {
            return;
        }
        let mentions = draft["mentions"].as_array().into_iter().flatten();
        let kept = Unsent {
            text: str_of(draft, "text"),
            mentions: mentions
                .map(|one| (str_of(one, "text"), str_of(one, "id")))
                .collect(),
            reply_to: draft["reply_to"].clone(),
            files: Vec::new(),
            change: None,
        };
        unsent.insert(self.draft_key(), kept);
    }

    /// Read the messages again after something happened. All who ask while
    /// one reading waits for its turn share it.
    pub fn refresh(self: &Rc<Self>) {
        if self.waiting.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = this.reload(0).await {
                this.show_error(&err);
            }
        });
    }

    /// Get what is missing right before a message, or with 0 at the end, from
    /// the service.
    async fn fetch(self: &Rc<Self>, before: i64) -> Result<(), String> {
        if self.is_paused() {
            return Ok(());
        }
        let w = self.window().ok_or_default()?;
        let params = json!({
            "account_id": self.key.0, "chat_id": self.key.1, "before": before,
        });
        w.core.call("chat.fetch", params).await?;
        let shown = self.messages.borrow().len();
        self.reload(shown + PAGE).await
    }

    async fn first_read(self: &Rc<Self>, target: i64) -> Result<(), String> {
        self.reload(0).await?;
        if target != 0 && self.thread.is_empty() {
            if !self.reach(target).await?
                && let Some(w) = self.window()
            {
                w.say("That message is no longer here, or too far back.");
            }
            return Ok(());
        }
        self.fill_in().await
    }

    /// Show everything up to a message, and that one in view. Whether it is
    /// there.
    async fn reach(self: &Rc<Self>, target: i64) -> Result<bool, String> {
        let at = |messages: &[Value]| messages.iter().position(|one| id_of(one) == target);
        if at(&self.messages.borrow()).is_none() {
            // Count how far back it is first.
            let mut seen = self.messages.borrow().len();
            let mut next = self.next.borrow().clone();
            let mut found = None;
            for _ in 0..TARGET_PAGES {
                if next.is_empty() || found.is_some() {
                    break;
                }
                let page = self.page(&next, MAX_PAGE).await?;
                let messages = page["messages"].as_array().cloned().unwrap_or_default();
                found = at(&messages).map(|at| seen + at);
                seen += messages.len();
                next = str_of(&page, "next");
            }
            match found {
                Some(back) => self.reload(back + PAGE).await?,
                // Nobody waits for it once something else was asked for.
                None => return Ok(self.target.get() != target),
            }
        }
        // Something else was asked for meanwhile.
        if self.target.get() != target {
            return Ok(true);
        }
        Ok(self.show_message(target))
    }

    /// Get what an open chat should show at once and isn't here.
    async fn fill_in(self: &Rc<Self>) -> Result<(), String> {
        if self.is_paused() {
            return Ok(());
        }
        if !self.thread.is_empty() {
            // Some of it may be missing without a sign of it.
            let w = self.window().ok_or_default()?;
            w.core.call("chat.fetch", self.params()).await?;
            return self.reload(0).await;
        }
        if self.missing_newest.get() {
            self.fetch(0).await?;
        }
        // A first sync brings each chat's last message only.
        let missing = {
            let messages = self.messages.borrow();
            let oldest = messages.last();
            let gap = oldest.filter(|oldest| oldest["missing_before"] == true);
            gap.filter(|_| messages.len() < SCREENFUL).map(id_of)
        };
        match missing {
            Some(before) => self.fetch(before).await,
            None => Ok(()),
        }
    }

    /// Run `work`, unless something is loading already.
    async fn while_loading(self: &Rc<Self>, work: impl Future<Output = Result<(), String>>) {
        if self.loading.replace(true) {
            return;
        }
        self.show_loading();
        let result = work.await;
        self.loading.set(false);
        self.show_error(&result.err().unwrap_or_default());
        self.draw();
        self.show_loading();
    }

    /// Its account goes on after a pause.
    pub fn resumed(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            this.while_loading(this.fill_in()).await;
        });
    }

    fn load_older(self: &Rc<Self>) {
        let missing = {
            let messages = self.messages.borrow();
            let oldest = messages.last();
            let gap = oldest.filter(|oldest| oldest["missing_before"] == true);
            gap.filter(|_| !self.is_paused()).map(id_of)
        };
        let more = !self.next.borrow().is_empty();
        if self.loading.get() || !self.error.label().is_empty() || !(more || missing.is_some()) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let work = async {
                match missing.filter(|_| !more) {
                    Some(before) => this.fetch(before).await,
                    None => {
                        let shown = this.messages.borrow().len();
                        this.reload(shown + PAGE).await
                    }
                }
            };
            this.while_loading(work).await;
        });
    }

    fn load_missing(self: &Rc<Self>, before: i64) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            this.while_loading(this.fetch(before)).await;
        });
    }

    // --- Seeing them --------------------------------------------------------

    fn left_below(&self) -> f64 {
        let position = self.scroll.vadjustment();
        position.upper() - position.page_size() - position.value()
    }

    /// Have the view where it is to stay.
    fn put_back(&self) {
        let position = self.scroll.vadjustment();
        let end = position.upper() - position.page_size();
        match self.keep.get() {
            Keep::End => position.set_value(end),
            Keep::FromEnd(left) => position.set_value(end - left),
            Keep::Place => {}
        }
    }

    fn scrolled(self: &Rc<Self>) {
        let position = self.scroll.vadjustment();
        let height = (position.upper(), position.page_size());
        if self.settling.get() || self.height.get() != height {
            return;
        }
        self.keep.set(if self.left_below() < NEAR_BOTTOM {
            Keep::End
        } else {
            Keep::Place
        });
        self.look();
        self.mark_read();
        if self.loaded.get() && self.scroll.vadjustment().value() < NEAR_TOP {
            self.load_older();
        }
    }

    /// Run `then` once `place` comes into view.
    pub fn when_seen(self: &Rc<Self>, place: &gtk::Widget, then: impl Fn() + 'static) {
        let seen = (place.downgrade(), Box::new(then) as Box<dyn Fn()>);
        self.unseen.borrow_mut().push(seen);
        self.look_soon();
    }

    fn look_soon(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = this.upgrade() {
                this.look();
            }
        });
    }

    fn look(self: &Rc<Self>) {
        if !self.scroll.is_mapped() || self.unseen.borrow().is_empty() {
            return;
        }
        let height = self.scroll.height() as f32;
        let mut seen = Vec::new();
        let mut unplaced = false;
        self.unseen.borrow_mut().retain_mut(|(place, then)| {
            let Some(place) = place.upgrade() else {
                return false;
            };
            unplaced |= place.is_mapped() && place.height() == 0;
            let bounds = place
                .compute_bounds(&self.scroll)
                .filter(|bounds| bounds.height() > 0.0);
            let in_view = bounds
                .is_some_and(|bounds| bounds.y() < height && bounds.y() + bounds.height() > 0.0);
            if in_view {
                seen.push(std::mem::replace(then, Box::new(|| {})));
            }
            !in_view
        });
        for then in seen {
            then();
        }
        // Put there just now, it has no place before the next frame.
        if unplaced {
            let this = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(this) = this.upgrade() {
                    this.look();
                }
            });
        }
    }

    /// Whether the user has its newest messages in front of them.
    pub fn is_seen(&self) -> bool {
        let Some(w) = self.window() else { return false };
        w.window.is_active()
            && w.window.visible_dialog().is_none()
            && self.scroll.is_mapped()
            && self.keep.get() == Keep::End
            && !self.seeking.get()
    }

    // feature: chat.read
    /// Tell the service that the chat is read up to its newest message. Read
    /// means seen; and a thread isn't all there is to read.
    fn mark_read(&self) {
        let unread = self.chat.borrow()["unread"].as_u64().unwrap_or_default();
        if unread == 0 || !self.thread.is_empty() || self.is_paused() || !self.is_seen() {
            return;
        }
        let Some(newest) = newest_of(&self.messages.borrow()) else {
            return;
        };
        let Some(w) = self.window().filter(|_| self.marked.get() != newest) else {
            return;
        };
        self.marked.set(newest);
        let params = json!({ "account_id": self.key.0, "message_id": newest });
        glib::spawn_future_local(async move {
            if let Err(err) = w.core.call("chat.markRead", params).await {
                eprintln!("meron-gnome: chat.markRead: {err}");
            }
        });
    }

    /// Bring a message into view. Whether it is among those shown.
    pub fn show_message(self: &Rc<Self>, id: i64) -> bool {
        let row = self.rows.borrow().get(&id).map(|(_, row)| row.clone());
        let Some(row) = row else { return false };
        self.keep.set(Keep::Place);
        let (this, at) = (Rc::downgrade(self), row.downgrade());
        // Once it has a place: it may have just been put there.
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            let (Some(this), Some(row)) = (this.upgrade(), at.upgrade()) else {
                return;
            };
            let Some(bounds) = row.compute_bounds(&this.column) else {
                return;
            };
            let position = this.scroll.vadjustment();
            let middle = f64::from(bounds.y() + bounds.height() / 2.0);
            position.set_value(middle - position.page_size() / 2.0);
            // Where nothing had to move, nothing else says it is at the end.
            if this.left_below() < NEAR_BOTTOM {
                this.keep.set(Keep::End);
                this.mark_read();
            }
            row.add_css_class("chat-found");
            glib::timeout_add_local_once(HIGHLIGHT, move || row.remove_css_class("chat-found"));
        });
        true
    }

    /// Go to a message, which may be further back than what is loaded.
    pub fn go_to(self: &Rc<Self>, id: i64) {
        self.target.set(id);
        if self.show_message(id) {
            self.seeking.set(false);
            return;
        }
        self.seeking.set(true);
        let this = self.clone();
        glib::spawn_future_local(async move {
            let work = async {
                if !this.loaded.get() {
                    this.reload(0).await?;
                }
                if !this.reach(id).await? {
                    let w = this.window().ok_or_default()?;
                    w.say("That message is no longer here, or too far back.");
                }
                Ok(())
            };
            // What is loading already may take its time: this doesn't wait.
            if !this.loading.get() {
                this.while_loading(work).await;
            } else if let Err(err) = work.await {
                this.show_error(&err);
            }
            this.sought(id);
        });
    }

    /// Looking for `target` is over: go on reading, unless another one is
    /// being looked for by now.
    fn sought(&self, target: i64) {
        if self.target.get() == target {
            self.seeking.set(false);
            self.mark_read();
        }
    }

    pub fn go_to_end(&self) {
        self.target.set(0);
        self.seeking.set(false);
        self.keep.set(Keep::End);
        let position = self.scroll.vadjustment();
        position.set_value(position.upper() - position.page_size());
        self.mark_read();
    }

    // --- Drawing ------------------------------------------------------------

    fn show_error(&self, error: &str) {
        self.error.set_label(error);
        self.error.set_visible(!error.is_empty());
    }

    fn show_loading(&self) {
        self.spinner.set_visible(self.loading.get());
    }

    /// The chat changed in the lists: its name, or what can be done.
    pub fn chat_changed(self: &Rc<Self>) {
        let listed = self.window().and_then(|w| w.chats.chat(&self.key));
        if let Some(listed) = listed {
            self.chat.replace(listed);
        }
        self.show_chat();
        // What a message's menu offers may have changed.
        if self.loaded.get() {
            self.draw();
        }
    }

    pub fn show_state(&self) {
        let Some(w) = self.window() else { return };
        self.state.set_label(&if !self.thread.is_empty() {
            "Thread".to_string()
        } else {
            match w.chats.typing_in(&self.key) {
                Some(name) if name.is_empty() => "Typing…".to_string(),
                Some(name) => format!("{name} is typing…"),
                None => chats::service_name(&self.service()).to_string(),
            }
        });
    }

    fn show_chat(self: &Rc<Self>) {
        let Some(w) = self.window() else { return };
        let chat = self.chat.borrow().clone();
        if !chat.is_object() {
            return;
        }
        let title = w.chats.title(&chat);
        let picture = (str_of(&chat, "avatar"), title.clone());
        if self.drawn_avatar.borrow().as_ref() != Some(&picture) {
            while let Some(old) = self.avatar.first_child() {
                self.avatar.remove(&old);
            }
            self.avatar.append(&w.chat_avatar(&title, &picture.0, 32));
            self.drawn_avatar.replace(Some(picture));
        }
        self.title.set_label(&title);
        self.show_state();
        self.show_background(&w);
        let searchable =
            self.thread.is_empty() && chat["invited"] != true && chat["request"] != true;
        self.find.set_visible(searchable);
        // Its key presses it unseen.
        self.find.set_sensitive(searchable);
        if !searchable {
            self.search.close();
        }
        self.show_menu(&w, &chat, &title);
        self.show_foot(&w, &chat);
    }

    /// The account's background, still behind the scrolling messages.
    pub fn show_background(&self, w: &Rc<Window>) {
        let account = w.chats.account(&self.key.0).unwrap_or_default();
        let chosen = &account["wallpaper"];
        if *self.drawn_behind.borrow() == *chosen {
            return;
        }
        let picture = w.background(chosen);
        // One on a server may still be on its way: looked for again then.
        if picture.is_some() || chosen["kind"] != "custom" {
            self.drawn_behind.replace(chosen.clone());
        }
        self.behind.set_child(picture.as_ref());
    }

    fn show_menu(self: &Rc<Self>, w: &Rc<Window>, chat: &Value, title: &str) {
        let choices = w.chat_choices(chat);
        // What is chosen may ask about the chat by its name.
        let names = choices.iter().map(|(name, _)| name.to_string());
        let drawn: Vec<String> = std::iter::once(title.to_string()).chain(names).collect();
        if *self.drawn_menu.borrow() == drawn {
            return;
        }
        self.drawn_menu.replace(drawn);
        while let Some(old) = self.menu.first_child() {
            self.menu.remove(&old);
        }
        if !self.thread.is_empty() {
            let back = gtk::Button::builder()
                .label("Whole Chat")
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let this = Rc::downgrade(self);
            back.connect_clicked(move |_| {
                if let Some(this) = this.upgrade()
                    && let Some(w) = this.window()
                {
                    w.open_chat(&this.key, 0);
                }
            });
            self.menu.append(&back);
        } else if !choices.is_empty() {
            self.menu
                .append(&ask::menu("view-more-symbolic", "Chat Actions", choices));
        }
    }

    /// Below the messages: the box to write in, or what is in its way.
    fn show_foot(self: &Rc<Self>, w: &Rc<Window>, chat: &Value) {
        let what = if self.is_paused() {
            "paused"
        } else if chat["invited"] == true {
            "invited"
        } else if chat["request"] == true {
            "request"
        } else if chat["can_send"] != true {
            "read-only"
        } else if !self.loaded.get() {
            // What was being written comes with the messages.
            ""
        } else {
            "write"
        };
        if *self.drawn_foot.borrow() == what {
            if let Some(composer) = self.composer.borrow().as_ref() {
                composer.chat_changed(chat);
            }
            return;
        }
        self.drawn_foot.replace(what.to_string());
        while let Some(old) = self.foot.first_child() {
            self.foot.remove(&old);
        }
        // What is written in it is still there afterwards.
        if let Some(composer) = self.composer.take() {
            composer.leave();
        }
        let answers = |text: &str, choices: &[(&'static str, bool, bool, bool)]| {
            let says = label(text, &[]);
            says.set_wrap(true);
            says.set_ellipsize(gtk::pango::EllipsizeMode::None);
            says.set_justify(gtk::Justification::Center);
            says.set_xalign(0.5);
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            buttons.set_halign(gtk::Align::Center);
            for (name, accept, block, main) in choices.iter().copied() {
                let button = gtk::Button::with_label(name);
                if main {
                    button.add_css_class("suggested-action");
                }
                let (this, all) = (Rc::downgrade(self), buttons.downgrade());
                button.connect_clicked(move |_| {
                    let (Some(this), Some(all)) = (this.upgrade(), all.upgrade()) else {
                        return;
                    };
                    let Some(w) = this.window() else { return };
                    all.set_sensitive(false);
                    glib::spawn_future_local(async move {
                        let chat = this.chat.borrow().clone();
                        w.answer_chat(&chat, accept, block).await;
                        all.set_sensitive(true);
                    });
                });
                buttons.append(&button);
            }
            let bar = gtk::Box::new(gtk::Orientation::Vertical, 10);
            bar.add_css_class("chat-foot");
            bar.append(&says);
            bar.append(&buttons);
            bar
        };
        match what {
            "" => {}
            "write" => {
                let composer = Composer::new(w, self);
                self.foot.append(composer.widget());
                composer.focus();
                self.composer.replace(Some(composer));
            }
            "read-only" => {
                let says = label("You can’t write in this chat.", &["dim-label", "chat-foot"]);
                says.set_xalign(0.5);
                self.foot.append(&says);
            }
            "paused" => {
                let bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                bar.add_css_class("chat-foot");
                bar.set_halign(gtk::Align::Center);
                bar.append(&label("This account is paused", &["dim-label"]));
                let resume = gtk::Button::with_label("Resume");
                let (w, account) = (Rc::downgrade(w), self.key.0.clone());
                resume.connect_clicked(move |resume| {
                    if let Some(w) = w.upgrade() {
                        resume.set_sensitive(false);
                        let (resume, account) = (resume.clone(), account.clone());
                        glib::spawn_future_local(async move {
                            if !w.change_chat_account(&account, "paused", false).await {
                                resume.set_sensitive(true);
                            }
                        });
                    }
                });
                bar.append(&resume);
                self.foot.append(&bar);
            }
            // feature: chat.requests
            "invited" => {
                let who = chats::or_unknown(&str_of(chat, "invited_by"));
                let text = format!("{who} invited you to this chat.");
                let choices = [
                    ("Decline", false, false, false),
                    ("Join", true, false, true),
                ];
                self.foot.append(&answers(&text, &choices));
            }
            _ => {
                let group = chat["kind"] != "direct";
                let text = if group {
                    "Somebody you don’t know added you to this group.".to_string()
                } else {
                    format!(
                        "{} wants to write to you. They won’t know you have read this until \
                         you accept.",
                        w.chats.title(chat)
                    )
                };
                let delete = if group { "Leave" } else { "Delete" };
                let choices = [
                    ("Block", false, true, false),
                    (delete, false, false, false),
                    ("Accept", true, false, true),
                ];
                self.foot.append(&answers(&text, &choices));
            }
        }
    }

    fn gap(self: &Rc<Self>, before: i64) -> gtk::Button {
        let button = gtk::Button::builder()
            .label("Load Missing Messages")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "chat-gap"])
            .build();
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.load_missing(before);
            }
        });
        button
    }

    /// Show the messages as they are now. Those that didn't change stay as
    /// they are, with what plays or was uncovered in them.
    fn draw(self: &Rc<Self>) {
        let messages = self.messages.borrow().clone();
        let (paused, loading) = (self.is_paused(), self.loading.get());
        let chat = self.chat.borrow().clone();
        // What a message's row depends on beside the message.
        let around: Vec<String> = chat
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.starts_with("can_") || *key == "kind")
            .map(|(key, value)| format!("{key}{value}"))
            .collect();
        let around = format!("{}{paused}{}", around.concat(), self.can_download());

        let before = self.rows.take();
        let top = before
            .len()
            .checked_sub(1)
            .and_then(|_| self.oldest_drawn(&before));
        let mut rows = HashMap::new();
        let mut last: gtk::Widget = self.spinner.clone().upcast();
        let mut old: HashMap<i64, (String, gtk::Box)> = before;
        for (at, message) in messages.iter().enumerate().rev() {
            let id = id_of(message);
            let older = messages.get(at + 1);
            let new_day = older.is_none_or(|older| day_of(older) != day_of(message));
            // The oldest one's gap is loaded by scrolling to it.
            let gap = message["missing_before"] == true
                && !paused
                && (at + 1 < messages.len() || !loading);
            let first = begins_turn(older, message);
            let drawn = format!("{message}{first}{new_day}{gap}{around}");
            let row = match old.remove(&id) {
                Some((was, row)) if was == drawn => row,
                was => {
                    if let Some((_, row)) = was {
                        self.take_out(&row);
                    }
                    let row = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    if gap {
                        row.append(&self.gap(id));
                    }
                    if let Some(day) = day_of(message).filter(|_| new_day) {
                        let day = label(&day_label(day), &["caption-heading", "dim-label"]);
                        day.set_halign(gtk::Align::Center);
                        day.add_css_class("day-separator");
                        row.append(&day);
                    }
                    row.append(&self.bubble(message, first));
                    row
                }
            };
            if row.parent().is_none() {
                self.column.insert_child_after(&row, Some(&last));
            } else if row.prev_sibling().as_ref() != Some(&last) {
                self.column.reorder_child_after(&row, Some(&last));
            }
            last = row.clone().upcast();
            rows.insert(id, (drawn, row));
        }
        for (_, row) in old.into_values() {
            self.take_out(&row);
        }
        // Those of messages gone, or taken out of theirs.
        self.media
            .borrow_mut()
            .retain(|_, view| view.is_in(&self.column));
        self.rows.replace(rows);
        while let Some(after) = last.next_sibling() {
            self.column.remove(&after);
        }
        if self.missing_newest.get() && !paused && !loading {
            self.column.append(&self.gap(0));
        }
        if messages.is_empty() && self.loaded.get() && !loading && chat["invited"] != true {
            let none = label("No messages here yet", &["dim-label", "chat-foot"]);
            none.set_halign(gtk::Align::Center);
            self.column.append(&none);
        }
        // Older ones came in above: what was in view stays there.
        let oldest = messages.last().map(id_of);
        if self.keep.get() != Keep::End && top.is_some() && top != oldest {
            self.keep.set(Keep::FromEnd(self.left_below()));
        }
        if let Some(composer) = self.composer.borrow().as_ref() {
            composer.messages_changed(&messages, self.next.borrow().is_empty());
        }
    }

    /// Take a message's row out. Had it the focus, GTK would move that to the
    /// first message, and scroll there.
    fn take_out(&self, row: &gtk::Box) {
        let root = row.root();
        let focus = root.as_ref().and_then(|root| root.focus());
        if focus.is_some_and(|focus| focus.is_ancestor(row)) {
            match (self.composer.borrow().as_ref(), &root) {
                (Some(composer), _) => composer.focus(),
                (None, Some(root)) => root.set_focus(None::<&gtk::Widget>),
                _ => {}
            }
        }
        self.column.remove(row);
    }

    /// The oldest of the messages drawn, as the first row in the column.
    fn oldest_drawn(&self, rows: &HashMap<i64, (String, gtk::Box)>) -> Option<i64> {
        let first = self.spinner.next_sibling()?;
        rows.iter()
            .find(|(_, (_, row))| *row == first)
            .map(|(id, _)| *id)
    }
}

/// For what only fails as the window goes away.
trait OrDefault<T> {
    fn ok_or_default(self) -> Result<T, String>;
}

impl<T> OrDefault<T> for Option<T> {
    fn ok_or_default(self) -> Result<T, String> {
        self.ok_or_else(String::new)
    }
}

impl Window {
    /// Open a chat, at its newest message or at `target`: among the chats, or
    /// beside the mail while that is shown.
    pub fn open_chat(self: &Rc<Self>, key: &ChatKey, target: i64) {
        self.show_in_place(key, "", target);
    }

    /// Show only the thread a message is in, or begins.
    pub fn open_chat_thread(self: &Rc<Self>, key: &ChatKey, thread: &str) {
        self.show_in_place(key, thread, 0);
    }

    fn show_in_place(self: &Rc<Self>, key: &ChatKey, thread: &str, target: i64) {
        if !self.on_chats() {
            return self.show_chat_beside(key, thread, target, Target::Current);
        }
        self.close_chat_tabs(&key.0, Some(key.1));
        let view = &self.chats.view;
        view.split.set_show_content(true);
        let open = self.chats.open_panes().into_iter().find(|pane| {
            let there = pane.root.upgrade().and_then(|root| root.parent());
            there.is_some_and(|there| there == view.place)
        });
        if let Some(pane) = open.filter(|pane| pane.key == *key && pane.thread == thread) {
            if target != 0 {
                pane.go_to(target);
            } else {
                pane.go_to_end();
            }
            return;
        }
        let root = Pane::open(self, key.clone(), thread, target);
        view.open.replace(Some(key.clone()));
        view.place.add_child(&root);
        view.place.set_visible_child(&root);
        self.drop_chat_pages(Some(&root));
        self.draw_chat_list();
    }

    /// Take the chats out of the place for them, but for `kept`.
    fn drop_chat_pages(&self, kept: Option<&gtk::Box>) {
        let place = &self.chats.view.place;
        let mut child = place.first_child();
        while let Some(page) = child {
            child = page.next_sibling();
            let is_kept = kept.is_some_and(|kept| *kept.upcast_ref::<gtk::Widget>() == page);
            if !is_kept && page.has_css_class("chat-pane") {
                place.remove(&page);
            }
        }
    }

    /// A chat is gone, or isn't among those listed.
    pub fn close_chat(self: &Rc<Self>, key: &ChatKey) {
        let view = &self.chats.view;
        if view.open.borrow().as_ref() != Some(key) {
            return;
        }
        view.open.take();
        view.place.set_visible_child_name("none");
        view.split.set_show_content(false);
        self.drop_chat_pages(None);
        self.draw_chat_list();
    }

    /// Change how an account is treated, on this computer only. Whether it took.
    pub async fn change_chat_account(
        self: &Rc<Self>,
        account: &str,
        change: &str,
        to: impl Into<Value>,
    ) -> bool {
        let mut params = json!({ "account_id": account });
        params[change] = to.into();
        let done = self.chat_command("chat.setAccount", params).await;
        self.load_chats();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: i64, sender: &str, minutes: i64) -> Value {
        // Noon, so that no time zone puts the messages on two days.
        let noon = Local.with_ymd_and_hms(2026, 3, 4, 12, 0, 0).unwrap();
        json!({
            "id": id, "sender_id": sender, "outgoing": false, "state": "ok",
            "date": noon.timestamp_millis() + minutes * 60_000, "notice": null,
        })
    }

    #[test]
    fn messages_close_together_are_one_turn() {
        let first = message(1, "ben", 0);
        assert!(begins_turn(None, &first));
        assert!(!begins_turn(Some(&first), &message(2, "ben", 4)));
        assert!(begins_turn(Some(&first), &message(2, "ben", 6)));
        assert!(begins_turn(Some(&first), &message(2, "cy", 1)));
        assert!(begins_turn(Some(&first), &message(2, "ben", 24 * 60)));
        let mut notice = message(1, "ben", 0);
        notice["notice"] = json!({ "kind": "joined" });
        assert!(begins_turn(Some(&notice), &message(2, "ben", 1)));
    }

    #[test]
    fn a_chat_is_read_up_to_what_was_delivered() {
        let mut sending = message(3, "me", 2);
        sending["state"] = json!("pending");
        let messages = [sending.clone(), message(2, "ben", 1), message(1, "ben", 0)];
        assert_eq!(newest_of(&messages), Some(2));
        assert_eq!(newest_of(&[sending]), None);
    }
}
