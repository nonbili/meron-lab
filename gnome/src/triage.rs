//! Working through a list of conversations: what a right click on one offers,
//! picking several to act on together, and taking conversations away with a
//! way back.

use super::chat_sources::is_chat;
use super::i18n::{because, plain, t, tf};
use super::marks::Mark;
use super::menus::{self, Item};
use super::people::{is_no_thread, is_person};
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
/// On a row while its menu is open.
pub const MENU_OPEN: &str = "menu-open";

thread_local! {
    /// How many menus were shown at a place so far.
    static MENUS_SHOWN: Cell<u64> = const { Cell::new(0) };
}

/// The row a menu is open for: its list, its conversation, and the menu.
type MenuOf = (
    glib::WeakRef<gtk::ListBox>,
    String,
    glib::WeakRef<gtk::Popover>,
);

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
    menu_of: RefCell<Option<MenuOf>>,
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
            menu_of: RefCell::default(),
            count,
            read: button("meron-mail-read-symbolic", t("notification.actionMarkRead")),
            star: button("meron-star-symbolic", t("chat.star")),
            archive: button("folder-symbolic", t("notification.actionArchive")),
            delete: button("user-trash-symbolic", t("buttons.delete")),
            place: gtk::MenuButton::builder()
                .icon_name("go-jump-symbolic")
                .tooltip_text(t("threads.moveConversation"))
                .direction(gtk::ArrowType::Up)
                .build(),
            more,
            close: button("window-close-symbolic", t("mobile.actions.clearSelection")),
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

impl From<Mark> for Deed {
    fn from(mark: Mark) -> Deed {
        match mark {
            Mark::Read(seen) => Deed::Read(seen),
            Mark::Star(starred) => Deed::Star(starred),
            Mark::Mute(muted) => Deed::Mute(muted),
        }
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

    /// What it marks a conversation as, which shows before it is done.
    fn mark(&self) -> Option<Mark> {
        match self {
            Deed::Read(seen) => Some(Mark::Read(*seen)),
            Deed::Star(starred) => Some(Mark::Star(*starred)),
            Deed::Mute(muted) => Some(Mark::Mute(*muted)),
            Deed::Archive | Deed::Delete | Deed::Place(_) => None,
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
        match self {
            Deed::Read(true) => tf("mail.toast.markedReadCount", &[("count", &count)]),
            Deed::Read(false) => tf("mail.toast.markedUnreadCount", &[("count", &count)]),
            Deed::Star(true) => t("mail.toast.starredSelected").to_string(),
            Deed::Star(false) => t("mail.toast.unstarredSelected").to_string(),
            Deed::Mute(true) => t("chats.muted").to_string(),
            Deed::Mute(false) => t("threads.unmuted").to_string(),
            Deed::Archive => tf("mail.toast.archivedCount", &[("count", &count)]),
            Deed::Delete => tf("mail.toast.deletedCount", &[("count", &count)]),
            Deed::Place(to) if to.copy => tf("mail.toast.copiedCount", &[("count", &count)]),
            Deed::Place(_) => tf("mail.toast.movedCount", &[("count", &count)]),
        }
    }
}

/// Why nothing came of what the core was asked, when it found nothing to do.
pub fn nothing_done(result: &Value) -> Option<&'static str> {
    if result["already_archived"] == true {
        return Some(t("mail.toast.alreadyArchived"));
    }
    // A move of Local Folders counts what it copied too, which is none.
    let counts: Vec<i64> = ["moved", "copied", "deleted"]
        .iter()
        .filter_map(|key| result[key].as_i64())
        .collect();
    (!counts.is_empty() && counts.iter().all(|n| *n <= 0))
        .then_some(t("kanban.move.noMatchingMessages"))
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

/// Whether `thread` can have tags: chats, feeds and Local Folders have none.
fn may_be_tagged(thread: &Value) -> bool {
    !is_chat(thread)
        && !is_feed_thread(thread)
        && MailThread::parse(&str_of(thread, "thread_id")).is_some_and(|ids| ids.account != "local")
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
        let choice = |icon, text, run: fn(&Rc<Window>)| -> ask::Choice<'static> {
            let w = Rc::downgrade(self);
            let run = move || {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            };
            (icon, text, Rc::new(run))
        };
        let mut choices = vec![
            choice(
                "edit-select-all-symbolic",
                t("threads.actions.selectAll"),
                |w| w.pick_all(),
            ),
            choice(
                "mail-unread-symbolic",
                t("threads.actions.markAsUnread"),
                |w| w.do_to_picks(Deed::Read(false)),
            ),
            choice("meron-star-symbolic", t("chat.unstar"), |w| {
                w.do_to_picks(Deed::Star(false))
            }),
            choice("meron-tag-symbolic", t("tags.title"), |w| w.tag_picks()),
        ];
        if self.core.offers("messages.saveRaw") {
            choices.push(choice(
                "document-save-symbolic",
                t("chat.actions.saveAsEml"),
                |w| w.save_picks(),
            ));
        }
        let more = ask::menu("view-more-symbolic", t("chat.moreActions"), choices);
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
        // The row pressed with Ctrl held. It opens in a tab when let go: on a
        // board, it may be dragged instead, to be copied.
        let pressed: Rc<RefCell<Option<gtk::ListBoxRow>>> = Rc::default();
        let w = Rc::downgrade(self);
        let (rows, to_open) = (list.downgrade(), pressed.clone());
        click.connect_pressed(move |click, _, _, y| {
            to_open.take();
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
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            if ctrl && !shift && !picking {
                to_open.replace(Some(row));
                return;
            }
            let at = row.index() as usize;
            let threads = w.threads_in(&list);
            let Some(thread) = threads.get(at) else {
                return;
            };
            click.set_state(gtk::EventSequenceState::Claimed);
            if shift {
                w.pick_to(&list, at);
            } else {
                w.toggle_pick(&list, thread);
            }
        });
        let w = Rc::downgrade(self);
        let rows = list.downgrade();
        // Not reached by a drag, which takes the press for itself.
        click.connect_released(move |click, _, _, y| {
            let Some(row) = pressed.take() else {
                return;
            };
            // Nor does the row open in place.
            click.set_state(gtk::EventSequenceState::Claimed);
            let (Some(w), Some(list)) = (w.upgrade(), rows.upgrade()) else {
                return;
            };
            if list.row_at_y(y as i32).as_ref() != Some(&row) {
                return;
            }
            if let Some(thread) = w.threads_in(&list).get(row.index() as usize) {
                w.clone().open_thread(thread.clone(), Target::NewTab);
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

    /// The row the keyboard is on in a list of conversations, and its
    /// conversation.
    pub(super) fn focused_row(&self) -> Option<(gtk::ListBox, gtk::ListBoxRow, Value)> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        let row = match focus.downcast::<gtk::ListBoxRow>() {
            Ok(row) => row,
            Err(other) => other
                .ancestor(gtk::ListBoxRow::static_type())
                .and_downcast()?,
        };
        let list = row.parent().and_downcast::<gtk::ListBox>()?;
        let at = usize::try_from(row.index()).ok()?;
        let thread = self.threads_in(&list).into_iter().nth(at)?;
        Some((list, row, thread))
    }

    /// The menu of the conversation the keyboard is on. Whether it is on one.
    pub fn offer_focused(self: &Rc<Self>) -> bool {
        let Some((list, row, _)) = self.focused_row() else {
            return false;
        };
        let at = row.index() as usize;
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
        if self.picks.running.get() || is_no_thread(thread) {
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
        if is_no_thread(&threads[at]) {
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
                .filter(|thread| !is_no_thread(thread))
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
                .filter(|thread| !is_no_thread(thread))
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
        picks
            .count
            .set_label(&tf("mobile.mail.selectedCount", &[("count", &count)]));
        let unread = self.any_unread();
        picks.read.set_icon_name(if unread {
            "meron-mail-read-symbolic"
        } else {
            "mail-unread-symbolic"
        });
        picks.read.set_tooltip_text(Some(if unread {
            t("notification.actionMarkRead")
        } else {
            t("threads.actions.markAsUnread")
        }));
        let unstarred = self.any_unstarred();
        picks.star.set_icon_name(if unstarred {
            "meron-star-symbolic"
        } else {
            "starred-symbolic"
        });
        picks.star.set_tooltip_text(Some(if unstarred {
            t("chat.star")
        } else {
            t("chat.unstar")
        }));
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

    /// Do what the key for one conversation does to the one the keyboard is
    /// on in a list. Whether it is on one, other than the conversation in
    /// front, whose own button does it.
    pub fn press_for_row(self: &Rc<Self>, name: &str) -> bool {
        use super::hotkeys::{ARCHIVE, DELETE, STAR, UNREAD};
        let Some((_, _, thread)) = self.focused_row() else {
            return false;
        };
        let deed = match name {
            ARCHIVE => Deed::Archive,
            DELETE => Deed::Delete,
            STAR => Deed::Star(!is_starred(&thread)),
            UNREAD => Deed::Read(false),
            _ => return false,
        };
        let in_front = self
            .tabs
            .selected_page()
            .filter(|_| self.reader_shown())
            .and_then(|page| page.keyword())
            .is_some_and(|open| open == str_of(&thread, "thread_id"));
        if in_front {
            return false;
        }
        if is_no_thread(&thread) || !deed.suits(&thread) {
            self.say(t("kanban.move.noMatchingMessages"));
        } else {
            self.do_to(&thread, None, deed);
        }
        true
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
            self.say(t("kanban.move.noMatchingMessages"));
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let last = targets
                .iter()
                .filter(|thread| Place::in_list(thread).is_some_and(|place| place.delete_is_final))
                .count();
            if matches!(deed, Deed::Delete) && last > 0 {
                let body = tf(
                    if last == targets.len() {
                        "threads.deleteForever"
                    } else {
                        "threads.deleteForeverSome"
                    },
                    &[("count", &last)],
                );
                let front = w.front();
                if !ask::confirm(
                    &front,
                    t("threads.actions.deleteForever"),
                    &body,
                    t("buttons.delete"),
                    true,
                )
                .await
                {
                    return;
                }
            }
            if w.picks.running.get() {
                return;
            }
            let away = deed.takes_away();
            let ids: Vec<String> = targets.iter().map(|one| str_of(one, "thread_id")).collect();
            let tickets = if away {
                // Gone at once: others can be picked while the server is asked.
                w.clear_picks();
                w.close_leaving(&ids, None);
                Some(w.show_leaving(&targets))
            } else {
                w.picks.running.set(true);
                w.show_pick_bar();
                deed.mark().map(|mark| w.show_marks(&targets, mark))
            };
            let mut finished = 0;
            let mut failed = None;
            let mut back = Vec::new();
            // One at a time: the server gets one request, and where one fails
            // the rest are left as they are.
            for (at, thread) in targets.iter().enumerate() {
                let (method, params) = deed.call(thread);
                let ticket = tickets.as_ref().map(|tickets| tickets[at]);
                if let Some(ticket) = ticket {
                    w.mark_turn(ticket).await;
                }
                let result = w.core.call(method, params).await;
                if let Some(ticket) = ticket {
                    w.board.marks.end(ticket, result.is_ok());
                }
                // Gone meanwhile, or archived already: as asked for.
                match result {
                    Ok(result) if away => {
                        let ids = MailThread::parse(&ids[at]);
                        back.extend(ids.and_then(|ids| way_back(&ids, &result)));
                    }
                    Ok(_) => {}
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
                finished += 1;
                if !away {
                    w.picks.picked.borrow_mut().remove(&ids[at]);
                    // Tells how many are left.
                    w.show_pick_bar();
                }
            }
            if away {
                w.put_back(&ids[finished..]);
            } else {
                w.picks.running.set(false);
            }
            match failed {
                None => {
                    // Those it could not be done to are let go of too.
                    if !away {
                        w.picks.picked.borrow_mut().clear();
                    }
                    let done = deed.done(finished);
                    match back.len() {
                        0 => w.say(&done),
                        all if all == finished => w.say_with_undo(&done, back),
                        // The others are gone for good.
                        some => {
                            let undo = t("buttons.undo");
                            w.say_with_undo(&format!("{done} ({undo}: {some}/{finished})"), back);
                        }
                    }
                }
                Some(err) if finished == 0 => {
                    w.say(&because(t("mobile.status.messageUpdateFailed"), &err))
                }
                Some(err) => w.say(&because(
                    &tf(
                        "threads.partlyDone",
                        &[("finished", &finished), ("count", &targets.len())],
                    ),
                    &err,
                )),
            }
            w.show_picks();
            match tickets {
                // Those after one that failed were not asked for.
                Some(tickets) => {
                    if away && finished > 0 && (w.on_board() || !matches!(deed, Deed::Delete)) {
                        w.search_is_stale(true);
                    }
                    w.marks_ended(&tickets[finished..]);
                }
                None => w.clone().reload_quiet(),
            }
        });
    }

    // feature: mail.tags
    /// Choose the tags of those picked that can have any. They stay picked.
    fn tag_picks(self: &Rc<Self>) {
        let threads: Vec<Value> = self.picks.picked.borrow().values().cloned().collect();
        let threads: Vec<Value> = threads.into_iter().filter(may_be_tagged).collect();
        if threads.is_empty() {
            self.say(t("kanban.move.noMatchingMessages"));
        } else {
            self.tag_several(&threads);
        }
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
                    Err(err) => {
                        return w.say(&because(t("mobile.status.loadFailed"), &err));
                    }
                }
            }
            if all.is_empty() {
                w.say(t("kanban.move.noMatchingMessages"));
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
            let choices = self.chat_choices(thread);
            if !choices.is_empty() {
                let menu = ask::popover(choices);
                self.mark_menu_of(list, thread, &menu);
                self.popup_over(list.upcast_ref(), (x, y), &menu);
            }
            return;
        }
        if is_person(thread) {
            let menu = menus::popover(&self.person_items(thread));
            self.mark_menu_of(list, thread, &menu);
            return self.popup_over(list.upcast_ref(), (x, y), &menu);
        }
        let over = &self.under_views;
        let spot = gtk::graphene::Point::new(x as f32, y as f32);
        let Some(spot) = list.compute_point(over, &spot) else {
            return;
        };
        let spot = gdk::Rectangle::new(spot.x() as i32, spot.y() as i32, 1, 1);
        let menu = menus::popover(&self.offers(list, thread));
        self.mark_menu_of(list, thread, &menu);
        menus::show_at(&menu, over, &spot);
    }

    /// Have the row of `thread` in `list` tell that `menu` is its, while that
    /// is open.
    fn mark_menu_of(self: &Rc<Self>, list: &gtk::ListBox, thread: &Value, menu: &gtk::Popover) {
        let of = (
            list.downgrade(),
            str_of(thread, "thread_id"),
            menu.downgrade(),
        );
        let before = self.picks.menu_of.replace(Some(of));
        if let Some(before) = before.and_then(|(list, ..)| list.upgrade()) {
            self.follow_menu(&before, &self.threads_in(&before));
        }
        self.follow_menu(list, &self.threads_in(list));
        let w = Rc::downgrade(self);
        menu.connect_closed(move |menu| {
            let Some(w) = w.upgrade() else { return };
            // Another may have opened by now.
            let is_it = |of: &mut MenuOf| of.2.upgrade().as_ref() == Some(menu);
            let closed = w.picks.menu_of.borrow_mut().take_if(is_it);
            if let Some(list) = closed.and_then(|(list, ..)| list.upgrade()) {
                w.follow_menu(&list, &w.threads_in(&list));
            }
        });
    }

    /// Mark the row in `list`, which shows `threads`, whose menu is open, and
    /// no other.
    pub fn follow_menu(&self, list: &gtk::ListBox, threads: &[Value]) {
        let of = self.picks.menu_of.borrow();
        let id = of
            .as_ref()
            .filter(|(in_list, ..)| in_list.upgrade().as_ref() == Some(list))
            .map(|(_, id, _)| id);
        for (at, thread) in threads.iter().enumerate() {
            let Some(row) = list.row_at_index(at as i32) else {
                break;
            };
            if id.is_some_and(|id| str_of(thread, "thread_id") == *id) {
                row.add_css_class(MENU_OPEN);
            } else {
                row.remove_css_class(MENU_OPEN);
            }
        }
    }

    /// What the menu of `thread` holds, in groups, as in Meron.
    fn offers(self: &Rc<Self>, list: &gtk::ListBox, thread: &Value) -> menus::Groups {
        let item = |icon, text: &str, run: fn(&Rc<Window>, &Value)| {
            let (w, thread) = (Rc::downgrade(self), thread.clone());
            Item::new(icon, text, move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &thread);
                }
            })
        };
        let read = if is_unread(thread) {
            item(
                "meron-mail-read-symbolic",
                t("threads.actions.markAsRead"),
                |w, t| w.do_to(t, None, Deed::Read(true)),
            )
        } else {
            item(
                "mail-unread-symbolic",
                t("threads.actions.markAsUnread"),
                |w, t| w.do_to(t, None, Deed::Read(false)),
            )
        };
        let star = if is_starred(thread) {
            item("starred-symbolic", t("chat.unstar"), |w, t| {
                w.do_to(t, None, Deed::Star(false))
            })
        } else {
            item("meron-star-symbolic", t("chat.star"), |w, t| {
                w.do_to(t, None, Deed::Star(true))
            })
        };
        let mut open = Vec::new();
        if self.prefs.tabs() {
            open.push(item(
                "tab-new-symbolic",
                t("threads.actions.openInNewTab"),
                |w, t| w.clone().open_thread(t.clone(), Target::NewTab),
            ));
        }
        let select = {
            let (w, thread, list) = (Rc::downgrade(self), thread.clone(), list.downgrade());
            Item::new("selection-mode-symbolic", t("buttons.select"), move || {
                if let (Some(w), Some(list)) = (w.upgrade(), list.upgrade()) {
                    w.toggle_pick(&list, &thread);
                }
            })
        };
        if is_feed_thread(thread) {
            open.push(select);
            let mut groups = vec![open, vec![read]];
            // All feeds together have no star, nor settings.
            if thread["all_feeds"] != true {
                groups[1].push(star);
                groups.extend(self.feed_items(thread));
            }
            return groups;
        }
        let (Some(ids), Some(place)) = (
            MailThread::parse(&str_of(thread, "thread_id")),
            Place::in_list(thread),
        ) else {
            return vec![open];
        };
        let mut marks = vec![read, star];
        if self.prefs.tasks() {
            let (w, of) = (Rc::downgrade(self), thread.clone());
            marks.push(Item::more(
                "alarm-symbolic",
                t("tasks.addOrRemind"),
                move |menu| match w.upgrade() {
                    Some(w) => {
                        let ids = ["account_id", "thread_id"].map(|key| str_of(&of, key));
                        w.task_page(menu, &task_title(&of), &ids[0], &ids[1])
                            .upcast()
                    }
                    None => gtk::Box::default().upcast(),
                },
            ));
        }
        if may_be_tagged(thread) {
            let (w, of, at) = (Rc::downgrade(self), thread.clone(), ids.clone());
            // As they are now, for one who opens it twice.
            let tags = super::mail_actions::tags_on(std::slice::from_ref(&of));
            let tags = Rc::new(RefCell::new(tags));
            marks.push(Item::more(
                "meron-tag-symbolic",
                t("tags.title"),
                move |menu| match w.upgrade() {
                    Some(w) => w.tag_page(menu, &at, &tags).upcast(),
                    None => gtk::Box::default().upcast(),
                },
            ));
        }
        if Deed::Mute(true).suits(thread) && self.core.offers("mail.setMuted") {
            marks.push(if thread["muted"] == true {
                item(
                    "preferences-system-notifications-symbolic",
                    t("chats.unmute"),
                    |w, t| w.do_to(t, None, Deed::Mute(false)),
                )
            } else {
                item(
                    "notifications-disabled-symbolic",
                    t("chats.mute"),
                    |w, t| w.do_to(t, None, Deed::Mute(true)),
                )
            });
        }
        open.push(item(
            "window-new-symbolic",
            t("threads.actions.openInNewWindow"),
            |w, t| {
                let ids = MailThread::parse(&str_of(t, "thread_id"));
                if let (Some(ids), Some(place)) = (ids, Place::in_list(t)) {
                    w.open_in_window(&ids, &str_of(t, "subject"), is_starred(t), place);
                }
            },
        ));
        open.push(select);
        let mut places = Vec::new();
        if self.core.offers("messages.saveRaw") {
            places.push(item(
                "document-save-symbolic",
                t("chat.actions.saveAsEml"),
                |w, t| w.save_threads(vec![t.clone()]),
            ));
        }
        if place.archivable {
            places.push(item(
                "folder-symbolic",
                t("threads.actions.archiveThread"),
                |w, t| w.do_to(t, None, Deed::Archive),
            ));
        }
        if place.spammable {
            places.push(item(
                "mail-mark-junk-symbolic",
                t("threads.actions.markAsSpam"),
                |w, t| w.mark_spam(t, None),
            ));
        }
        for (icon, text, copy) in [
            ("go-jump-symbolic", t("threads.actions.moveTo"), false),
            ("edit-copy-symbolic", t("threads.actions.copyTo"), true),
        ] {
            let (w, thread, ids) = (Rc::downgrade(self), thread.clone(), ids.clone());
            places.push(Item::more(icon, text, move |menu| {
                let Some(up) = w.upgrade() else {
                    return gtk::Box::default().upcast();
                };
                let (w, thread) = (w.clone(), thread.clone());
                up.folder_page(menu, &ids, copy, move |to| {
                    if let Some(w) = w.upgrade() {
                        w.do_to(&thread, None, Deed::Place(to));
                    }
                })
            }));
        }
        let delete = if str_of(thread, "folder_role") == "drafts" {
            t("chat.actions.discardDraft")
        } else if place.delete_is_final {
            t("threads.actions.deleteForever")
        } else {
            t("threads.actions.moveToTrash")
        };
        let gone = item("user-trash-symbolic", delete, |w, t| {
            w.do_to(t, None, Deed::Delete)
        });
        vec![marks, open, places, vec![gone.danger()]]
    }

    /// Do one thing to one conversation, from its menu or from the button
    /// `from` where it is shown.
    fn do_to(self: &Rc<Self>, thread: &Value, from: Option<gtk::Widget>, deed: Deed) {
        let (w, thread) = (self.clone(), thread.clone());
        glib::spawn_future_local(async move {
            let place = Place::in_list(&thread);
            let for_good = place.is_some_and(|place| place.delete_is_final);
            if matches!(deed, Deed::Delete) && for_good {
                // Which one, as it may not be the one open.
                let body = format!(
                    "{}\n\n{}",
                    task_title(&thread),
                    t("chat.deleteConversationForeverText")
                );
                if !ask::confirm(
                    &w.front(),
                    t("threads.actions.deleteForever"),
                    &body,
                    t("buttons.delete"),
                    true,
                )
                .await
                {
                    return;
                }
            }
            if let Some(mark) = deed.mark() {
                w.mark(&thread, mark).await;
                return;
            }
            let (method, params) = deed.call(&thread);
            if deed.takes_away() {
                let done = match &deed {
                    Deed::Archive => t("notification.archivedTitle").to_string(),
                    Deed::Place(to) => tf("common.movedTo", &[("place", &to.path)]),
                    _ if for_good => tf("mail.toast.deletedCount", &[("count", &1)]),
                    _ => t("mail.toast.threadMovedToTrash").to_string(),
                };
                if let Some(ids) = MailThread::parse(&str_of(&thread, "thread_id")) {
                    w.take_away(&ids, from.as_ref(), method, params, &done)
                        .await;
                }
                return;
            }
            match (w.core.call(method, params).await, &deed) {
                (Err(err), _) => w.say(&plain(&err)),
                (Ok(result), Deed::Place(to)) => w.say(&match nothing_done(&result) {
                    None => tf("common.copiedTo", &[("place", &to.path)]),
                    Some(why) => because(t("mail.toast.copyFailed"), &why),
                }),
                _ => {}
            }
            w.clone().reload_quiet();
        });
    }

    /// Mark a conversation or a feed. It looks so at once, and as it was again
    /// if the server refuses. Whether it took.
    pub async fn mark(self: &Rc<Self>, thread: &Value, mark: Mark) -> bool {
        let result = self.try_mark(thread, mark).await;
        if let Err(err) = &result {
            self.say(&plain(err));
        }
        result.is_ok()
    }

    /// The same, and why it didn't take, which is left to say.
    pub async fn try_mark(self: &Rc<Self>, thread: &Value, mark: Mark) -> Result<(), String> {
        let (method, params) = Deed::from(mark).call(thread);
        let ticket = self.show_marks(std::slice::from_ref(thread), mark)[0];
        self.mark_turn(ticket).await;
        let result = self.core.call(method, params).await;
        self.board.marks.end(ticket, result.is_ok());
        self.marks_ended(&[]);
        result.map(drop)
    }

    /// The same, from a button that doesn't wait for it.
    pub fn mark_thread(self: &Rc<Self>, thread: &Value, mark: Mark) {
        self.do_to(thread, None, Deed::from(mark));
    }

    pub fn mark_spam(self: &Rc<Self>, thread: &Value, from: Option<gtk::Widget>) {
        let (w, thread) = (self.clone(), thread.clone());
        glib::spawn_future_local(async move {
            let account = str_of(&thread, "account_id");
            let params = json!({ "account": account, "refresh": false });
            let listed = match w.core.call("folders.list", params).await {
                Ok(listed) => listed["folders"].as_array().cloned().unwrap_or_default(),
                Err(err) => return w.say(&plain(&err)),
            };
            match folders::for_role(&listed, "junk") {
                Some(folder) => w.do_to(
                    &thread,
                    from,
                    Deed::Place(Destination {
                        account,
                        folder,
                        path: t("folders.roles.junk").to_string(),
                        copy: false,
                    }),
                ),
                None => w.say(t("sync.status.folderNotFound")),
            }
        });
    }

    /// Archive, move or delete a conversation, close where it is shown, and
    /// offer the way back. It is gone at once, and back in its list if the
    /// server refuses. The one next to it in the list opens in its place,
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
        let id = ids.thread_id();
        if self.board.marks.is_leaving(&id) {
            return;
        }
        if let Some(from) = from {
            // Not asked for twice, while the next one loads in its place.
            from.set_sensitive(false);
        }
        let row = self.listed_as(&id).unwrap_or_else(
            || json!({ "thread_id": id, "account_id": ids.account, "folder_id": ids.folder }),
        );
        // The next one is found by the place of this one in the list.
        let reused = self.move_on(&id);
        let ticket = self.show_leaving(&[row])[0];
        let preview = self.preview.page().filter(|_| reused);
        self.close_leaving(std::slice::from_ref(&id), preview.as_ref());
        if let Some(from) = from {
            self.close_beside_with(from);
        }
        self.mark_turn(ticket).await;
        let result = match self.core.call(method, params).await {
            Ok(result) => match nothing_done(&result) {
                None => Ok(result),
                Some(why) => Err(why.to_string()),
            },
            Err(err) => Err(plain(&err)),
        };
        let took = result.is_ok();
        self.board.marks.end(ticket, took);
        match result {
            Ok(result) => match way_back(ids, &result) {
                Some(back) => self.say_with_undo(done, vec![back]),
                None => self.say(done),
            },
            Err(why) => {
                if let Some(from) = from {
                    from.set_sensitive(true);
                }
                self.put_back(&[id]);
                self.say(&why);
            }
        }
        // A board may show Trash beside it; no search of the list looks there.
        if took && (self.on_board() || !method.ends_with(".delete")) {
            self.search_is_stale(true);
        }
        self.marks_ended(&[]);
    }

    /// The conversation `id` as a list on screen has it.
    pub(super) fn listed_as(&self, id: &str) -> Option<Value> {
        let is_it = |thread: &&Value| str_of(thread, "thread_id") == id;
        let listed = self.threads.borrow().iter().find(is_it).cloned();
        listed.or_else(|| {
            let lists = self.board_lists();
            let mut all = lists.iter().flat_map(|(_, threads)| threads);
            all.find(is_it).cloned()
        })
    }

    /// Close where the conversations `ids` are shown, but for `but`, and don't
    /// show one of them that is still loading.
    pub(super) fn close_leaving(&self, ids: &[String], but: Option<&adw::TabPage>) {
        let loading = self.open_thread_id.borrow().clone();
        if loading.is_some_and(|loading| ids.contains(&loading)) {
            self.drop_pick();
        }
        // The tab may still show one that left before, for one of these.
        self.close_tabs_but(but, |open| {
            ids.iter().any(|id| id == open) || self.board.marks.is_leaving(open)
        });
    }

    /// Show the conversation next to `id` in the tab that follows the list,
    /// where that one shows `id` in front, or is about to. Whether that tab goes
    /// on to it.
    fn move_on(self: &Rc<Self>, id: &str) -> bool {
        let loading = self.open_thread_id.borrow().as_deref() == Some(id);
        let page = self.preview.page().filter(|page| {
            (loading || page.keyword().is_some_and(|open| open == id))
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
        // Nor a chat, which would be read by it, or a person.
        threads.retain(|thread| !is_no_thread(thread));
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

    /// `back` moves each conversation where it was.
    fn say_with_undo(self: &Rc<Self>, text: &str, back: Vec<Value>) {
        let w = Rc::downgrade(self);
        // A window of its own closed with the conversation.
        self.offer_undo(&self.toasts, text, move || {
            let Some(w) = w.upgrade() else { return };
            let back = back.clone();
            glib::spawn_future_local(async move {
                for back in back {
                    let failed = match w.core.call("mail.move", back).await {
                        Ok(result) => nothing_done(&result).map(str::to_string),
                        Err(err) => Some(err),
                    };
                    if let Some(why) = failed {
                        w.say(&because(t("notification.undoFailed"), &why));
                        break;
                    }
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
            .button_label(t("buttons.undo"))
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

/// Where the keyboard goes as the conversation `id` leaves `shown`: the one
/// next to it, if that stays in `threads`.
pub fn focus_after(shown: &[Value], threads: &[Value], id: &str) -> Option<String> {
    let next = str_of(&shown[next_to(shown, id)?], "thread_id");
    threads
        .iter()
        .any(|thread| str_of(thread, "thread_id") == next)
        .then_some(next)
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

/// Give a widget the keyboard back. Text would be selected whole by that: what
/// was picked in it stays as it is.
fn focus_again(widget: &gtk::Widget) {
    if let Some(text) = widget.downcast_ref::<gtk::Text>() {
        text.grab_focus_without_selecting();
        return;
    }
    let label = widget.downcast_ref::<gtk::Label>();
    let picked = label.and_then(|label| label.selection_bounds());
    widget.grab_focus();
    if let Some(label) = label {
        let (start, end) = picked.unwrap_or_default();
        label.select_region(start, end);
    }
}

/// Put `popover` over `over`, pointing at `spot`, until it is closed. The
/// keyboard goes back to where it was.
pub fn show_over(over: &gtk::Box, spot: &gdk::Rectangle, popover: &gtk::Popover) {
    let before = over
        .root()
        .and_then(|root| root.focus())
        .map(|focus| focus.downgrade());
    MENUS_SHOWN.set(MENUS_SHOWN.get() + 1);
    popover.set_parent(over);
    popover.set_pointing_to(Some(spot));
    popover.connect_closed(move |popover| {
        if let Some(before) = before.as_ref().and_then(|before| before.upgrade()) {
            focus_again(&before);
        }
        let popover = popover.clone();
        // The window, or the popover the menu was opened in.
        let under = popover.parent().and_then(|over| over.native());
        let next = under
            .as_ref()
            .and_then(|under| held_at(under, gdk::ModifierType::BUTTON3_MASK));
        // What was picked in it still has to run.
        glib::idle_add_local_once(move || {
            popover.unparent();
            if let (Some(under), Some((x, y))) = (under, next) {
                press_right(&under, x, y);
            }
        });
    });
}

/// Where in `under` a button of the mouse is held down, if it is.
pub fn held_at(under: &gtk::Native, button: gdk::ModifierType) -> Option<(f64, f64)> {
    let pointer = under.display().default_seat()?.pointer()?;
    let (x, y, held) = under.surface()?.device_position(&pointer)?;
    let (left, top) = under.surface_transform();
    held.contains(button).then_some((x - left, y - top))
}

/// Do what a right click at a place in `under` does. GTK keeps the one that
/// closes a menu to itself, where it is to open the menu of what it is on.
fn press_right(under: &gtk::Native, x: f64, y: f64) {
    let mut at = under.pick(x, y, gtk::PickFlags::DEFAULT);
    let shown = MENUS_SHOWN.get();
    while let Some(widget) = at {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let clicks: Vec<gtk::GestureClick> = widget
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|one| one.ok().and_downcast::<gtk::GestureClick>())
            .filter(|click| click.button() == gdk::BUTTON_SECONDARY)
            .collect();
        if let Some(point) = under.compute_point(&widget, &point) {
            for click in clicks {
                let (x, y) = (f64::from(point.x()), f64::from(point.y()));
                click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
                if MENUS_SHOWN.get() != shown {
                    return;
                }
            }
        }
        at = widget.parent();
    }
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
    fn the_keyboard_goes_to_the_next_one_that_stays() {
        let (shown, left) = (threads(&["a", "b", "c"]), threads(&["a", "c"]));
        assert_eq!(focus_after(&shown, &left, "b").as_deref(), Some("c"));
        // Another folder's mail is no place to go on in.
        assert_eq!(focus_after(&shown, &threads(&["x", "y"]), "b"), None);
        assert_eq!(focus_after(&threads(&["a"]), &[], "a"), None);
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
        assert_eq!(nothing_done(&archived), Some("Already archived"));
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
