//! All the mail with someone picked in a smart folder that lists people, as one
//! conversation in a tab. Where the thread changes, a button names it and opens
//! it, to be answered there.

use super::fold::{self, Bodies};
use super::people::Person;
use super::reader::{Among, Drawn, MailThread, OnMessage, reveal_row};
use super::refresh::{Watch, looks_same};
use super::side::Side;
use super::thread_search::{ThreadSearch, search_field};
use super::views::{Folder, folders_of};
use super::{Target, Window, floating, label, reader, scrolled, str_of};
use crate::i18n::t;
use adw::prelude::*;
use chrono::{Local, NaiveDate, TimeZone};
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How many messages are read at a time, and how many the core gives at most.
const PAGE: usize = 20;
const MOST: usize = 200;
/// How near the oldest message, in pixels, the ones before it are read.
const NEAR_TOP: f64 = 400.0;

/// What a message is like in the list, as opposed to its text.
const STATE: [&str; 9] = [
    "unread",
    "unread_mails",
    "seen",
    "starred",
    "tags",
    "thread_id",
    "folder_id",
    "folder_role",
    "reactions",
];

pub struct PersonPane {
    w: Weak<Window>,
    person: Person,
    messages: Rc<RefCell<Vec<Value>>>,
    /// The accounts the conversation has mail in, read or not.
    accounts: RefCell<Vec<String>>,
    /// Where the messages before those here start, or empty.
    cursor: RefCell<String>,
    /// The latest reading, which any before it gives way to.
    asked: Cell<u64>,
    loading: Cell<bool>,
    loading_older: Cell<bool>,
    failed: Cell<bool>,
    /// Whether the latest reading was of older messages.
    asked_older: Cell<bool>,
    /// The folders its mail is from and what the smart folder takes in beyond
    /// personal mail, and whether they changed since it was read.
    listing: RefCell<(Vec<Folder>, Value)>,
    outdated: Cell<bool>,
    scroll: gtk::ScrolledWindow,
    bubbles: gtk::Box,
    older: gtk::Button,
    /// In place of the messages while there are none.
    instead: adw::Bin,
    bodies: Rc<Bodies>,
    search: Rc<ThreadSearch>,
    rows: RefCell<Vec<Drawn>>,
    /// The message at the top of the view and how far down it is, kept there
    /// as what is above it takes its height. Not known while the view moves.
    anchor: RefCell<Option<(String, f32)>>,
    moving: Cell<bool>,
    looking: Cell<bool>,
    queued: Cell<bool>,
    /// The accounts whose mail is watched, and what hears of it.
    watched: RefCell<BTreeSet<String>>,
    watches: RefCell<Vec<Watch>>,
}

impl PersonPane {
    /// The conversation with `person`, read from now on.
    pub fn open(w: &Rc<Window>, person: Person) -> gtk::Overlay {
        let bubbles = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let older = gtk::Button::builder()
            .halign(gtk::Align::Center)
            .visible(false)
            .build();
        let column = gtk::Box::new(gtk::Orientation::Vertical, 14);
        // Room at the top for what floats there.
        column.set_margin_top(floating::TOOLBAR_COVER + 14);
        column.append(&older);
        column.append(&bubbles);
        let end = gtk::Box::new(gtk::Orientation::Vertical, 0);
        end.set_height_request(6);
        column.append(&end);
        let room = reader::conversation_column(&column);
        room.add_css_class("under-toolbar");
        let scroll = scrolled(&room);
        let (bodies, root) = Bodies::new(&scroll, true);
        bodies.set_covers(floating::TOOLBAR_COVER, &gtk::Box::default());
        let search = ThreadSearch::new(&bodies);
        let instead = adw::Bin::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        root.add_overlay(&instead);
        let right = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        right.append(&search_field(&search));
        floating::toolbar(&root, &head(w, &person), &right);

        let pane = Rc::new(PersonPane {
            w: Rc::downgrade(w),
            person,
            messages: Rc::default(),
            accounts: RefCell::default(),
            cursor: RefCell::default(),
            asked: Cell::new(0),
            loading: Cell::new(false),
            loading_older: Cell::new(false),
            failed: Cell::new(false),
            asked_older: Cell::new(false),
            listing: RefCell::default(),
            outdated: Cell::new(false),
            scroll: scroll.clone(),
            bubbles,
            older: older.clone(),
            instead,
            bodies,
            search,
            rows: RefCell::default(),
            anchor: RefCell::default(),
            moving: Cell::new(false),
            looking: Cell::new(false),
            queued: Cell::new(false),
            watched: RefCell::default(),
            watches: RefCell::default(),
        });
        let on = |run: fn(&Rc<PersonPane>)| {
            let pane = Rc::downgrade(&pane);
            move || {
                if let Some(pane) = pane.upgrade() {
                    run(&pane);
                }
            }
        };
        let press = on(PersonPane::go_on);
        older.connect_clicked(move |_| press());
        let position = scroll.vadjustment();
        let moved = on(PersonPane::moved);
        position.connect_value_changed(move |_| moved());
        let grown = on(PersonPane::grown);
        position.connect_upper_notify(move |_| grown());
        // A page may not fill the view, and then there is nothing to scroll.
        let look = on(PersonPane::look);
        position.connect_changed(move |_| look());
        let look = on(PersonPane::look);
        scroll.connect_map(move |_| look());

        let changed: Watch = Rc::new(on(PersonPane::read_soon));
        let drawn_by: Watch = Rc::new(on(PersonPane::draw));
        let regrouped: Watch = Rc::new(on(PersonPane::regrouped));
        w.watch_keys(&changed);
        w.layout_watches.add(&drawn_by);
        w.people.panes.add(&regrouped);
        pane.watches.replace(vec![changed, drawn_by, regrouped]);
        pane.watch_folders();
        pane.read();
        // Lives as long as its view, which it only holds parts of.
        let held = RefCell::new(Some(pane));
        root.connect_destroy(move |_| drop(held.take()));
        root
    }

    /// The smart folder was edited. What was read of other folders or other
    /// mail than it has now doesn't stay, nor does a page on its way.
    fn regrouped(self: &Rc<Self>) {
        if self.watch_folders() {
            self.outdated.set(true);
            self.asked.set(self.asked.get() + 1);
        }
        self.read_soon();
    }

    /// Hear of mail in the accounts the smart folder has folders of. Says
    /// whether those, or the mail it takes in, are others than before.
    fn watch_folders(&self) -> bool {
        let Some(w) = self.w.upgrade() else {
            return false;
        };
        let watches = self.watches.borrow();
        let (Some(watch), Some(view)) = (watches.first(), w.view_of(&self.person.view)) else {
            return false;
        };
        let folders = folders_of(&view);
        for (account, _) in &folders {
            if self.watched.borrow_mut().insert(account.clone()) {
                w.watch_mail(account, watch);
            }
        }
        let listing = (folders, view["include"].clone());
        let before = self.listing.replace(listing);
        before != *self.listing.borrow()
    }

    /// Read it again: changes come in bursts.
    fn read_soon(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let pane = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(pane) = pane.upgrade() {
                pane.queued.set(false);
                pane.read();
            }
        });
    }

    /// What the button at the top does.
    fn go_on(self: &Rc<Self>) {
        let newest_failed = self.failed.get() && !self.asked_older.get();
        if newest_failed || self.cursor.borrow().is_empty() {
            self.read();
        } else {
            self.read_older();
        }
    }

    /// Read the newest messages, or again those that are here.
    fn read(self: &Rc<Self>) {
        let shown = self.messages.borrow().len();
        self.loading.set(true);
        // A page on its way belongs before messages that are being replaced.
        self.loading_older.set(false);
        self.ask(shown.max(PAGE), None);
    }

    fn read_older(self: &Rc<Self>) {
        let cursor = self.cursor.borrow().clone();
        if cursor.is_empty() || self.loading.get() || self.loading_older.replace(true) {
            return;
        }
        self.ask(PAGE, Some(cursor));
    }

    fn ask(self: &Rc<Self>, limit: usize, before: Option<String>) {
        let Some(w) = self.w.upgrade() else { return };
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        self.asked_older.set(before.is_some());
        self.show_state();
        let (is_older, params) = (before.is_some(), self.person.params());
        let (core, pane) = (w.core.clone(), Rc::downgrade(self));
        let since = w.board.marks.now();
        glib::spawn_future_local(async move {
            let mut before = before;
            // All that is shown is read again, however far back that is with
            // what came since: any of it may have been deleted.
            let oldest = match (is_older, pane.upgrade()) {
                (false, Some(pane)) => pane.messages.borrow().first().cloned(),
                _ => None,
            };
            let mut whole: Option<Value> = None;
            let (pane, result) = loop {
                let had = whole.as_ref().map_or(0, count_of);
                let mut params = params.clone();
                params["limit"] = json!(limit.saturating_sub(had).clamp(PAGE, MOST));
                if let Some(before) = &before {
                    params["before_cursor"] = json!(before);
                }
                let result = core.call("mail.personMessages", params).await;
                let Some(pane) = pane.upgrade().filter(|pane| pane.asked.get() == asked) else {
                    return;
                };
                let page = match result {
                    Ok(page) => page,
                    Err(err) => break (pane, Err(err)),
                };
                let read = count_of(&page);
                let page = match whole.take() {
                    Some(newer) => joined(newer, page),
                    None => page,
                };
                let next = str_of(&page, "next_cursor");
                let enough = count_of(&page) >= limit
                    && oldest
                        .as_ref()
                        .is_none_or(|oldest| goes_back_to(&page, oldest));
                if next.is_empty() || read == 0 || enough {
                    break (pane, Ok(page));
                }
                before = Some(next);
                whole = Some(page);
            };
            pane.loading.set(false);
            pane.loading_older.set(false);
            pane.failed.set(result.is_err());
            match result {
                Ok(page) => pane.take(&page, is_older, since),
                Err(err) => eprintln!("meron-gnome: mail.personMessages: {err}"),
            }
            pane.show_state();
            pane.look();
        });
    }

    /// Show a page that was read: the newest one, or the one before what is
    /// here.
    fn take(self: &Rc<Self>, page: &Value, is_older: bool, since: u64) {
        let mut read = page["messages"].as_array().cloned().unwrap_or_default();
        let next = str_of(page, "next_cursor");
        let accounts: Vec<String> = page["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|account| account.as_str().map(str::to_string))
            .collect();
        let shown = self.messages.borrow().clone();
        let mut stay = shown.clone();
        if let Some(w) = self.w.upgrade() {
            w.board.marks.drop_removed(&mut read, since);
            w.board.marks.drop_removed(&mut stay, since);
        }
        let (now, cursor) = if is_older {
            (with_older(&stay, read), next)
        } else if self.outdated.take() {
            read_afresh(&stay, read, next)
        } else {
            reread(&stay, &self.cursor.borrow(), read, next)
        };
        let differs = now.len() != shown.len()
            || now
                .iter()
                .zip(&shown)
                .any(|(new, old)| !looks_same(new, old))
            || (accounts.len() > 1) != (self.accounts.borrow().len() > 1);
        self.messages.replace(now);
        self.cursor.replace(cursor);
        self.accounts.replace(accounts);
        if differs {
            self.draw();
        }
    }

    fn show_state(self: &Rc<Self>) {
        let empty = self.messages.borrow().is_empty();
        let busy = self.loading.get() || self.loading_older.get();
        let failed = self.failed.get();
        self.older.set_visible(
            !empty && (failed || self.loading_older.get() || !self.cursor.borrow().is_empty()),
        );
        self.older.set_sensitive(!busy);
        self.older.set_label(if self.loading_older.get() {
            t("common.loading")
        } else if failed {
            t("chat.retry")
        } else {
            t("threads.actions.loadMore")
        });
        self.instead.set_visible(empty);
        if !empty {
            self.instead.set_child(None::<&gtk::Widget>);
            return;
        }
        if busy {
            let spinner = adw::Spinner::new();
            spinner.set_size_request(32, 32);
            self.instead.set_child(Some(&spinner));
            return;
        }
        let says = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let text = if failed {
            t("chat.threadLoadFailed")
        } else {
            t("people.empty")
        };
        says.append(&label(text, &["dim-label"]));
        if failed {
            let again = gtk::Button::builder()
                .label(t("chat.retry"))
                .halign(gtk::Align::Center)
                .build();
            let pane = Rc::downgrade(self);
            again.connect_clicked(move |_| {
                if let Some(pane) = pane.upgrade() {
                    pane.read();
                }
            });
            says.append(&again);
        }
        self.instead.set_child(Some(&says));
    }

    fn draw(self: &Rc<Self>) {
        let Some(w) = self.w.upgrade() else { return };
        let place = self.bodies.place(&self.rows.borrow());
        while let Some(child) = self.bubbles.first_child() {
            self.bubbles.remove(&child);
        }
        self.search.clear();
        self.rows.borrow_mut().clear();
        let messages = self.messages.borrow().clone();
        let several = self.accounts.borrow().len() > 1;
        let mut day: Option<NaiveDate> = None;
        let mut above: Option<&Value> = None;
        for message in &messages {
            let date = message["date"].as_i64().unwrap_or(0);
            let when = Local.timestamp_opt(date, 0).single();
            let this_day = when.map(|when| when.date_naive());
            if let Some(this_day) = this_day.filter(|this_day| Some(*this_day) != day) {
                let separator = label(
                    &super::i18n::date(this_day, "%A, %-d %B %Y"),
                    &["caption-heading", "dim-label", "day-separator"],
                );
                separator.set_xalign(0.5);
                self.bubbles.append(&separator);
            }
            day = this_day;
            if above.is_none_or(|above| !of_one_thread(above, message)) {
                self.bubbles.append(&thread_button(&w, message, several));
            }
            above = Some(message);
            let formatted = w.shows_formatting(&str_of(message, "account_id"));
            let among = self.among(message);
            let row = w.bubble(message, formatted, &self.bodies, &self.search, among);
            if w.prefs.stacks() {
                self.bubbles.append(&row);
            } else {
                let own = message["outgoing"] == true;
                self.bubbles.append(&Side::new(&row, own));
            }
            let id = str_of(message, "id");
            self.rows.borrow_mut().push((id, row.downgrade()));
        }
        self.bodies.drawn(&self.rows.borrow());
        // Searched again, in what is drawn now.
        self.search.run();
        self.anchor.replace(place);
        self.keep_anchor();
    }

    /// What the menu of a message says and does here.
    fn among(self: &Rc<Self>, message: &Value) -> Among {
        let read: OnMessage = {
            let (w, person) = (self.w.clone(), self.person.clone());
            Rc::new(move |message| {
                if let Some(w) = w.upgrade() {
                    w.mark_person_read(&person, Some(message));
                }
            })
        };
        let open: Rc<dyn Fn()> = {
            let (w, message) = (self.w.clone(), message.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    open_thread_of(&w, &message);
                }
            })
        };
        let pane = Rc::downgrade(self);
        let reveal = Rc::new(move |id: &str, shown: bool| {
            if let Some(pane) = pane.upgrade() {
                let rows = pane.rows.borrow().clone();
                reveal_row(&rows, id, shown);
            }
        });
        Among {
            ids: MailThread::parse(&str_of(message, "thread_id")),
            messages: Rc::downgrade(&self.messages),
            edit: None,
            read: Some(read),
            open: Some(open),
            reveal: Some(reveal),
            alone: false,
        }
    }

    /// The view shows another part: what is at its top is known once that is
    /// laid out.
    fn moved(self: &Rc<Self>) {
        self.look();
        if self.moving.replace(true) {
            return;
        }
        let pane = Rc::downgrade(self);
        fold::after_layout(&self.scroll, move || {
            if let Some(pane) = pane.upgrade() {
                pane.moving.set(false);
                let place = pane.bodies.place(&pane.rows.borrow());
                pane.anchor.replace(place);
            }
        });
    }

    /// Something took more height, or less: pages of older messages do once
    /// they have loaded.
    fn grown(self: &Rc<Self>) {
        if !self.moving.get() {
            self.keep_anchor();
        }
    }

    fn keep_anchor(&self) {
        let anchor = self.anchor.borrow().clone();
        let Some((id, y)) = anchor else { return };
        let rows = self.rows.borrow();
        let row = rows.iter().find(|(of, _)| *of == id);
        if let Some(row) = row.and_then(|(_, row)| row.upgrade()) {
            self.bodies.keep_place(&row, y);
        }
    }

    /// See whether the oldest message is near, once all have their places.
    fn look(self: &Rc<Self>) {
        if self.looking.replace(true) {
            return;
        }
        let pane = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(100), move || {
            let Some(pane) = pane.upgrade() else { return };
            pane.looking.set(false);
            let at = pane.scroll.vadjustment();
            let near = at.page_size() > 0.0 && at.value() < NEAR_TOP;
            if near && pane.scroll.is_mapped() && !pane.failed.get() {
                pane.read_older();
            }
        });
    }
}

/// Who it is, floating over the conversation, with the button that closes it.
fn head(w: &Rc<Window>, person: &Person) -> gtk::Box {
    let avatar = crate::avatar::new(28, Some(person.title()), true);
    w.picture(&avatar, &person.addr);
    avatar.set_margin_start(3);
    let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
    names.set_valign(gtk::Align::Center);
    names.set_margin_end(14);
    names.append(&label(person.title(), &["heading"]));
    let account = person.account.as_deref().and_then(|id| w.account(id));
    let mut below = Vec::new();
    if !person.name.is_empty() {
        below.push(person.addr.clone());
    }
    below.extend(account.map(|account| crate::account_name(&account)));
    if !below.is_empty() {
        names.append(&label(&below.join(" · "), &["caption", "dim-label"]));
    }
    let who = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    who.add_css_class("chat-who");
    who.append(&w.close_button());
    who.append(&avatar);
    who.append(&names);
    who
}

/// Whether two messages are of one thread, whichever folders they are in.
fn of_one_thread(one: &Value, other: &Value) -> bool {
    let (one, other) = (str_of(one, "thread_id"), str_of(other, "thread_id"));
    match (MailThread::parse(&one), MailThread::parse(&other)) {
        (Some(one), Some(other)) => one.is_same(&other),
        _ => one == other,
    }
}

/// Names the thread that goes on with `message`, and opens it; with its account
/// where the conversation has mail in `several`.
fn thread_button(w: &Rc<Window>, message: &Value, several: bool) -> gtk::Button {
    let subject = super::boards::one_line(&str_of(message, "subject"));
    let subject = if subject.is_empty() {
        t("threads.noSubject").to_string()
    } else {
        subject
    };
    let account = w
        .account(&str_of(message, "account_id"))
        .filter(|_| several);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    match &account {
        Some(account) => content.append(&w.account_avatar(account, 16)),
        None => {
            let icon = gtk::Image::from_icon_name("user-available-symbolic");
            icon.set_pixel_size(12);
            content.append(&icon);
        }
    }
    let name = label(&subject, &["caption"]);
    name.set_max_width_chars(48);
    content.append(&name);
    let mut tooltip = vec![subject];
    tooltip.extend(account.map(|account| crate::account_name(&account)));
    tooltip.push(t("people.openThread").to_string());
    let button = gtk::Button::builder()
        .child(&content)
        .tooltip_text(tooltip.join("\n"))
        .halign(if message["outgoing"] == true {
            gtk::Align::End
        } else {
            gtk::Align::Start
        })
        .css_classes(["person-thread"])
        .build();
    let (w, message) = (Rc::downgrade(w), message.clone());
    button.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            open_thread_of(&w, &message);
        }
    });
    button
}

fn open_thread_of(w: &Rc<Window>, message: &Value) {
    let thread = json!({
        "thread_id": message["thread_id"],
        "account_id": message["account_id"],
        "subject": message["subject"],
    });
    w.clone().open_thread(thread, Target::NewTab);
}

/// Whether a page has `message`, or starts before where it was.
fn goes_back_to(page: &Value, message: &Value) -> bool {
    let read = page["messages"].as_array().into_iter().flatten();
    let date = |message: &Value| message["date"].as_i64().unwrap_or(0);
    let mut read = read.peekable();
    let before = read.peek().is_some_and(|first| date(first) < date(message));
    before || read.any(|one| one["id"] == message["id"])
}

fn count_of(page: &Value) -> usize {
    page["messages"].as_array().map_or(0, Vec::len)
}

/// The page `newer` with the one before it, as one.
fn joined(mut newer: Value, mut older: Value) -> Value {
    let read = older["messages"].as_array_mut().map(std::mem::take);
    let shown = newer["messages"].as_array().cloned().unwrap_or_default();
    newer["messages"] = json!(with_older(&shown, read.unwrap_or_default()));
    newer["next_cursor"] = older["next_cursor"].take();
    newer
}

/// `shown` with the messages `read` before it.
fn with_older(shown: &[Value], read: Vec<Value>) -> Vec<Value> {
    let known: HashSet<String> = shown.iter().map(|one| str_of(one, "id")).collect();
    let older = read.into_iter();
    older
        .filter(|one| !known.contains(&str_of(one, "id")))
        .chain(shown.iter().cloned())
        .collect()
}

/// What there is of a conversation showing `shown`, whose older messages start
/// at `cursor`, once its newest were `read` again, with others before them at
/// `next`; and where older ones start now.
fn reread(shown: &[Value], cursor: &str, read: Vec<Value>, next: String) -> (Vec<Value>, String) {
    let id = |message: &Value| str_of(message, "id");
    let date = |message: &Value| message["date"].as_i64().unwrap_or(0);
    // Only so many are read again: older ones stay as they are.
    let mut now: Vec<Value> = match read.first().filter(|_| !next.is_empty()) {
        // By its place, as several can be of one second; by date if it is new.
        Some(first) => match shown.iter().position(|one| id(one) == id(first)) {
            Some(at) => shown[..at].to_vec(),
            None => {
                let before = shown.iter().filter(|one| date(one) < date(first));
                before.cloned().collect()
            }
        },
        None => Vec::new(),
    };
    let cursor = if now.is_empty() {
        next
    } else {
        cursor.to_string()
    };
    // One that changed places since is in what was read.
    let read_ids: HashSet<String> = read.iter().map(id).collect();
    now.retain(|one| !read_ids.contains(&id(one)));
    now.extend(read.into_iter().map(|message| {
        let old = shown.iter().find(|old| id(old) == id(&message));
        match old {
            // Never back to a message without its text.
            Some(old) if message["body_missing"] == true && old["body_missing"] != true => {
                in_state_of(old.clone(), &message)
            }
            _ => message,
        }
    }));
    (now, cursor)
}

/// Only what was read, with the texts that `shown` has of it.
fn read_afresh(shown: &[Value], read: Vec<Value>, next: String) -> (Vec<Value>, String) {
    let ids: HashSet<String> = read.iter().map(|one| str_of(one, "id")).collect();
    let kept = shown.iter().filter(|one| ids.contains(&str_of(one, "id")));
    let kept: Vec<Value> = kept.cloned().collect();
    reread(&kept, &next, read, next.clone())
}

/// `message` with what `other` says of its state.
fn in_state_of(mut message: Value, other: &Value) -> Value {
    if let Some(fields) = message.as_object_mut() {
        for key in STATE {
            match other.get(key) {
                Some(value) => fields.insert(key.to_string(), value.clone()),
                None => fields.remove(key),
            };
        }
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, date: i64) -> Value {
        json!({ "id": id, "date": date, "body": id })
    }

    fn ids(messages: &[Value]) -> Vec<String> {
        messages.iter().map(|one| str_of(one, "id")).collect()
    }

    #[test]
    fn older_messages_stay_as_the_newest_are_read_again() {
        let shown = [message("1", 1), message("2", 5), message("3", 5)];
        // From the same second on, by place.
        let read = vec![message("3", 5), message("4", 9)];
        let (now, cursor) = reread(&shown, "old", read, "new".into());
        assert_eq!(ids(&now), ["1", "2", "3", "4"]);
        assert_eq!(cursor, "old");
        // One not known starts it.
        let read = vec![message("n", 4), message("3", 5)];
        let (now, _) = reread(&shown, "old", read, "new".into());
        assert_eq!(ids(&now), ["1", "n", "3"]);
        // All there is: what isn't in it is gone.
        let (now, cursor) = reread(&shown, "old", vec![message("2", 5)], String::new());
        assert_eq!(ids(&now), ["2"]);
        assert_eq!(cursor, "");
        let (now, cursor) = reread(&[], "", vec![message("2", 5)], "new".into());
        assert_eq!(ids(&now), ["2"]);
        assert_eq!(cursor, "new");
        assert!(
            reread(&shown, "old", Vec::new(), String::new())
                .0
                .is_empty()
        );
    }

    #[test]
    fn older_messages_go_once_the_folders_are_others() {
        let shown = [message("1", 1), message("2", 5), message("3", 7)];
        let mut bare = message("2", 5);
        bare["body_missing"] = json!(true);
        let read = vec![message("n", 4), bare, message("4", 9)];
        let (now, cursor) = read_afresh(&shown, read, "new".into());
        assert_eq!(ids(&now), ["n", "2", "4"]);
        assert!(now[1].get("body_missing").is_none());
        assert_eq!(cursor, "new");
        // Also if the first that was read is one that was here.
        let read = vec![message("2", 5), message("3", 7)];
        let (now, cursor) = read_afresh(&shown, read, "new".into());
        assert_eq!(ids(&now), ["2", "3"]);
        assert_eq!(cursor, "new");
    }

    #[test]
    fn pages_join_as_one() {
        let newer = json!({
            "messages": [message("3", 5), message("4", 9)],
            "accounts": ["a", "b"],
            "next_cursor": "3",
        });
        let older = json!({
            "messages": [message("1", 1), message("3", 5)],
            "accounts": ["a", "b"],
            "next_cursor": null,
        });
        let page = joined(newer, older);
        assert_eq!(ids(page["messages"].as_array().unwrap()), ["1", "3", "4"]);
        assert_eq!(count_of(&page), 3);
        assert_eq!(str_of(&page, "next_cursor"), "");
        assert_eq!(page["accounts"], json!(["a", "b"]));
    }

    #[test]
    fn a_page_goes_back_to_what_was_shown() {
        let page = json!({ "messages": [message("2", 5), message("3", 9)] });
        assert!(goes_back_to(&page, &message("2", 5)));
        // It is gone, and what was before it is here.
        assert!(goes_back_to(&page, &message("x", 7)));
        // Of the same second, it may be further back.
        assert!(!goes_back_to(&page, &message("1", 5)));
        assert!(!goes_back_to(&page, &message("1", 1)));
    }

    #[test]
    fn a_message_never_loses_its_text() {
        let mut shown = message("1", 1);
        shown["unread"] = json!(true);
        let read = json!({ "id": "1", "date": 1, "body_missing": true, "starred": true });
        let (now, _) = reread(&[shown], "", vec![read], String::new());
        assert_eq!(now[0]["body"], "1");
        assert_eq!(now[0]["starred"], true);
        assert!(now[0].get("unread").is_none());
        assert!(now[0].get("body_missing").is_none());
    }

    #[test]
    fn an_older_page_goes_above_once() {
        let shown = [message("2", 2), message("3", 3)];
        let now = with_older(&shown, vec![message("1", 1), message("2", 2)]);
        assert_eq!(ids(&now), ["1", "2", "3"]);
    }

    #[test]
    fn a_thread_is_the_same_in_every_folder() {
        let same = |one: &str, other: &str| {
            of_one_thread(&json!({ "thread_id": one }), &json!({ "thread_id": other }))
        };
        assert!(same("a#INBOX#t.YQ", "a#Sent#t.YQ"));
        assert!(!same("a#INBOX#t.YQ", "a#INBOX#t.Yg"));
        assert!(!same("a#INBOX#t.YQ", "b#INBOX#t.YQ"));
        // A UID is one message, in its folder.
        assert!(same("a#INBOX#42", "a#INBOX#42"));
        assert!(!same("a#INBOX#42", "a#Sent#42"));
    }
}
