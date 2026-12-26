//! Finding words in an open chat, and going from one message with them to the
//! next, from the newest one up.

use super::chat_pane::Pane;
use super::{Window, label};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

const PAUSE: u32 = 250;
/// How long after something changed in the chat it is looked through again.
const AGAIN: Duration = Duration::from_secs(1);

pub struct ChatSearch {
    pane: Weak<Pane>,
    root: gtk::Box,
    entry: gtk::SearchEntry,
    count: gtk::Label,
    up: gtk::Button,
    down: gtk::Button,
    /// The messages found, newest first, and whether there are more.
    hits: RefCell<Vec<i64>>,
    more: Cell<bool>,
    current: Cell<i64>,
    /// Counts the searches: only the last one's answer matters.
    turn: Cell<u64>,
    /// The words last answered. What comes in later must not move the chat.
    answered: RefCell<String>,
    waiting: Cell<bool>,
}

/// The hit `step` further up from `current`, around the ends. The newest one
/// where none is current.
fn next_hit(hits: &[i64], current: i64, step: isize) -> Option<i64> {
    let at = hits.iter().position(|id| *id == current);
    let next = at.map_or(0, |at| {
        (at as isize + step).rem_euclid(hits.len() as isize) as usize
    });
    hits.get(next).copied()
}

/// Which of the hits is shown, and how many there are.
fn counted(hits: &[i64], current: i64, more: bool) -> String {
    let at = hits.iter().position(|id| *id == current);
    let more = if more { "+" } else { "" };
    format!("{}/{}{more}", at.map_or(0, |at| at + 1), hits.len())
}

impl ChatSearch {
    pub fn new(pane: Weak<Pane>) -> Rc<ChatSearch> {
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Search in this chat")
            .search_delay(PAUSE)
            .hexpand(true)
            .build();
        let count = label("", &["caption", "dim-label", "numeric"]);
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .build()
        };
        let up = button("go-up-symbolic", "Previous Match");
        let down = button("go-down-symbolic", "Next Match");
        let close = button("window-close-symbolic", "Close");
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.add_css_class("chat-search");
        root.set_visible(false);
        root.append(&entry);
        root.append(&count);
        root.append(&up);
        root.append(&down);
        root.append(&close);
        let this = Rc::new(ChatSearch {
            pane,
            root,
            entry: entry.clone(),
            count,
            up: up.clone(),
            down: down.clone(),
            hits: RefCell::default(),
            more: Cell::new(false),
            current: Cell::new(0),
            turn: Cell::new(0),
            answered: RefCell::default(),
            waiting: Cell::new(false),
        });
        let run = |run: fn(&Rc<ChatSearch>)| {
            let weak = Rc::downgrade(&this);
            move || {
                if let Some(this) = weak.upgrade() {
                    run(&this);
                }
            }
        };
        let typed = run(ChatSearch::look);
        entry.connect_search_changed(move |_| typed());
        let closing = run(ChatSearch::close);
        close.connect_clicked(move |_| closing());
        let closing = run(ChatSearch::close);
        entry.connect_stop_search(move |_| closing());
        let older = run(|this| this.step(1));
        up.connect_clicked(move |_| older());
        let older = run(|this| this.step(1));
        entry.connect_activate(move |_| older());
        let newer = run(|this| this.step(-1));
        down.connect_clicked(move |_| newer());
        let newer = run(|this| this.step(-1));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, held| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            if !enter || !held.contains(gdk::ModifierType::SHIFT_MASK) {
                return glib::Propagation::Proceed;
            }
            newer();
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        this.show();
        this
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn open(&self) {
        self.root.set_visible(true);
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
    }

    pub fn close(self: &Rc<Self>) {
        if !self.root.is_visible() {
            return;
        }
        self.root.set_visible(false);
        self.entry.set_text("");
        self.forget();
        if let Some(pane) = self.pane.upgrade()
            && let Some(composer) = pane.composer.borrow().as_ref()
        {
            composer.focus();
        }
    }

    fn forget(&self) {
        self.turn.set(self.turn.get() + 1);
        self.answered.take();
        self.hits.take();
        self.more.set(false);
        self.current.set(0);
        self.show();
    }

    fn query(&self) -> String {
        self.entry.text().trim().to_string()
    }

    /// The messages were read again: what was found may be gone, and there
    /// may be more.
    pub fn changed(self: &Rc<Self>) {
        if self.answered.borrow().is_empty() || self.waiting.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(AGAIN, move || {
            if let Some(this) = weak.upgrade() {
                this.waiting.set(false);
                if !this.answered.borrow().is_empty() {
                    this.look();
                }
            }
        });
    }

    // feature: chat.search
    fn look(self: &Rc<Self>) {
        let query = self.query();
        let Some(pane) = self.pane.upgrade().filter(|_| !query.is_empty()) else {
            return self.forget();
        };
        let Some(w) = pane.window() else { return };
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let params = json!({
            "account_id": pane.key.0, "chat_id": pane.key.1, "query": query,
        });
        let this = self.clone();
        glib::spawn_future_local(async move {
            let found = w.core.call("chat.search", params).await;
            if this.turn.get() == turn {
                this.found(&w, query, found);
            }
        });
    }

    fn found(
        self: &Rc<Self>,
        w: &Rc<Window>,
        query: String,
        found: Result<serde_json::Value, String>,
    ) {
        let found = match found {
            Ok(found) => found,
            Err(err) => {
                self.forget();
                return w.say(&err);
            }
        };
        let hits = found["hits"].as_array().into_iter().flatten();
        let hits: Vec<i64> = hits.filter_map(|hit| hit["message_id"].as_i64()).collect();
        self.more.set(found["more"] == true);
        let first = self.answered.replace(query.clone()) != query;
        // More letters of the same word can still be in the same message.
        let stays = hits.contains(&self.current.get());
        self.hits.replace(hits);
        self.show();
        if first && !stays {
            self.current.set(0);
            self.step(1);
        }
    }

    fn step(&self, step: isize) {
        let next = next_hit(&self.hits.borrow(), self.current.get(), step);
        if let (Some(next), Some(pane)) = (next, self.pane.upgrade()) {
            self.current.set(next);
            pane.go_to(next);
        }
        self.show();
    }

    fn show(&self) {
        let hits = self.hits.borrow();
        let asked = !self.answered.borrow().is_empty();
        self.count.set_label(&if asked {
            counted(&hits, self.current.get(), self.more.get())
        } else {
            String::new()
        });
        for button in [&self.up, &self.down] {
            button.set_sensitive(!hits.is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_around_the_messages_found() {
        let hits = [30, 20, 10];
        assert_eq!(next_hit(&hits, 0, 1), Some(30));
        assert_eq!(next_hit(&hits, 30, 1), Some(20));
        assert_eq!(next_hit(&hits, 10, 1), Some(30));
        assert_eq!(next_hit(&hits, 30, -1), Some(10));
        assert_eq!(next_hit(&[], 30, 1), None);
        assert_eq!(counted(&hits, 20, true), "2/3+");
        assert_eq!(counted(&[], 20, false), "0/0");
    }
}
