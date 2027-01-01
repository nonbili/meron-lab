//! What the window shows in its main part, a mailbox, a board, the chats or
//! the full calendar, kept on this computer for the next launch.

use super::{Mailbox, Window, is_feeds, str_of};
use crate::here::PLACE;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The place every launch starts at.
fn start() -> Value {
    json!({ "view": "mail", "id": "", "calendar": false })
}

pub struct Place {
    /// The place last seen.
    last: RefCell<Value>,
    /// Whether the place of the last launch was gone back to.
    restored: Cell<bool>,
    /// The account of the chats to go back to once the core has started
    /// them, and whether with the calendar over them.
    chats: RefCell<Option<(String, bool)>>,
}

impl Default for Place {
    fn default() -> Place {
        Place {
            last: RefCell::new(start()),
            restored: Cell::new(false),
            chats: RefCell::default(),
        }
    }
}

impl Window {
    fn place(&self) -> Value {
        let calendar = self.on_calendar();
        let (view, id) = if self.board_open() {
            let board = self.shown_board().unwrap_or_default();
            ("board", str_of(&board, "id"))
        } else if self.on_chats() || (calendar && *self.before_calendar.borrow() == "chats") {
            ("chats", self.chats.account.borrow().clone())
        } else {
            match &*self.mailbox.borrow() {
                Mailbox::Unified => ("mail", String::new()),
                Mailbox::View { id, .. } => ("view", id.clone()),
                Mailbox::Account { id, .. } => ("account", id.clone()),
            }
        };
        json!({ "view": view, "id": id, "calendar": calendar })
    }

    /// Keep what the window shows for the next launch, if that changed. The
    /// place it starts at is not kept over that of the last launch.
    pub fn keep_place(&self) {
        let now = self.place();
        if *self.place.last.borrow() == now {
            return;
        }
        self.place.last.replace(now.clone());
        // Someone went somewhere: nothing brings the last launch's place back
        // over that, even once they return to where it starts.
        self.place.restored.set(true);
        self.place.chats.take();
        if let Err(err) = self.here.set(PLACE, now) {
            eprintln!("meron-gnome: cannot save what the window shows: {err}");
        }
    }

    /// Go back to what the last launch showed, once the accounts, settings
    /// and boards are read, unless the user went somewhere meanwhile.
    pub fn restore_place(self: &Rc<Self>) {
        if self.place.restored.replace(true) || self.place() != start() {
            return;
        }
        let kept = self.here.get(PLACE);
        let id = str_of(&kept, "id");
        let calendar = kept["calendar"] == true;
        match kept["view"].as_str() {
            Some("board") => {
                // A board gone since, or never stored, has the first one
                // shown for it.
                let board = self
                    .board_of(&id)
                    .or_else(|| self.board.boards.borrow().first().cloned());
                if let Some(board) = board {
                    self.show_board_of(&str_of(&board, "id"));
                }
            }
            Some("chats") => {
                self.place.chats.replace(Some((id, calendar)));
                return self.restore_chats();
            }
            Some("view") => {
                if let Some(view) = self.view_of(&id) {
                    let name = str_of(&view, "name");
                    self.restore_mailbox(Mailbox::View { id, name });
                }
            }
            Some("account") if !self.prefs.hides(&id) => {
                let account = {
                    let accounts = self.accounts.borrow();
                    accounts.iter().find(|one| str_of(one, "id") == id).cloned()
                };
                if let Some(account) = account {
                    self.restore_mailbox(Mailbox::Account {
                        id,
                        name: crate::account_name(&account),
                        feeds: is_feeds(&account),
                    });
                }
            }
            _ => {}
        }
        if calendar && self.prefs.calendar() {
            self.open_full_calendar();
        }
    }

    /// Its mail is loaded as the accounts just read are shown.
    fn restore_mailbox(self: &Rc<Self>, mailbox: Mailbox) {
        self.mailbox.replace(mailbox);
        self.account_folders.replace(None);
        self.render_folders();
    }

    /// Go back to the chats as soon as there are any, unless the user went
    /// somewhere meanwhile.
    pub fn restore_chats(self: &Rc<Self>) {
        if self.chats.accounts.borrow().is_empty() {
            return;
        }
        let Some((id, calendar)) = self.place.chats.take() else {
            return;
        };
        if self.place() != start() {
            return;
        }
        let known = {
            let accounts = self.chats.accounts.borrow();
            accounts.iter().any(|account| str_of(account, "id") == id)
        };
        self.show_chats_of(if known { &id } else { "" });
        if calendar && self.prefs.calendar() {
            self.open_full_calendar();
        }
    }
}
