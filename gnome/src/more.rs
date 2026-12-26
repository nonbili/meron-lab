//! Reading on at the end of a list of conversations: the pages after the
//! first, which the core has stored or gets from the server.

use super::str_of;
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How many messages the core is asked for at a time.
pub const PAGE: usize = 50;

/// How near its end, in pixels, a list reads on.
const NEAR: f64 = 600.0;

/// How many pages with nothing to show are read before the user is asked.
const EMPTY_PAGES: u32 = 4;

/// The way to the rest of one list.
pub struct Pager {
    /// The list, scrolled, and what is said below it.
    pub widget: gtk::Box,
    scroll: gtk::ScrolledWindow,
    foot: gtk::Stack,
    /// Where the next page starts, or empty at the end.
    cursor: RefCell<String>,
    /// How many pages the list has, for a redraw to read as many.
    pages: Cell<usize>,
    /// Which list it is: a page asked for before another took its place is
    /// not of it.
    round: Cell<u64>,
    loading: Cell<bool>,
    /// Goes on only when asked to: a page failed, or nothing seems to come.
    waits: Cell<bool>,
    empty: Cell<u32>,
    looking: Cell<bool>,
    read_on: RefCell<Option<Box<dyn Fn()>>>,
}

/// A page being read: where it starts, and of which list.
pub struct Reading {
    pub cursor: String,
    round: u64,
}

impl Pager {
    pub fn new(scroll: gtk::ScrolledWindow) -> Rc<Pager> {
        let spinner = adw::Spinner::new();
        spinner.set_size_request(20, 20);
        let again = gtk::Button::builder()
            .label("Load More")
            .halign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let foot = gtk::Stack::builder()
            .margin_top(6)
            .margin_bottom(6)
            .visible(false)
            .build();
        foot.add_named(&spinner, Some("loading"));
        foot.add_named(&again, Some("again"));
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.append(&scroll);
        widget.append(&foot);
        let pager = Rc::new(Pager {
            widget,
            scroll,
            foot,
            cursor: RefCell::default(),
            pages: Cell::new(1),
            round: Cell::new(0),
            loading: Cell::new(false),
            waits: Cell::new(false),
            empty: Cell::new(0),
            looking: Cell::new(false),
            read_on: RefCell::default(),
        });
        let on = |pager: &Rc<Pager>, run: fn(&Rc<Pager>)| {
            let pager: Weak<Pager> = Rc::downgrade(pager);
            move || {
                if let Some(pager) = pager.upgrade() {
                    run(&pager);
                }
            }
        };
        let end = pager.scroll.vadjustment();
        let look = on(&pager, Pager::look);
        end.connect_value_changed(move |_| look());
        // Its rows don't fill it.
        let look = on(&pager, Pager::look);
        end.connect_changed(move |_| look());
        let look = on(&pager, Pager::look);
        pager.scroll.connect_map(move |_| look());
        let press = on(&pager, |pager| {
            pager.waits.set(false);
            pager.empty.set(0);
            pager.go_on();
        });
        again.connect_clicked(move |_| press());
        pager
    }

    /// What reads the next page, which starts with [`Pager::begin`].
    pub fn connect(&self, read_on: impl Fn() + 'static) {
        self.read_on.replace(Some(Box::new(read_on)));
    }

    /// Another list takes the place of the one shown.
    pub fn restart(&self) {
        self.round.set(self.round.get() + 1);
        self.cursor.take();
        self.pages.set(1);
        self.loading.set(false);
        self.waits.set(false);
        self.empty.set(0);
        self.show_foot();
    }

    /// How many messages show the list again as far as it was read.
    pub fn limit(&self) -> usize {
        PAGE * self.pages.get()
    }

    pub fn has_more(&self) -> bool {
        !self.cursor.borrow().is_empty()
    }

    /// The list was read from its start, up to `next`.
    pub fn reread(self: &Rc<Self>, next: String) {
        self.cursor.replace(next);
        self.show_foot();
        self.look();
    }

    /// The next page to read, unless one is being read or there is none.
    pub fn begin(self: &Rc<Self>) -> Option<Reading> {
        if self.loading.get() || !self.has_more() {
            return None;
        }
        self.loading.set(true);
        // Counted now: a redraw meanwhile reads this page too.
        self.pages.set(self.pages.get() + 1);
        let round = self.round.get();
        // What is stored comes at once: only the server is waited for.
        let pager = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(pager) = pager.upgrade()
                && pager.round.get() == round
            {
                pager.show_foot();
            }
        });
        Some(Reading {
            cursor: self.cursor.borrow().clone(),
            round,
        })
    }

    /// Whether what was read goes below the list as it is now. If not, the
    /// list reads on from its new end.
    pub fn follows(self: &Rc<Self>, reading: &Reading) -> bool {
        let same = self.round.get() == reading.round && *self.cursor.borrow() == reading.cursor;
        if !same {
            self.end(reading);
        }
        same
    }

    /// Reading is over, whatever came of it.
    pub fn end(self: &Rc<Self>, reading: &Reading) {
        if self.round.get() == reading.round {
            self.loading.set(false);
            self.show_foot();
            self.look();
        }
    }

    /// The page was read, up to `next`, and added `count` conversations;
    /// `partly` if some of it couldn't be.
    pub fn grew(self: &Rc<Self>, reading: &Reading, next: String, count: usize, partly: bool) {
        // One that ends where it starts would be read forever.
        let next = if next == reading.cursor && !partly {
            String::new()
        } else {
            next
        };
        self.cursor.replace(next);
        let empty = if count == 0 { self.empty.get() + 1 } else { 0 };
        self.empty.set(empty);
        self.waits
            .set(empty >= EMPTY_PAGES || (count == 0 && partly));
        self.end(reading);
    }

    /// Whether the page is of the list as it is now, and not of one before.
    pub fn is_of(&self, reading: &Reading) -> bool {
        self.round.get() == reading.round
    }

    pub fn failed(self: &Rc<Self>, reading: &Reading) {
        if self.round.get() == reading.round {
            self.waits.set(true);
        }
        self.end(reading);
    }

    fn show_foot(&self) {
        let says = if self.loading.get() {
            Some("loading")
        } else if self.waits.get() && self.has_more() {
            Some("again")
        } else {
            None
        };
        if let Some(says) = says {
            self.foot.set_visible_child_name(says);
        }
        self.foot.set_visible(says.is_some());
    }

    /// See whether the end is near, once the rows have their places.
    fn look(self: &Rc<Self>) {
        if self.looking.replace(true) {
            return;
        }
        let pager = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(50), move || {
            let Some(pager) = pager.upgrade() else { return };
            pager.looking.set(false);
            let at = pager.scroll.vadjustment();
            if pager.scroll.is_mapped()
                && !pager.waits.get()
                && is_near_end(at.value(), at.page_size(), at.upper())
            {
                pager.go_on();
            }
        });
    }

    fn go_on(&self) {
        if !self.loading.get()
            && self.has_more()
            && let Some(read_on) = &*self.read_on.borrow()
        {
            read_on();
        }
    }
}

fn is_near_end(value: f64, page: f64, upper: f64) -> bool {
    page > 0.0 && value + page + NEAR >= upper
}

/// Whether some accounts or folders of a merged page couldn't be read.
pub fn is_partial(page: &Value) -> bool {
    let failures = &page["failures"];
    failures.as_array().is_some_and(|all| !all.is_empty())
        || failures.as_object().is_some_and(|all| !all.is_empty())
}

/// `list` with the conversations of its next page. One in both is shown once,
/// where its latest message is.
pub fn joined(mut list: Vec<Value>, page: Vec<Value>) -> Vec<Value> {
    let date = |thread: &Value| std::cmp::Reverse(thread["date"].as_i64().unwrap_or_default());
    let by_date = list.is_sorted_by_key(date);
    let mut known: HashSet<String> = list.iter().map(|one| str_of(one, "thread_id")).collect();
    list.extend(
        page.into_iter()
            .filter(|one| known.insert(str_of(one, "thread_id"))),
    );
    // Old mail the server got late, by an import say, belongs further up.
    if by_date {
        list.sort_by_key(date);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(rows: &[(&str, i64)]) -> Vec<Value> {
        let row = |(id, date): &(&str, i64)| json!({ "thread_id": id, "date": date });
        rows.iter().map(row).collect()
    }

    #[test]
    fn the_next_page_goes_below() {
        let joined = joined(list(&[("a", 9), ("b", 7)]), list(&[("b", 6), ("c", 5)]));
        assert_eq!(joined, list(&[("a", 9), ("b", 7), ("c", 5)]));
    }

    #[test]
    fn mail_that_came_late_goes_where_its_date_is() {
        let by_date = joined(list(&[("a", 9), ("b", 5)]), list(&[("c", 7), ("d", 4)]));
        assert_eq!(by_date, list(&[("a", 9), ("c", 7), ("b", 5), ("d", 4)]));
        // A list in another order keeps it.
        let other = joined(list(&[("a", 1), ("b", 5)]), list(&[("c", 7)]));
        assert_eq!(other, list(&[("a", 1), ("b", 5), ("c", 7)]));
    }

    #[test]
    fn a_list_reads_on_near_its_end() {
        assert!(!is_near_end(0.0, 800.0, 3000.0));
        assert!(is_near_end(1700.0, 800.0, 3000.0));
        // Too short to scroll.
        assert!(is_near_end(0.0, 800.0, 800.0));
        // Not laid out yet.
        assert!(!is_near_end(0.0, 0.0, 0.0));
    }

    #[test]
    fn a_page_says_what_it_lacks() {
        assert!(!is_partial(&json!({ "threads": [] })));
        assert!(!is_partial(&json!({ "failures": [] })));
        assert!(is_partial(&json!({ "failures": [{ "account_id": "a" }] })));
    }
}
