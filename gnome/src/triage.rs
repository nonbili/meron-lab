//! Working through a list of conversations: what a right click on one offers,
//! picking several to act on together, and taking conversations away with a
//! way back.

use super::chat_sources::is_chat;
use super::reader::{MailThread, Place};
use super::{Target, Window, ask, folders, is_feed_thread, label, str_of, thread_name};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// How long a way back is offered, in seconds.
pub const UNDO_SECONDS: u32 = 8;
/// On a row whose conversation is picked.
const PICKED: &str = "picked";

/// The conversations picked to act on together, all in one list, and the bar
/// that acts on them.
pub struct Picks {
    list: glib::WeakRef<gtk::ListBox>,
    picked: RefCell<BTreeMap<String, Value>>,
    /// The one picked last: Shift picks from it.
    anchor: RefCell<String>,
    /// While what was asked is being done to them.
    running: Cell<bool>,
    pub bar: gtk::ActionBar,
    /// The way back offered last.
    undo: glib::WeakRef<adw::Toast>,
    count: gtk::Label,
    read: gtk::Button,
    star: gtk::Button,
    archive: gtk::Button,
    delete: gtk::Button,
    place: gtk::MenuButton,
    more: gtk::Box,
    close: gtk::Button,
}

impl Default for Picks {
    fn default() -> Self {
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .build()
        };
        let bar = gtk::ActionBar::new();
        bar.set_revealed(false);
        let count = label("", &["heading"]);
        let more = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let picks = Picks {
            list: glib::WeakRef::new(),
            picked: RefCell::default(),
            anchor: RefCell::default(),
            running: Cell::default(),
            undo: glib::WeakRef::new(),
            count,
            read: button("mail-read-symbolic", "Mark as Read"),
            star: button("non-starred-symbolic", "Star"),
            archive: button("folder-symbolic", "Archive"),
            delete: button("user-trash-symbolic", "Delete"),
            place: gtk::MenuButton::builder()
                .icon_name("go-jump-symbolic")
                .tooltip_text("Move or Copy to Folder")
                .direction(gtk::ArrowType::Up)
                .build(),
            more,
            close: button("window-close-symbolic", "Clear Selection"),
            bar,
        };
        picks.bar.pack_start(&picks.close);
        picks.bar.pack_start(&picks.count);
        picks.bar.pack_end(&picks.more);
        picks.bar.pack_end(&picks.delete);
        picks.bar.pack_end(&picks.place);
        picks.bar.pack_end(&picks.archive);
        picks.bar.pack_end(&picks.star);
        picks.bar.pack_end(&picks.read);
        picks
    }
}

/// Something done to each conversation picked.
#[derive(Clone)]
enum Deed {
    Read(bool),
    Star(bool),
    /// Whether its new mail stays quiet.
    Mute(bool),
    Archive,
    Delete,
    Place(Destination),
}

/// The folder a conversation goes to.
#[derive(Clone, Debug)]
pub struct Destination {
    pub account: String,
    pub folder: String,
    /// As people read it.
    pub path: String,
    /// Whether it stays where it is as well.
    pub copy: bool,
}

impl Destination {
    pub fn params(&self, thread_id: &str) -> Value {
        json!({
            "thread_id": thread_id,
            "target_folder_id": self.folder,
            "target_account_id": self.account,
        })
    }
}

impl Deed {
    /// What asks the core for it.
    fn call(&self, thread: &Value) -> (&'static str, Value) {
        let id = str_of(thread, "thread_id");
        match self {
            Deed::Read(seen) => ("mail.markRead", json!({ "thread_id": id, "seen": seen })),
            Deed::Star(starred) => (
                "mail.markStarred",
                json!({ "thread_id": id, "starred": starred }),
            ),
            Deed::Mute(muted) => ("mail.setMuted", json!({ "thread_id": id, "muted": muted })),
            Deed::Archive => ("mail.archive", json!({ "thread_id": id })),
            Deed::Delete => ("mail.delete", json!({ "thread_id": id })),
            Deed::Place(to) if to.copy => ("mail.copy", to.params(&id)),
            Deed::Place(to) => ("mail.move", to.params(&id)),
        }
    }

    fn takes_away(&self) -> bool {
        match self {
            Deed::Read(_) | Deed::Star(_) | Deed::Mute(_) => false,
            Deed::Archive | Deed::Delete => true,
            Deed::Place(to) => !to.copy,
        }
    }

    /// Whether it can be done to `thread`.
    fn suits(&self, thread: &Value) -> bool {
        match self {
            Deed::Read(_) => true,
            Deed::Star(_) => thread["all_feeds"] != true,
            // Local folders get no new mail, and a feed is muted with its
            // account.
            Deed::Mute(_) => {
                !is_feed_thread(thread)
                    && MailThread::parse(&str_of(thread, "thread_id"))
                        .is_some_and(|ids| ids.account != "local")
            }
            Deed::Archive => Place::in_list(thread).is_some_and(|place| place.archivable),
            Deed::Delete => Place::in_list(thread).is_some(),
            // Where it is already there is nothing to do.
            Deed::Place(to) => MailThread::parse(&str_of(thread, "thread_id")).is_some_and(|ids| {
                !is_feed_thread(thread)
                    && (ids.account != to.account
                        || !super::folder_actions::same_folder(&ids.folder, &to.folder))
            }),
        }
    }

    fn done(&self, count: usize) -> String {
        let many = conversations(count);
        match self {
            Deed::Read(true) => format!("{many} marked as read"),
            Deed::Read(false) => format!("{many} marked as unread"),
            Deed::Star(true) => format!("{many} starred"),
            Deed::Star(false) => format!("{many} unstarred"),
            Deed::Mute(true) => format!("{many} muted"),
            Deed::Mute(false) => format!("{many} unmuted"),
            Deed::Archive => format!("{many} archived"),
            Deed::Delete => format!("{many} deleted"),
            Deed::Place(to) if to.copy => format!("{many} copied to {}", to.path),
            Deed::Place(to) => format!("{many} moved to {}", to.path),
        }
    }
}

fn conversations(count: usize) -> String {
    match count {
        1 => "1 conversation".to_string(),
        n => format!("{n} conversations"),
    }
}

/// Why nothing came of what the core was asked, when it found nothing to do.
fn nothing_done(result: &Value) -> Option<&'static str> {
    if result["already_archived"] == true {
        return Some("it is archived already");
    }
    // A move of Local Folders counts what it copied too, which is none.
    let counts: Vec<i64> = ["moved", "copied", "deleted"]
        .iter()
        .filter_map(|key| result[key].as_i64())
        .collect();
    (!counts.is_empty() && counts.iter().all(|n| *n <= 0)).then_some("its messages weren't found")
}

/// What puts the mail `result` tells was moved back where it was: exactly the
/// copies the move made, as the folder may hold others of the conversation.
/// None where the core can't tell them apart, or it was for good.
fn way_back(ids: &MailThread, result: &Value) -> Option<Value> {
    let change = &result["change"];
    let from = change["source_folder"].as_str()?;
    let to = change["target_folder"].as_str()?;
    if result["permanent"] == true || change["account_id"].as_str() != Some(&ids.account) {
        return None;
    }
    let copies: Vec<String> = result["target_uids"]
        .as_array()?
        .iter()
        .filter_map(|uid| Some(uid.as_u64()?.to_string()))
        .collect();
    (!copies.is_empty()).then(|| {
        json!({
            "thread_id": ids.in_folder(to).thread_id(),
            "target_folder_id": from,
            "message_ids": copies,
        })
    })
}

/// The place in `threads` to go to once `id` leaves: the next one, or the one
/// before where it is last. One conversation can be listed more than once.
fn next_to(threads: &[Value], id: &str) -> Option<usize> {
    let is_it = |at: &usize| str_of(&threads[*at], "thread_id") == id;
    let at = (0..threads.len()).find(is_it)?;
    (at + 1..threads.len())
        .find(|at| !is_it(at))
        .or_else(|| (0..at).rev().find(|at| !is_it(at)))
}

/// The conversations from the one picked last to `to`, either way round.
fn range(threads: &[Value], anchor: &str, to: usize) -> Vec<Value> {
    let from = threads
        .iter()
        .position(|thread| str_of(thread, "thread_id") == anchor)
        .unwrap_or(to);
    threads[from.min(to)..=from.max(to)].to_vec()
}

impl Window {
    /// The bar's buttons, and Esc.
    pub fn wire_picks(self: &Rc<Self>) {
        let on = |button: &gtk::Button, run: fn(&Rc<Window>)| {
            let w = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            });
        };
        let picks = &self.picks;
        on(&picks.close, |w| w.clear_picks());
        on(&picks.read, |w| w.do_to_picks(Deed::Read(w.any_unread())));
        on(&picks.star, |w| {
            w.do_to_picks(Deed::Star(w.any_unstarred()))
        });
        on(&picks.archive, |w| w.do_to_picks(Deed::Archive));
        on(&picks.delete, |w| w.do_to_picks(Deed::Delete));
        let w = Rc::downgrade(self);
        picks.place.set_create_popup_func(move |button| {
            let Some(w) = w.upgrade() else { return };
            let picked = w.picks.picked.borrow();
            let mut accounts: Vec<String> = picked
                .values()
                .map(|thread| str_of(thread, "account_id"))
                .collect();
            accounts.dedup();
            let account = accounts.first().cloned().unwrap_or_default();
            drop(picked);
            let weak = Rc::downgrade(&w);
            let picker = w.folder_picker(&account, None, move |to| {
                if let Some(w) = weak.upgrade() {
                    w.do_to_picks(Deed::Place(to));
                }
            });
            button.set_popover(Some(&picker));
        });
        let choice = |text, run: fn(&Rc<Window>)| -> ask::Choice<'static> {
            let w = Rc::downgrade(self);
            let run = move || {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            };
            (text, Rc::new(run))
        };
        let mut choices = vec![
            choice("Select All", |w| w.pick_all()),
            choice("Mark as Unread", |w| w.do_to_picks(Deed::Read(false))),
            choice("Unstar", |w| w.do_to_picks(Deed::Star(false))),
        ];
        if self.core.offers("messages.saveRaw") {
            choices.push(choice("Save as Files…", |w| w.save_picks()));
        }
        let more = ask::menu("view-more-symbolic", "More Actions", choices);
        picks.more.append(&more);
    }

    /// The conversations `list` shows: the mail list's, or a column's.
    fn threads_in(&self, list: &gtk::ListBox) -> Vec<Value> {
        if *list == self.thread_list {
            return self.threads.borrow().clone();
        }
        self.board_threads(list).unwrap_or_default()
    }

    /// Clicks that pick, and the menu of a right click, in a list of
    /// conversations.
    pub fn wire_triage(self: &Rc<Self>, list: &gtk::ListBox) {
        // Before the row takes the click as a pick to open.
        let click = gtk::GestureClick::builder()
            .button(1)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let w = Rc::downgrade(self);
        let rows = list.downgrade();
        click.connect_pressed(move |click, _, _, y| {
            let (Some(w), Some(list)) = (w.upgrade(), rows.upgrade()) else {
                return;
            };
            let held = click.current_event_state();
            let shift = held.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = held.contains(gdk::ModifierType::CONTROL_MASK);
            let picking = w.picking_in(&list);
            if !picking && !shift && !ctrl {
                // A click elsewhere leaves off picking.
                w.clear_picks();
                return;
            }
            let Some(at) = list.row_at_y(y as i32).map(|row| row.index() as usize) else {
                return;
            };
            let threads = w.threads_in(&list);
            let Some(thread) = threads.get(at) else {
                return;
            };
            click.set_state(gtk::EventSequenceState::Claimed);
            if shift {
                w.pick_to(&list, at);
            } else if ctrl && !picking {
                w.clone().open_thread(thread.clone(), Target::NewTab);
            } else {
                w.toggle_pick(&list, thread);
            }
        });
        list.add_controller(click);

        let click = gtk::GestureClick::builder().button(3).build();
        let w = Rc::downgrade(self);
        let rows = list.downgrade();
        click.connect_pressed(move |click, _, x, y| {
            let (Some(w), Some(list)) = (w.upgrade(), rows.upgrade()) else {
                return;
            };
            if let Some(row) = list.row_at_y(y as i32) {
                click.set_state(gtk::EventSequenceState::Claimed);
                w.offer(&list, row.index() as usize, x, y);
            }
        });
        list.add_controller(click);
    }

    /// The menu of the conversation the keyboard is on. Whether it is on one.
    pub fn offer_focused(self: &Rc<Self>) -> bool {
        let row =
            gtk::prelude::GtkWindowExt::focus(&self.window).and_then(|focus| match focus
                .downcast::<gtk::ListBoxRow>(
            ) {
                Ok(row) => Some(row),
                Err(other) => other
                    .ancestor(gtk::ListBoxRow::static_type())
                    .and_downcast(),
            });
        let Some(row) = row else { return false };
        let Some(list) = row.parent().and_downcast::<gtk::ListBox>() else {
            return false;
        };
        let at = row.index() as usize;
        if self.threads_in(&list).len() <= at {
            return false;
        }
        let middle = gtk::graphene::Point::new(row.width() as f32 / 2.0, row.height() as f32 / 2.0);
        let Some(point) = row.compute_point(&list, &middle) else {
            return false;
        };
        self.offer(&list, at, point.x().into(), point.y().into());
        true
    }

    fn picking_in(&self, list: &gtk::ListBox) -> bool {
        self.picks.list.upgrade().as_ref() == Some(list) && !self.picks.picked.borrow().is_empty()
    }

    pub fn is_picking(&self) -> bool {
        !self.picks.picked.borrow().is_empty()
    }

    pub fn clear_picks(&self) {
        if self.is_picking() && !self.picks.running.get() {
            self.picks.picked.borrow_mut().clear();
            self.show_picks();
        }
    }

    fn toggle_pick(&self, list: &gtk::ListBox, thread: &Value) {
        if self.picks.running.get() || is_chat(thread) {
            return;
        }
        if !self.picking_in(list) {
            self.clear_picks();
            self.picks.list.set(Some(list));
        }
        let id = str_of(thread, "thread_id");
        let mut picked = self.picks.picked.borrow_mut();
        if picked.remove(&id).is_none() {
            picked.insert(id.clone(), thread.clone());
        }
        drop(picked);
        focus_on(list, &self.threads_in(list), &id);
        self.picks.anchor.replace(id);
        self.show_picks();
    }

    /// Pick all from the one picked last to the one at `at`.
    fn pick_to(&self, list: &gtk::ListBox, at: usize) {
        if self.picks.running.get() {
            return;
        }
        let threads = self.threads_in(list);
        if is_chat(&threads[at]) {
            return;
        }
        let anchor = if self.picking_in(list) {
            self.picks.anchor.borrow().clone()
        } else {
            // From the conversation shown, where it is in this list.
            self.clear_picks();
            self.picks.list.set(Some(list));
            let row = list.selected_row();
            row.and_then(|row| threads.get(row.index() as usize))
                .map(|thread| str_of(thread, "thread_id"))
                .unwrap_or_default()
        };
        let all = range(&threads, &anchor, at);
        focus_on(list, &threads, &str_of(&threads[at], "thread_id"));
        if anchor.is_empty() {
            self.picks.anchor.replace(str_of(&threads[at], "thread_id"));
        } else {
            self.picks.anchor.replace(anchor);
        }
        self.picks.picked.replace(
            all.into_iter()
                .filter(|thread| !is_chat(thread))
                .map(|thread| (str_of(&thread, "thread_id"), thread))
                .collect(),
        );
        self.show_picks();
    }

    fn pick_all(self: &Rc<Self>) {
        let Some(list) = self.picks.list.upgrade() else {
            return;
        };
        if self.picks.running.get() {
            return;
        }
        self.picks.picked.replace(
            self.threads_in(&list)
                .into_iter()
                .filter(|thread| !is_chat(thread))
                .map(|thread| (str_of(&thread, "thread_id"), thread))
                .collect(),
        );
        self.show_picks();
    }

    /// Mark the rows picked, and show the bar for them.
    fn show_picks(&self) {
        if let Some(list) = self.picks.list.upgrade() {
            let threads = self.threads_in(&list);
            self.mark_picks(&list, &threads);
        }
        self.show_pick_bar();
    }

    fn mark_picks(&self, list: &gtk::ListBox, threads: &[Value]) {
        let picked = self.picks.picked.borrow();
        for (at, thread) in threads.iter().enumerate() {
            let Some(row) = list.row_at_index(at as i32) else {
                break;
            };
            if picked.contains_key(&str_of(thread, "thread_id")) {
                row.add_css_class(PICKED);
            } else {
                row.remove_css_class(PICKED);
            }
        }
    }

    /// `list` was filled again, with `threads`: what is gone from it is
    /// picked no more.
    pub fn follow_picks(&self, list: &gtk::ListBox, threads: &[Value]) {
        if !self.picking_in(list) {
            return;
        }
        if !self.picks.running.get() {
            let mut picked = self.picks.picked.borrow_mut();
            let had = std::mem::take(&mut *picked);
            for thread in threads {
                let id = str_of(thread, "thread_id");
                if had.contains_key(&id) {
                    picked.insert(id, thread.clone());
                }
            }
        }
        self.mark_picks(list, threads);
        self.show_pick_bar();
    }

    fn any_unread(&self) -> bool {
        let picked = self.picks.picked.borrow();
        picked.values().any(is_unread)
    }

    fn any_unstarred(&self) -> bool {
        let picked = self.picks.picked.borrow();
        picked.values().any(|thread| !is_starred(thread))
    }

    fn show_pick_bar(&self) {
        let picks = &self.picks;
        let count = picks.picked.borrow().len();
        picks.bar.set_revealed(count > 0);
        if count == 0 {
            return;
        }
        picks.count.set_label(&format!("{count} Selected"));
        let unread = self.any_unread();
        picks.read.set_icon_name(if unread {
            "mail-read-symbolic"
        } else {
            "mail-unread-symbolic"
        });
        picks.read.set_tooltip_text(Some(if unread {
            "Mark as Read"
        } else {
            "Mark as Unread"
        }));
        let unstarred = self.any_unstarred();
        picks.star.set_icon_name(if unstarred {
            "non-starred-symbolic"
        } else {
            "starred-symbolic"
        });
        picks
            .star
            .set_tooltip_text(Some(if unstarred { "Star" } else { "Unstar" }));
        let picked = picks.picked.borrow();
        let any = |deed: Deed| picked.values().any(|thread| deed.suits(thread));
        let idle = !picks.running.get();
        picks.read.set_sensitive(idle);
        picks.star.set_sensitive(idle);
        picks.archive.set_sensitive(idle && any(Deed::Archive));
        picks.delete.set_sensitive(idle && any(Deed::Delete));
        picks.place.set_sensitive(idle && any(Deed::Delete));
        picks.more.set_sensitive(idle);
        picks.close.set_sensitive(idle);
    }

    /// Do what the key for one conversation does to those picked. Whether
    /// there are any.
    pub fn press_for_picks(self: &Rc<Self>, name: &str) -> bool {
        use super::hotkeys::{ARCHIVE, DELETE, STAR, UNREAD};
        let deed = match name {
            ARCHIVE => Deed::Archive,
            DELETE => Deed::Delete,
            STAR => Deed::Star(self.any_unstarred()),
            UNREAD => Deed::Read(false),
            _ => return false,
        };
        let picking = self.is_picking();
        if picking {
            self.do_to_picks(deed);
        }
        picking
    }

    fn do_to_picks(self: &Rc<Self>, deed: Deed) {
        if self.picks.running.get() {
            return;
        }
        let list = self.picks.list.upgrade();
        // In the order they are listed.
        let picked = self.picks.picked.borrow().clone();
        let mut targets: Vec<Value> = Vec::new();
        for thread in list.map(|list| self.threads_in(&list)).unwrap_or_default() {
            let id = str_of(&thread, "thread_id");
            let taken = targets.iter().any(|other| str_of(other, "thread_id") == id);
            if picked.contains_key(&id) && !taken && deed.suits(&thread) {
                targets.push(thread);
            }
        }
        if targets.is_empty() {
            self.say("There is nothing to do for these");
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let last = targets
                .iter()
                .filter(|thread| Place::in_list(thread).is_some_and(|place| place.delete_is_final))
                .count();
            if matches!(deed, Deed::Delete) && last > 0 {
                let what = if last == targets.len() {
                    format!("{} will be deleted for good.", conversations(last))
                } else {
                    format!(
                        "{} will be deleted for good; the rest will move to Trash.",
                        conversations(last)
                    )
                };
                let body = format!("{what} This can't be undone.");
                let front = w.front();
                if !ask::confirm(&front, "Delete Forever?", &body, "_Delete", true).await {
                    return;
                }
            }
            if w.picks.running.replace(true) {
                return;
            }
            w.show_pick_bar();
            let mut finished = 0;
            let mut failed = None;
            // One at a time: the server gets one request, and where one fails
            // the rest are left as they are.
            for thread in &targets {
                let (method, params) = deed.call(thread);
                let result = w.core.call(method, params).await;
                // Gone meanwhile, or archived already: as asked for.
                if let Err(err) = result {
                    failed = Some(err);
                    break;
                }
                finished += 1;
                let id = str_of(thread, "thread_id");
                w.picks.picked.borrow_mut().remove(&id);
                if deed.takes_away() {
                    w.close_tabs(|open| open == id);
                }
            }
            w.picks.running.set(false);
            match failed {
                None => {
                    // Those it could not be done to are let go of too.
                    w.picks.picked.borrow_mut().clear();
                    w.say(&deed.done(finished));
                }
                Some(err) if finished == 0 => w.say(&format!("Couldn't do it: {err}")),
                Some(err) => w.say(&format!(
                    "Only {} of {} done: {err}",
                    finished,
                    targets.len()
                )),
            }
            w.show_picks();
            w.clone().reload_quiet();
        });
    }

    fn save_picks(self: &Rc<Self>) {
        let threads: Vec<Value> = self.picks.picked.borrow().values().cloned().collect();
        self.save_threads(threads);
    }

    /// Save the mail of `threads` as files.
    fn save_threads(self: &Rc<Self>, threads: Vec<Value>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let mut all = Vec::new();
            for thread in &threads {
                let Some(ids) = MailThread::parse(&str_of(thread, "thread_id"))
                    .filter(|_| !is_feed_thread(thread))
                else {
                    continue;
                };
                match w.read_thread(&ids).await {
                    Ok(messages) => all.extend(messages),
                    Err(err) => return w.say(&format!("Couldn't read the messages: {err}")),
                }
            }
            if all.is_empty() {
                w.say("There are no messages to save");
            } else {
                w.save_messages(&all);
            }
        });
    }

    /// Offer what can be done with the conversation at `at` in `list`. While
    /// others are picked it joins them instead.
    fn offer(self: &Rc<Self>, list: &gtk::ListBox, at: usize, x: f64, y: f64) {
        let threads = self.threads_in(list);
        let Some(thread) = threads.get(at) else {
            return;
        };
        if self.picking_in(list) {
            let id = str_of(thread, "thread_id");
            if !self.picks.picked.borrow().contains_key(&id) {
                self.toggle_pick(list, thread);
            }
            return;
        }
        if is_chat(thread) {
            return self.popup_choices(list.upcast_ref(), (x, y), self.chat_choices(thread));
        }
        let over = &self.under_views;
        let spot = gtk::graphene::Point::new(x as f32, y as f32);
        let Some(spot) = list.compute_point(over, &spot) else {
            return;
        };
        let spot = gdk::Rectangle::new(spot.x() as i32, spot.y() as i32, 1, 1);
        let items = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let menu = popup_over(over, &spot, &items);
        for group in self.offers(list, thread, &spot) {
            if items.first_child().is_some() {
                items.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            for (text, run) in group {
                let item = gtk::Button::builder()
                    .child(&label(text, &[]))
                    .css_classes(["flat"])
                    .build();
                let closing = menu.downgrade();
                item.connect_clicked(move |_| {
                    if let Some(menu) = closing.upgrade() {
                        menu.popdown();
                    }
                    run();
                });
                items.append(&item);
            }
        }
        menu.popup();
    }

    /// What the menu of `thread` holds, in groups.
    fn offers(
        self: &Rc<Self>,
        list: &gtk::ListBox,
        thread: &Value,
        spot: &gdk::Rectangle,
    ) -> Vec<Vec<ask::Choice<'static>>> {
        let run = |run: fn(&Rc<Window>, &Value)| -> Rc<dyn Fn()> {
            let (w, thread) = (Rc::downgrade(self), thread.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &thread);
                }
            })
        };
        let read = if is_unread(thread) {
            (
                "Mark as Read",
                run(|w, t| w.do_to(t, None, Deed::Read(true))),
            )
        } else {
            (
                "Mark as Unread",
                run(|w, t| w.do_to(t, None, Deed::Read(false))),
            )
        };
        let star = if is_starred(thread) {
            ("Unstar", run(|w, t| w.do_to(t, None, Deed::Star(false))))
        } else {
            ("Star", run(|w, t| w.do_to(t, None, Deed::Star(true))))
        };
        let tab = (
            "Open in New Tab",
            run(|w, t| w.clone().open_thread(t.clone(), Target::NewTab)),
        );
        let select: ask::Choice = {
            let (w, thread, list) = (Rc::downgrade(self), thread.clone(), list.downgrade());
            (
                "Select",
                Rc::new(move || {
                    if let (Some(w), Some(list)) = (w.upgrade(), list.upgrade()) {
                        w.toggle_pick(&list, &thread);
                    }
                }),
            )
        };
        let all_feeds = thread["all_feeds"] == true;
        if is_feed_thread(thread) {
            let mut groups = vec![vec![read], vec![select]];
            if self.prefs.tabs() {
                groups[1].insert(0, tab);
            }
            if !all_feeds {
                groups[0].push(star);
                groups.push(self.feed_choices(thread));
            }
            return groups;
        }
        let (Some(ids), Some(place)) = (
            MailThread::parse(&str_of(thread, "thread_id")),
            Place::in_list(thread),
        ) else {
            return vec![vec![tab]];
        };
        let local = ids.account == "local";
        let mut marks = vec![read, star];
        if self.prefs.tasks() {
            marks.push(("Add to Tasks", run(|w, t| w.file_task(t))));
            marks.push((
                "Remind Me…",
                run(|w, t| {
                    let (account, id) = (str_of(t, "account_id"), str_of(t, "thread_id"));
                    w.ask_to_remind(&task_title(t), &account, &id);
                }),
            ));
        }
        if !local {
            marks.push((
                "Tags…",
                run(|w, t| {
                    let tags = super::mail_actions::tags_on(std::slice::from_ref(t));
                    if let Some(ids) = MailThread::parse(&str_of(t, "thread_id")) {
                        w.edit_tags(&ids, &w.tag_line(&ids.account, tags));
                    }
                }),
            ));
        }
        if Deed::Mute(true).suits(thread) && self.core.offers("mail.setMuted") {
            marks.push(if thread["muted"] == true {
                ("Unmute", run(|w, t| w.do_to(t, None, Deed::Mute(false))))
            } else {
                ("Mute", run(|w, t| w.do_to(t, None, Deed::Mute(true))))
            });
        }
        let mut open = vec![
            (
                "Open in New Window",
                run(|w, t| {
                    let ids = MailThread::parse(&str_of(t, "thread_id"));
                    if let (Some(ids), Some(place)) = (ids, Place::in_list(t)) {
                        w.open_in_window(&ids, &str_of(t, "subject"), is_starred(t), place);
                    }
                }),
            ),
            select,
        ];
        if self.prefs.tabs() {
            open.insert(0, tab);
        }
        let role = str_of(thread, "folder_role");
        let mut places = Vec::new();
        if self.core.offers("messages.saveRaw") {
            places.push(("Save as File…", run(|w, t| w.save_threads(vec![t.clone()]))));
        }
        if place.archivable {
            places.push(("Archive", run(|w, t| w.do_to(t, None, Deed::Archive))));
        }
        if place.spammable {
            places.push(("Mark as Spam", run(|w, t| w.mark_spam(t, None))));
        }
        let (w, moved, spot) = (Rc::downgrade(self), thread.clone(), *spot);
        places.push((
            "Move or Copy to Folder…",
            Rc::new(move || {
                let Some(w) = w.upgrade() else { return };
                let (weak, thread) = (Rc::downgrade(&w), moved.clone());
                let picker = w.folder_picker(&ids.account, Some(&ids.folder), move |to| {
                    if let Some(w) = weak.upgrade() {
                        w.do_to(&thread, None, Deed::Place(to));
                    }
                });
                show_over(&w.under_views, &spot, &picker);
                picker.popup();
            }),
        ));
        let delete = if role == "drafts" {
            "Discard Draft…"
        } else if place.delete_is_final {
            "Delete Forever…"
        } else {
            "Move to Trash"
        };
        let gone = vec![(delete, run(|w, t| w.do_to(t, None, Deed::Delete)))];
        vec![marks, open, places, gone]
    }

    /// Do one thing to one conversation, from its menu or from the button
    /// `from` where it is shown.
    fn do_to(self: &Rc<Self>, thread: &Value, from: Option<gtk::Widget>, deed: Deed) {
        let (w, thread) = (self.clone(), thread.clone());
        glib::spawn_future_local(async move {
            let place = Place::in_list(&thread);
            let for_good = place.is_some_and(|place| place.delete_is_final);
            if matches!(deed, Deed::Delete) && for_good {
                let body = "This conversation will be deleted for good. This can't be undone.";
                if !ask::confirm(&w.front(), "Delete Forever?", body, "_Delete", true).await {
                    return;
                }
            }
            let (method, params) = deed.call(&thread);
            if deed.takes_away() {
                let done = match &deed {
                    Deed::Archive => "Archived".to_string(),
                    Deed::Place(to) => format!("Moved to {}", to.path),
                    _ if for_good => "Deleted".to_string(),
                    _ => "Moved to Trash".to_string(),
                };
                if let Some(ids) = MailThread::parse(&str_of(&thread, "thread_id")) {
                    w.take_away(&ids, from.as_ref(), method, params, &done)
                        .await;
                }
                return;
            }
            match (w.core.call(method, params).await, &deed) {
                (Err(err), _) => w.say(&err),
                (Ok(result), Deed::Place(to)) => w.say(&match nothing_done(&result) {
                    None => format!("Copied to {}", to.path),
                    Some(why) => format!("Couldn't copy it: {why}"),
                }),
                _ => {}
            }
            w.clone().reload_quiet();
        });
    }

    pub fn mark_spam(self: &Rc<Self>, thread: &Value, from: Option<gtk::Widget>) {
        let (w, thread) = (self.clone(), thread.clone());
        glib::spawn_future_local(async move {
            let account = str_of(&thread, "account_id");
            let params = json!({ "account": account, "refresh": false });
            let listed = match w.core.call("folders.list", params).await {
                Ok(listed) => listed["folders"].as_array().cloned().unwrap_or_default(),
                Err(err) => return w.say(&err),
            };
            match folders::for_role(&listed, "junk") {
                Some(folder) => w.do_to(
                    &thread,
                    from,
                    Deed::Place(Destination {
                        account,
                        folder,
                        path: "Junk".to_string(),
                        copy: false,
                    }),
                ),
                None => w.say("This account has no Junk folder"),
            }
        });
    }

    fn file_task(self: &Rc<Self>, thread: &Value) {
        let (w, thread) = (self.clone(), thread.clone());
        glib::spawn_future_local(async move {
            let title = task_title(&thread);
            let (account, id) = (str_of(&thread, "account_id"), str_of(&thread, "thread_id"));
            w.add_to_tasks(&title, &account, &id).await;
        });
    }

    /// Archive, move or delete a conversation, close where it is shown, and
    /// offer the way back. The one next to it in the list opens in its place,
    /// as in Meron, so a list can be worked through. `from` is in the view it
    /// was asked for in, if in one.
    pub async fn take_away(
        self: &Rc<Self>,
        ids: &MailThread,
        from: Option<&gtk::Widget>,
        method: &'static str,
        params: Value,
        done: &str,
    ) {
        if let Some(from) = from {
            // Not asked for twice.
            from.set_sensitive(false);
        }
        let result = self.core.call(method, params).await;
        let result = match result {
            Ok(result) => match nothing_done(&result) {
                None => result,
                Some(why) => {
                    if let Some(from) = from {
                        from.set_sensitive(true);
                    }
                    self.say(&format!("Nothing was changed: {why}"));
                    self.clone().reload_quiet();
                    return;
                }
            },
            Err(err) => {
                if let Some(from) = from {
                    from.set_sensitive(true);
                }
                self.say(&err);
                return;
            }
        };
        let id = ids.thread_id();
        let reused = self.move_on(&id);
        let preview = self.preview.page().filter(|_| reused);
        self.close_tabs_but(preview.as_ref(), |open| open == id);
        if let Some(from) = from {
            self.close_beside_with(from);
        }
        match way_back(ids, &result) {
            Some(back) => self.say_with_undo(done, back),
            None => self.say(done),
        }
        self.clone().reload_quiet();
    }

    /// Show the conversation next to `id` in the tab that follows the list,
    /// where that one shows `id` in front. Whether that tab goes on to it.
    fn move_on(self: &Rc<Self>, id: &str) -> bool {
        let page = self.preview.page().filter(|page| {
            page.keyword().is_some_and(|open| open == id)
                && self.tabs.selected_page().as_ref() == Some(page)
        });
        // In a narrow window the list comes back instead.
        if page.is_none() || !self.reader_shown() || self.inner.is_collapsed() {
            return false;
        }
        let mut threads = if self.on_board() {
            let all = self.board_lists();
            let Some((_, threads)) = all
                .into_iter()
                .find(|(_, threads)| next_to(threads, id).is_some())
            else {
                return false;
            };
            threads
        } else {
            self.threads.borrow().clone()
        };
        // Nor a chat, which would be read by it.
        threads.retain(|thread| !is_chat(thread));
        let Some(next) = next_to(&threads, id) else {
            return false;
        };
        let next = threads[next].clone();
        // A draft opens in the editor, which nobody asked for, whatever list
        // it is in.
        if str_of(&next, "folder_role") == "drafts" && str_of(&next, "account_id") != "local" {
            return false;
        }
        // One kept in a tab shows there, and the tab of this one closes.
        let kept = self
            .preview
            .kept(&self.tabs, &str_of(&next, "thread_id"))
            .is_some();
        self.clone().open_thread(next, Target::Current);
        !kept
    }

    fn say_with_undo(self: &Rc<Self>, text: &str, back: Value) {
        let w = Rc::downgrade(self);
        // A window of its own closed with the conversation.
        self.offer_undo(&self.toasts, text, move || {
            let Some(w) = w.upgrade() else { return };
            let back = back.clone();
            glib::spawn_future_local(async move {
                match w.core.call("mail.move", back).await {
                    Ok(result) => {
                        if let Some(why) = nothing_done(&result) {
                            w.say(&format!("Couldn't undo it: {why}"));
                        }
                    }
                    Err(err) => w.say(&format!("Couldn't undo it: {err}")),
                }
                w.clone().reload_quiet();
            });
        });
    }

    /// Say what was done, over `place`, with a button that takes it back.
    pub fn offer_undo(
        &self,
        place: &adw::ToastOverlay,
        text: &str,
        undo: impl Fn() + 'static,
    ) -> adw::Toast {
        let toast = adw::Toast::builder()
            .title(text)
            .use_markup(false)
            .button_label("Undo")
            .timeout(UNDO_SECONDS)
            .build();
        toast.connect_button_clicked(move |_| undo());
        // Toasts wait for one another: the latest is the one wanted.
        if let Some(before) = self.picks.undo.upgrade() {
            before.dismiss();
        }
        self.picks.undo.set(Some(&toast));
        place.add_toast(toast.clone());
        toast
    }
}

/// What a task made from a conversation is called.
fn task_title(thread: &Value) -> String {
    match str_of(thread, "subject") {
        subject if subject.is_empty() => thread_name(thread),
        subject => subject,
    }
}

fn is_unread(thread: &Value) -> bool {
    thread["unread_count"].as_u64().unwrap_or(0) > 0
}

fn is_starred(thread: &Value) -> bool {
    thread["starred"] == true || thread["has_starred_items"] == true
}

/// Put the keyboard on the row of the conversation `id`, for the keys that act
/// on those picked.
fn focus_on(list: &gtk::ListBox, threads: &[Value], id: &str) {
    let at = threads
        .iter()
        .position(|thread| str_of(thread, "thread_id") == id);
    if let Some(row) = at.and_then(|at| list.row_at_index(at as i32)) {
        row.grab_focus();
    }
}

/// Put `popover` over `over`, pointing at `spot`, until it is closed. The
/// keyboard goes back to where it was.
pub fn show_over(over: &gtk::Box, spot: &gdk::Rectangle, popover: &gtk::Popover) {
    let before = over
        .root()
        .and_then(|root| root.focus())
        .map(|focus| focus.downgrade());
    popover.set_parent(over);
    popover.set_pointing_to(Some(spot));
    popover.connect_closed(move |popover| {
        if let Some(before) = before.as_ref().and_then(|before| before.upgrade()) {
            before.grab_focus();
        }
        let popover = popover.clone();
        // What was picked in it still has to run.
        glib::idle_add_local_once(move || popover.unparent());
    });
}

fn popup_over(over: &gtk::Box, spot: &gdk::Rectangle, items: &gtk::Box) -> gtk::Popover {
    let menu = gtk::Popover::builder()
        .child(items)
        .has_arrow(false)
        .halign(gtk::Align::Start)
        .build();
    show_over(over, spot, &menu);
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn threads(ids: &[&str]) -> Vec<Value> {
        ids.iter().map(|id| json!({ "thread_id": id })).collect()
    }

    #[test]
    fn the_next_one_opens_or_the_one_before_the_last() {
        let all = threads(&["a", "b", "b", "c"]);
        assert_eq!(next_to(&all, "a"), Some(1));
        assert_eq!(next_to(&all, "b"), Some(3));
        assert_eq!(next_to(&all, "c"), Some(2));
        assert_eq!(next_to(&all, "z"), None);
        assert_eq!(next_to(&threads(&["a"]), "a"), None);
    }

    #[test]
    fn a_range_goes_either_way() {
        let all = threads(&["a", "b", "c", "d"]);
        let ids = |picked: Vec<Value>| -> Vec<String> {
            picked.iter().map(|t| str_of(t, "thread_id")).collect()
        };
        assert_eq!(ids(range(&all, "b", 3)), ["b", "c", "d"]);
        assert_eq!(ids(range(&all, "c", 0)), ["a", "b", "c"]);
        assert_eq!(ids(range(&all, "gone", 2)), ["c"]);
    }

    #[test]
    fn undo_moves_back_exactly_what_was_moved() {
        let ids = MailThread::parse("ada@example.org#INBOX#t.YWJj").unwrap();
        let mut moved = json!({
            "ok": true, "moved": 2, "target_uids": [7, 9],
            "change": {
                "account_id": "ada@example.org",
                "source_folder": "INBOX",
                "target_folder": "Archive",
            },
        });
        assert_eq!(
            way_back(&ids, &moved),
            Some(json!({
                "thread_id": "ada@example.org#Archive#t.YWJj",
                "target_folder_id": "INBOX",
                "message_ids": ["7", "9"],
            }))
        );
        moved["target_uids"] = json!([]);
        assert_eq!(way_back(&ids, &moved), None);
        let gone = json!({ "deleted": 1, "permanent": true });
        assert_eq!(way_back(&ids, &gone), None);
    }

    #[test]
    fn only_mail_from_a_server_is_muted() {
        let suits = |id: &str| Deed::Mute(true).suits(&json!({ "thread_id": id }));
        assert!(suits("ada@example.org#INBOX#t.YWJj"));
        assert!(!suits("local#Kept#t.YWJj"));
        assert!(!suits("rss-1#rss#all"));
    }

    #[test]
    fn what_found_nothing_says_so() {
        assert_eq!(nothing_done(&json!({ "ok": true, "moved": 1 })), None);
        assert!(nothing_done(&json!({ "moved": 0 })).is_some());
        assert_eq!(nothing_done(&json!({ "moved": 2, "copied": 0 })), None);
        assert_eq!(nothing_done(&json!({ "moved": 0, "copied": 2 })), None);
        assert!(nothing_done(&json!({ "moved": 0, "copied": 0 })).is_some());
        let archived = json!({ "moved": 0, "already_archived": true });
        assert_eq!(nothing_done(&archived), Some("it is archived already"));
    }

    #[test]
    fn archived_mail_and_feeds_are_not_archived() {
        let thread = |id: &str, role: &str| json!({ "thread_id": id, "folder_role": role });
        let inbox = thread("ada@example.org#INBOX#t.YWJj", "inbox");
        assert!(Deed::Archive.suits(&inbox));
        assert!(!Deed::Archive.suits(&thread("ada@example.org#Old#t.YWJj", "archive")));
        assert!(!Deed::Archive.suits(&thread("local#Old#t.YWJj", "")));
        let to = |folder: &str| {
            Deed::Place(Destination {
                account: "ada@example.org".into(),
                folder: folder.into(),
                path: folder.into(),
                copy: false,
            })
        };
        assert!(to("Work").suits(&inbox));
        assert!(!to("inbox").suits(&inbox));
    }
}
