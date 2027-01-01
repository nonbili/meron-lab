//! Filling a list of mail again: rows of what didn't change stay, so the list
//! keeps its place and the keyboard's as mail comes in.

use super::{Mailbox, Window, chat_sources, str_of, triage};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What the rows of each list were drawn by, besides their mail.
#[derive(Default)]
pub struct Looks(RefCell<Vec<(glib::WeakRef<gtk::ListBox>, String)>>);

impl Looks {
    /// Whether `list` was last drawn by `look`, which it is from now on.
    fn stays(&self, list: &gtk::ListBox, look: String) -> bool {
        let mut looks = self.0.borrow_mut();
        looks.retain(|(of, _)| of.upgrade().is_some());
        let known = looks
            .iter_mut()
            .find(|(of, _)| of.upgrade().as_ref() == Some(list));
        match known {
            Some((_, before)) => std::mem::replace(before, look.clone()) == look,
            None => {
                looks.push((list.downgrade(), look));
                false
            }
        }
    }
}

/// For each of `threads`, the row among those of `shown` that can stay for it:
/// as many as are in the same order. A chat's row tells more than the chat
/// does, so it is always drawn again.
fn staying(shown: &[Value], threads: &[Value]) -> Vec<Option<usize>> {
    let key = |thread: &Value| (str_of(thread, "account_id"), str_of(thread, "thread_id"));
    let places: HashMap<_, _> = shown
        .iter()
        .enumerate()
        .map(|(at, thread)| (key(thread), at))
        .collect();
    let same: Vec<Option<usize>> = threads
        .iter()
        .map(|thread| {
            let at = *places.get(&key(thread))?;
            (shown[at] == *thread && !chat_sources::is_chat(thread)).then_some(at)
        })
        .collect();
    // The longest run of them that only goes down: `ends` has, by length, the
    // one each run ends with, and `before` what comes before each.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; threads.len()];
    for (at, place) in same.iter().enumerate() {
        if place.is_none() {
            continue;
        }
        let length = ends.partition_point(|end| same[*end] < *place);
        before[at] = length.checked_sub(1).map(|last| ends[last]);
        match ends.get_mut(length) {
            Some(end) => *end = at,
            None => ends.push(at),
        }
    }
    let mut stay = vec![None; threads.len()];
    let mut next = ends.last().copied();
    while let Some(at) = next {
        stay[at] = same[at];
        next = before[at];
    }
    stay
}

/// How much of the list's height a row takes.
fn height(row: &gtk::ListBoxRow, width: i32) -> f64 {
    let (_, natural, _, _) = row.measure(gtk::Orientation::Vertical, width);
    f64::from(natural)
}

/// Give `row` the keyboard with its list staying where it is scrolled to. The
/// list would scroll to it, and for a row just made that is to the list's top:
/// it has no place yet.
pub fn focus_in_place(row: &gtk::ListBoxRow) {
    let view = row
        .ancestor(gtk::Viewport::static_type())
        .and_downcast::<gtk::Viewport>();
    let Some(view) = view else {
        row.grab_focus();
        return;
    };
    let scroll = view.vadjustment();
    let at = scroll.as_ref().map(|scroll| scroll.value());
    let follows = view.is_scroll_to_focus();
    view.set_scroll_to_focus(false);
    row.grab_focus();
    view.set_scroll_to_focus(follows);
    // Set even to what it is, it would stop a scroll under way.
    if let (Some(scroll), Some(at)) = (scroll, at)
        && scroll.value() != at
    {
        scroll.set_value(at);
    }
}

/// Give `row` the keyboard and scroll to it, once it has its place if it was
/// just made.
fn focus_and_show(row: &gtk::ListBoxRow) {
    if row.height() > 0 {
        row.grab_focus();
        return;
    }
    focus_in_place(row);
    row.add_tick_callback(|row, _| {
        if row.height() == 0 {
            return glib::ControlFlow::Continue;
        }
        let view = row
            .ancestor(gtk::Viewport::static_type())
            .and_downcast::<gtk::Viewport>();
        // The user may have gone elsewhere meanwhile.
        if let Some(view) = view.filter(|_| row.is_focus()) {
            view.scroll_to(row, None);
        }
        glib::ControlFlow::Break
    });
}

impl Window {
    /// Put `threads` in `list` in place of `shown`, what it held. The open
    /// thread stays selected, and the row the keyboard was on keeps focus, so
    /// a refresh as mail comes in doesn't throw the user off. Gives where the
    /// rows are that were made for it.
    pub fn fill_list(
        self: Rc<Self>,
        list: &gtk::ListBox,
        shown: &[Value],
        threads: &[Value],
    ) -> Vec<usize> {
        let rows: Vec<gtk::ListBoxRow> =
            (0..).map_while(|index| list.row_at_index(index)).collect();
        let look = self.rows_look(list);
        let stays = self.looks.stays(list, look) && rows.len() == shown.len();
        let stay = if stays {
            staying(shown, threads)
        } else {
            vec![None; threads.len()]
        };

        let focused = list
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .and_then(|row| shown.get(row.index() as usize))
            .map(|thread| str_of(thread, "thread_id"));
        let is_there = |id: &String| threads.iter().any(|one| str_of(one, "thread_id") == *id);
        // Taken away, the one next to it is worked on.
        let (focused, moves) = match focused {
            Some(id) if !is_there(&id) => (triage::focus_after(shown, threads, &id), true),
            focused => (focused, false),
        };

        // What is at the top of the view stays there, unless that is the
        // list's own top, where what is new shows.
        let view = list
            .ancestor(gtk::Viewport::static_type())
            .and_downcast::<gtk::Viewport>();
        let scroll = view.as_ref().and_then(|view| view.vadjustment());
        let scroll = scroll.filter(|scroll| scroll.value() > 0.0);
        let anchor = view.as_ref().filter(|_| scroll.is_some()).and_then(|view| {
            let in_view = |row: &gtk::ListBoxRow| {
                row.compute_bounds(view)
                    .is_some_and(|bounds| bounds.y() + bounds.height() > 0.0)
            };
            stay.iter()
                .enumerate()
                .filter_map(|(at, old)| Some((at, (*old)?)))
                .find(|(_, old)| in_view(&rows[*old]))
        });
        let width = list.width();
        let mut moved = 0.0;

        // Giving the keyboard back to a row out of view would scroll to it.
        if let Some(view) = &view {
            view.set_scroll_to_focus(false);
        }
        let mut kept = vec![false; rows.len()];
        for old in stay.iter().flatten() {
            kept[*old] = true;
        }
        if !kept.contains(&true) {
            list.remove_all();
        } else {
            for (old, row) in rows.iter().enumerate().filter(|(old, _)| !kept[*old]) {
                if anchor.is_some_and(|(_, top)| old < top) {
                    moved -= height(row, width);
                }
                list.remove(row);
            }
        }

        let open = self.open_thread_id.borrow().clone();
        let mixed = self.mixes_accounts(list);
        let mut made = Vec::new();
        let mut selected = false;
        let mut focus = None;
        for (at, thread) in threads.iter().enumerate() {
            let id = str_of(thread, "thread_id");
            let row = match stay[at] {
                Some(old) => rows[old].clone(),
                None => {
                    let row = self.clone().thread_row(thread, mixed);
                    list.insert(&row, at as i32);
                    if anchor.is_some_and(|(top, _)| at < top) {
                        moved += height(&row, width);
                    }
                    made.push(at);
                    row
                }
            };
            if open.as_deref() == Some(id.as_str()) {
                list.select_row(Some(&row));
                selected = true;
            }
            if focused.as_deref() == Some(id.as_str()) {
                focus = Some(row);
            }
        }
        if !selected {
            list.unselect_all();
        }
        if let Some(row) = focus.as_ref().filter(|_| !moves) {
            focus_in_place(row);
        }
        if let Some(view) = &view {
            view.set_scroll_to_focus(true);
        }
        if let Some(row) = focus.filter(|_| moves) {
            focus_and_show(&row);
        }
        if let Some(scroll) = scroll.filter(|_| moved != 0.0) {
            // The list has its new height only once it is drawn.
            scroll.set_upper(scroll.upper().max(scroll.upper() + moved));
            scroll.set_value(scroll.value() + moved);
        }
        self.follow_picks(list, threads);
        self.follow_menu(list, threads);
        made
    }

    /// Whether the rows of `list` tell whose they are.
    fn mixes_accounts(&self, list: &gtk::ListBox) -> bool {
        list.has_css_class("kanban-list")
            || !matches!(&*self.mailbox.borrow(), Mailbox::Account { .. })
    }

    /// What rows are drawn by besides their mail: with another of it, all of
    /// them are drawn again.
    fn rows_look(&self, list: &gtk::ListBox) -> String {
        let mixed = self.mixes_accounts(list);
        let colors: Vec<String> = self
            .accounts
            .borrow()
            .iter()
            .map(|account| format!("{}={}", account["id"], account["color"]))
            .collect();
        format!(
            "{mixed} {} {} {} {} {:?} {}",
            self.prefs.avatars(),
            self.prefs.preview_line(),
            self.pictures.are_on(),
            // Dates are said by how long ago they were.
            chrono::Local::now().date_naive(),
            crate::region::formats(),
            colors.join(" "),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mail(id: &str, unread: u64) -> Value {
        json!({ "account_id": "a", "thread_id": id, "unread_count": unread })
    }

    #[test]
    fn rows_of_what_did_not_change_stay() {
        let shown = [mail("1", 0), mail("2", 1), mail("3", 0)];
        assert_eq!(staying(&shown, &shown), [Some(0), Some(1), Some(2)]);
        // A new one on top, and one read meanwhile.
        let threads = [mail("0", 1), mail("1", 0), mail("2", 0), mail("3", 0)];
        assert_eq!(staying(&shown, &threads), [None, Some(0), None, Some(2)]);
        // One gone, and more read on.
        let threads = [mail("1", 0), mail("3", 0), mail("4", 0)];
        assert_eq!(staying(&shown, &threads), [Some(0), Some(2), None]);
        assert_eq!(staying(&[], &shown), [None, None, None]);
    }

    #[test]
    fn one_that_moved_is_made_again_not_the_others() {
        let shown = [mail("1", 0), mail("2", 0), mail("3", 0), mail("4", 0)];
        let threads = [mail("4", 0), mail("1", 0), mail("2", 0), mail("3", 0)];
        let stay = staying(&shown, &threads);
        assert_eq!(stay, [None, Some(0), Some(1), Some(2)]);
        let threads = [mail("2", 0), mail("3", 0), mail("4", 0), mail("1", 0)];
        let stay = staying(&shown, &threads);
        assert_eq!(stay, [Some(1), Some(2), Some(3), None]);
    }
}
