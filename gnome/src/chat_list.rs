//! The chats of one account or of all, in the place the mail list has: with
//! a search through their names and messages, the spaces they are in, and
//! those that wait for an answer. The chat picked opens beside it.

use super::chats::{self, ChatKey, key_of};
use super::i18n::{plain, t, tf};
use super::{Card, Window, ask, label, scrolled, str_of};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long typing has to pause before the messages are searched.
const PAUSE: Duration = Duration::from_millis(250);

/// A row of the list.
#[derive(Clone, PartialEq)]
enum Item {
    /// Stands for all the chats that wait for an answer, and opens their list.
    Requests(Vec<Value>),
    Chat(Value),
    /// A message the search found.
    Hit(Value),
}

impl Item {
    /// Whether both are the same chat or message, whatever is new in it.
    fn is(&self, other: &Item) -> bool {
        match (self, other) {
            (Item::Requests(_), Item::Requests(_)) => true,
            (Item::Chat(one), Item::Chat(other)) => key_of(one) == key_of(other),
            (Item::Hit(one), Item::Hit(other)) => ["account_id", "message_id"]
                .iter()
                .all(|key| one[key] == other[key]),
            _ => false,
        }
    }
}

/// What a row says besides its item: whether somebody is typing, and the day it
/// was drawn on and how dates are written, which its date goes by.
type Beside = (bool, chrono::NaiveDate, crate::region::Formats);

pub struct ListView {
    pub root: gtk::Overlay,
    pub split: adw::NavigationSplitView,
    pub back: gtk::Button,
    pub search: gtk::SearchEntry,
    title: gtk::Label,
    up: gtk::Button,
    join: gtk::Button,
    archive: gtk::Button,
    /// The spaces, one of which can be picked.
    spaces: adw::WrapBox,
    /// What the accounts have to say.
    notices: gtk::Box,
    list: gtk::ListBox,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    /// Holds the open chat.
    pub place: gtk::Stack,
    /// Whether the archived chats are listed.
    pub archived: Cell<bool>,
    /// Whether only the chats that wait for an answer are.
    requests: Cell<bool>,
    /// The space whose chats are listed.
    space: RefCell<Option<ChatKey>>,
    hits: RefCell<Vec<Value>>,
    /// Counts the searches: only the last one's answer matters.
    searched: Cell<u64>,
    /// Whether the last one waits, or its answer is on its way.
    searching: Cell<bool>,
    /// What had changed when the last one began.
    searched_at: Cell<u64>,
    pub open: RefCell<Option<ChatKey>>,
    /// The rows as drawn: unchanged, they aren't drawn again.
    drawn: RefCell<Vec<(Item, Beside)>>,
    /// The chat a menu is open for, and the menu.
    menu_of: RefCell<Option<(ChatKey, glib::WeakRef<gtk::Popover>)>>,
    /// The same for the spaces and what the accounts say, whose buttons would
    /// miss a click if they were drawn anew under the pointer.
    drawn_spaces: RefCell<Option<Value>>,
    drawn_notices: RefCell<Option<Value>>,
}

impl ListView {
    /// Mark the row of the chat whose menu is open, and no other.
    fn follow_menu(&self) {
        let of = self.menu_of.borrow();
        let key = of.as_ref().map(|(key, _)| key);
        for (at, (item, _)) in self.drawn.borrow().iter().enumerate() {
            let Some(row) = self.list.row_at_index(at as i32) else {
                break;
            };
            if matches!(item, Item::Chat(chat) if Some(&key_of(chat)) == key) {
                row.add_css_class(super::triage::MENU_OPEN);
            } else {
                row.remove_css_class(super::triage::MENU_OPEN);
            }
        }
    }

    pub fn new() -> ListView {
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build()
        };
        let title = label(t("chats.title"), &["heading", "mailbox-title"]);
        title.set_hexpand(true);
        let up = button("go-previous-symbolic", t("buttons.back"));
        let join = button("list-add-symbolic", t("chats.joinChat"));
        let archive = button("folder-symbolic", t("chats.archived"));
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        heading.set_css_classes(&["pane-head", "chat-heading"]);
        heading.append(&up);
        heading.append(&title);
        heading.append(&join);
        heading.append(&archive);
        let spaces = adw::WrapBox::builder()
            .child_spacing(6)
            .line_spacing(6)
            .css_classes(["chat-spaces"])
            .build();
        let notices = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let list = gtk::ListBox::new();
        list.add_css_class("thread-list");
        let empty = adw::StatusPage::builder()
            .icon_name("chat-message-new-symbolic")
            .title(t("chats.empty"))
            .css_classes(["compact"])
            .build();
        let loading = adw::Spinner::new();
        loading.set_size_request(32, 32);
        loading.set_halign(gtk::Align::Center);
        loading.set_valign(gtk::Align::Center);
        let stack = gtk::Stack::new();
        stack.add_named(&loading, Some("loading"));
        stack.add_named(&scrolled(&list), Some("list"));
        stack.add_named(&empty, Some("empty"));
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.add_css_class("thread-pane");
        column.append(&heading);
        column.append(&spaces);
        column.append(&notices);
        column.append(&stack);
        let list_page = adw::NavigationPage::builder()
            .title(t("chats.title"))
            .child(&column)
            .build();

        let place = gtk::Stack::new();
        let none = adw::StatusPage::builder()
            .icon_name("chat-message-new-symbolic")
            .title(t("empty.noConversationSelected"))
            .build();
        place.add_named(&none, Some("none"));
        let chat_page = adw::NavigationPage::builder()
            .title(t("chats.tab"))
            .child(&place)
            .build();
        let split = adw::NavigationSplitView::builder()
            .sidebar(&list_page)
            .content(&chat_page)
            .min_sidebar_width(320.0)
            .max_sidebar_width(440.0)
            .sidebar_width_fraction(0.4)
            .build();

        let search = gtk::SearchEntry::builder()
            .placeholder_text(t("chats.search"))
            .hexpand(true)
            .build();
        let back = button("go-previous-symbolic", t("buttons.back"));
        let root = super::resizable(&split, &list_page);
        ListView {
            root,
            split,
            back,
            search,
            title,
            up,
            join,
            archive,
            spaces,
            notices,
            list,
            stack,
            empty,
            place,
            archived: Cell::new(false),
            requests: Cell::new(false),
            space: RefCell::default(),
            hits: RefCell::default(),
            searched: Cell::new(0),
            searching: Cell::new(false),
            searched_at: Cell::new(0),
            open: RefCell::default(),
            drawn: RefCell::default(),
            menu_of: RefCell::default(),
            drawn_spaces: RefCell::default(),
            drawn_notices: RefCell::default(),
        }
    }

    pub fn focus_search(&self) {
        self.search.grab_focus();
    }
}

fn is_in(space: &Value, (account, chat): &ChatKey) -> bool {
    str_of(space, "account_id") == *account
        && space["chat_ids"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(chat)))
}

fn count_badge(count: u64, quiet: bool) -> gtk::Label {
    let text = if count > 999 {
        "999+".to_string()
    } else {
        count.to_string()
    };
    let badge = label(&text, &["count-badge"]);
    if quiet {
        badge.add_css_class("dim-label");
    }
    badge.set_tooltip_text(Some(&tf("chats.unread", &[("count", &count)])));
    badge
}

pub fn small_icon(name: &str, says: &str) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(name);
    icon.set_pixel_size(12);
    icon.set_tooltip_text(Some(says));
    icon.add_css_class("dim-label");
    icon
}

impl Window {
    pub fn wire_chats(self: &Rc<Self>) {
        let view = &self.chats.view;
        let w = Rc::downgrade(self);
        view.list.connect_row_activated(move |_, row| {
            let Some(w) = w.upgrade() else { return };
            let at = row.index() as usize;
            let item = w.chats.view.drawn.borrow().get(at).cloned();
            match item {
                Some((Item::Requests(_), _)) => {
                    w.chats.view.requests.set(true);
                    w.draw_chat_list();
                }
                Some((Item::Chat(chat), _)) => w.open_chat(&key_of(&chat), 0),
                Some((Item::Hit(hit), _)) => {
                    let id = |key: &str| hit[key].as_i64().unwrap_or_default();
                    let key = (str_of(&hit, "account_id"), id("chat_id"));
                    w.open_chat(&key, id("message_id"));
                }
                None => {}
            }
        });
        let click = gtk::GestureClick::builder().button(3).build();
        let w = Rc::downgrade(self);
        click.connect_pressed(move |click, _, x, y| {
            let Some(w) = w.upgrade() else { return };
            let view = &w.chats.view;
            let row = view.list.row_at_y(y as i32);
            let at = row.map(|row| row.index() as usize);
            let item = at.and_then(|at| view.drawn.borrow().get(at).cloned());
            if let Some((Item::Chat(chat), _)) = item {
                click.set_state(gtk::EventSequenceState::Claimed);
                let choices = w.chat_choices(&chat);
                if choices.is_empty() {
                    return;
                }
                let menu = ask::popover(choices);
                // It tells whose menu it is while that is open.
                view.menu_of
                    .replace(Some((key_of(&chat), menu.downgrade())));
                view.follow_menu();
                let of = Rc::downgrade(&w);
                menu.connect_closed(move |menu| {
                    let Some(w) = of.upgrade() else { return };
                    let view = &w.chats.view;
                    // Another may have opened by now.
                    view.menu_of
                        .borrow_mut()
                        .take_if(|(_, open)| open.upgrade().as_ref() == Some(menu));
                    view.follow_menu();
                });
                w.popup_over(view.list.upcast_ref(), (x, y), &menu);
            }
        });
        view.list.add_controller(click);

        let w = Rc::downgrade(self);
        view.up.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            // From the requests first, which can't be among the archived.
            if !w.chats.view.requests.replace(false) {
                w.list_archived(false);
            }
            w.draw_chat_list();
        });
        let w = Rc::downgrade(self);
        view.archive.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.list_archived(true);
            }
        });
        let w = Rc::downgrade(self);
        view.join.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.join_chat();
            }
        });
        let w = Rc::downgrade(self);
        view.search.connect_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.search_chats(PAUSE);
                w.draw_chat_list();
            }
        });
        // The back button only shows when the panes are folded into one.
        let sync = |split: &adw::NavigationSplitView, back: &gtk::Button| {
            back.set_visible(split.is_collapsed() && split.shows_content());
        };
        sync(&view.split, &view.back);
        let back = view.back.clone();
        view.split
            .connect_collapsed_notify(move |split| sync(split, &back));
        let back = view.back.clone();
        view.split
            .connect_show_content_notify(move |split| sync(split, &back));
        let split = view.split.downgrade();
        view.back.connect_clicked(move |_| {
            if let Some(split) = split.upgrade() {
                split.set_show_content(false);
            }
        });
    }

    fn list_archived(self: &Rc<Self>, archived: bool) {
        self.chats.view.archived.set(archived);
        self.chats.archived.take();
        self.draw_chat_list();
        if archived {
            self.load_chats();
        }
    }

    /// Show one account's chats, or with an empty ID everybody's.
    pub fn show_chats_of(self: &Rc<Self>, account: &str) {
        let view = &self.chats.view;
        if *self.chats.account.borrow() != account {
            self.chats.account.replace(account.to_string());
            view.requests.set(false);
            view.space.take();
            if view.archived.get() {
                self.list_archived(false);
            }
        }
        let elsewhere = view
            .open
            .borrow()
            .clone()
            .filter(|(of, _)| !account.is_empty() && of != account);
        if let Some(open) = elsewhere {
            self.close_chat(&open);
        }
        self.drop_loading();
        // The board gives the reading pane back first.
        self.show_board(false);
        self.views.set_visible_child_name("chats");
        view.split.set_show_content(false);
        self.search_chats(Duration::ZERO);
        self.draw_chat_list();
        self.sync_rail();
    }

    // feature: chat.search
    /// Look the typed words up in the messages, once the typing pauses.
    fn search_chats(self: &Rc<Self>, pause: Duration) {
        let view = &self.chats.view;
        let turn = view.searched.get() + 1;
        view.searched.set(turn);
        let query = view.search.text().trim().to_string();
        view.searching.set(!query.is_empty());
        if query.is_empty() {
            view.hits.take();
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(pause).await;
            let view = &w.chats.view;
            if view.searched.get() != turn {
                return;
            }
            view.searched_at.set(w.chats.changes.get());
            let account = w.chats.listed_account();
            let account = account.map(|account| str_of(&account, "id"));
            let params = json!({ "account_id": account.unwrap_or_default(), "query": query });
            let found = w.core.call("chat.search", params).await;
            if view.searched.get() != turn {
                return;
            }
            view.searching.set(false);
            match found {
                Ok(found) => {
                    let hits = found["hits"].as_array().cloned().unwrap_or_default();
                    view.hits.replace(hits);
                }
                Err(err) => {
                    view.hits.take();
                    w.say(&plain(&err));
                }
            }
            w.draw_chat_list();
        });
    }

    /// What to list now.
    fn chat_items(&self) -> Vec<Item> {
        let (chats, view) = (&self.chats, &self.chats.view);
        let account = chats.listed_account().map(|one| str_of(&one, "id"));
        let of_account = |id: &str| account.as_ref().is_none_or(|account| account == id);
        let listed = if view.archived.get() {
            chats.archived.borrow()
        } else {
            chats.list.borrow()
        };
        let all: Vec<&Value> = listed
            .iter()
            .flatten()
            .filter(|chat| of_account(&str_of(chat, "account_id")))
            .collect();
        let waiting: Vec<Value> = all
            .iter()
            .filter(|chat| !view.archived.get() && chats::is_waiting(chat))
            .map(|chat| (*chat).clone())
            .collect();
        // Once all are answered, a later one mustn't bring their list back.
        if waiting.is_empty() {
            view.requests.set(false);
        }
        if view.requests.get() {
            return waiting.into_iter().map(Item::Chat).collect();
        }
        let space = self.picked_space(&self.shown_spaces(&self.accounts_here()));
        let inside = |key: &ChatKey| space.as_ref().is_none_or(|space| is_in(space, key));
        let query = view.search.text().trim().to_lowercase();
        let named = |chat: &Value| chats.title(chat).to_lowercase().contains(&query);
        // A search finds them by name, and a space lists its own.
        let gathered = query.is_empty() && space.is_none() && !waiting.is_empty();
        let mut items = Vec::new();
        if gathered {
            items.push(Item::Requests(waiting));
        }
        items.extend(
            all.into_iter()
                .filter(|chat| inside(&key_of(chat)) && named(chat))
                .filter(|chat| !gathered || !chats::is_waiting(chat))
                .cloned()
                .map(Item::Chat),
        );
        if !query.is_empty() {
            let hits = view.hits.borrow();
            items.extend(
                hits.iter()
                    .filter(|hit| {
                        let id = hit["chat_id"].as_i64().unwrap_or_default();
                        let key = (str_of(hit, "account_id"), id);
                        // An account signed out of takes its messages along.
                        of_account(&key.0) && chats.account(&key.0).is_some() && inside(&key)
                    })
                    .cloned()
                    .map(Item::Hit),
            );
        }
        items
    }

    /// The accounts whose chats are listed.
    fn accounts_here(&self) -> Vec<Value> {
        match self.chats.listed_account() {
            Some(account) => vec![account],
            None => self.chats.accounts.borrow().clone(),
        }
    }

    /// The spaces of these accounts with something to show.
    fn shown_spaces(&self, here: &[Value]) -> Vec<Value> {
        let listed = self.chats.list.borrow();
        let folders = self.chats.folders.borrow();
        let shown = folders.iter().filter(|folder| {
            here.iter().any(|one| one["id"] == folder["account_id"])
                && listed
                    .iter()
                    .flatten()
                    .any(|chat| is_in(folder, &key_of(chat)))
        });
        shown.cloned().collect()
    }

    /// The space picked, while it is among those shown.
    fn picked_space(&self, shown: &[Value]) -> Option<Value> {
        let picked = self.chats.view.space.borrow().clone()?;
        shown.iter().find(|one| key_of(one) == picked).cloned()
    }

    /// Show the list as it is now.
    pub fn draw_chat_list(self: &Rc<Self>) {
        let (chats, view) = (&self.chats, &self.chats.view);
        let items = self.chat_items();
        let account = chats.listed_account();
        let (archived, requests) = (view.archived.get(), view.requests.get());
        view.title.set_label(&match &account {
            _ if requests => t("chats.requests").to_string(),
            _ if archived => t("chats.archived").to_string(),
            Some(account) => str_of(account, "name"),
            None => t("chats.title").to_string(),
        });
        let here = self.accounts_here();
        let top = !archived && !requests;
        view.up.set_visible(!top);
        view.archive.set_visible(top);
        view.join
            .set_visible(top && here.iter().any(|one| one["can_join"] == true));
        self.draw_spaces(&here, requests);
        self.draw_chat_notices(&here);

        let known = if archived {
            chats.archived.borrow().is_some()
        } else {
            chats.list.borrow().is_some()
        };
        let error = chats.load_error.borrow().clone();
        view.empty.set_title(if !error.is_empty() {
            t("mobile.status.loadFailed")
        } else if !view.search.text().trim().is_empty() {
            t("chats.noResults")
        } else if archived {
            t("chats.emptyArchived")
        } else {
            t("chats.empty")
        });
        let error = glib::markup_escape_text(&error);
        view.empty
            .set_description((!error.is_empty()).then_some(error.as_str()));
        view.stack.set_visible_child_name(if !items.is_empty() {
            "list"
        } else if known || !error.is_empty() {
            "empty"
        } else {
            "loading"
        });

        let today = chrono::Local::now().date_naive();
        let formats = crate::region::formats();
        let rows: Vec<(Item, Beside)> = items
            .into_iter()
            .map(|item| {
                let typing = matches!(
                    &item,
                    Item::Chat(chat) if chats.typing_in(&key_of(chat)).is_some()
                );
                (item, (typing, today, formats))
            })
            .collect();
        if *view.drawn.borrow() != rows {
            let focused = view
                .list
                .focus_child()
                .and_downcast::<gtk::ListBoxRow>()
                .and_then(|row| view.drawn.borrow().get(row.index() as usize).cloned());
            let build = |(item, (typing, ..)): &(Item, Beside)| match item {
                Item::Requests(waiting) => self.requests_row(waiting),
                Item::Chat(chat) => {
                    let row = self.chat_row(chat, *typing);
                    gtk::ListBoxRow::builder().child(&row).build()
                }
                Item::Hit(hit) => self.hit_row(hit),
            };
            let before = view.drawn.replace(rows.clone());
            if before.len() == rows.len() {
                // Only those that say something else now.
                for (at, row) in rows.iter().enumerate() {
                    if before[at] != *row {
                        if let Some(old) = view.list.row_at_index(at as i32) {
                            view.list.remove(&old);
                        }
                        view.list.insert(&build(row), at as i32);
                    }
                }
            } else {
                view.list.remove_all();
                for row in &rows {
                    view.list.append(&build(row));
                }
            }
            // Which may be at another place by now.
            let at = focused.and_then(|(was, _)| rows.iter().position(|(item, _)| item.is(&was)));
            if let Some(row) = at.and_then(|at| view.list.row_at_index(at as i32)) {
                super::fill::focus_in_place(&row);
            }
        }
        let open = view.open.borrow().clone();
        let at =
            view.drawn.borrow().iter().position(
                |(item, _)| matches!(item, Item::Chat(chat) if Some(key_of(chat)) == open),
            );
        let row = at.and_then(|at| view.list.row_at_index(at as i32));
        view.list.select_row(row.as_ref());
        view.follow_menu();

        // What was found may be gone since, and there may be more. A search
        // under way goes on: a first sync changes something all the while.
        if !view.search.text().trim().is_empty()
            && !view.searching.get()
            && view.searched_at.get() != chats.changes.get()
        {
            self.search_chats(Duration::from_secs(1));
        }
    }

    fn draw_spaces(self: &Rc<Self>, here: &[Value], hidden: bool) {
        let view = &self.chats.view;
        let shown = self.shown_spaces(here);
        view.spaces.set_visible(!hidden && !shown.is_empty());
        let picked = self.picked_space(&shown).as_ref().map(key_of);
        let names: Vec<Value> = shown
            .iter()
            .map(|one| json!([key_of(one), one["title"]]))
            .collect();
        let drawn = Some(json!([picked, names]));
        if *view.drawn_spaces.borrow() == drawn {
            return;
        }
        view.drawn_spaces.replace(drawn);
        while let Some(old) = view.spaces.first_child() {
            view.spaces.remove(&old);
        }
        let chip = |name: &str, space: Option<ChatKey>| {
            let button = gtk::ToggleButton::builder()
                .label(name)
                .active(picked == space)
                .css_classes(["chat-space"])
                .build();
            let w = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.chats.view.space.replace(space.clone());
                    // The one picked already was let go of by the press.
                    w.chats.view.drawn_spaces.take();
                    // Not while it is being pressed: it is made anew.
                    glib::idle_add_local_once(move || w.draw_chat_list());
                }
            });
            view.spaces.append(&button);
        };
        chip(t("chats.allChats"), None);
        for folder in &shown {
            chip(&str_of(folder, "title"), Some(key_of(folder)));
        }
    }

    fn draw_chat_notices(self: &Rc<Self>, here: &[Value]) {
        let view = &self.chats.view;
        let said = ["id", "name", "service", "trust", "signed_out", "problem"];
        let said = here
            .iter()
            .map(|account| said.map(|key| account[key].clone()));
        let drawn = Some(said.map(|said| json!(said)).collect());
        if *view.drawn_notices.borrow() == drawn {
            return;
        }
        view.drawn_notices.replace(drawn);
        while let Some(old) = view.notices.first_child() {
            view.notices.remove(&old);
        }
        let line = |text: &str, classes: &[&str]| {
            let line = label(text, classes);
            line.set_wrap(true);
            line.set_hexpand(true);
            line.set_ellipsize(gtk::pango::EllipsizeMode::None);
            line
        };
        for account in here {
            let (id, name) = (str_of(account, "id"), str_of(account, "name"));
            if account["trust"] == "asked" {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.add_css_class("chat-notice");
                let text = tf("chats.verifyAsked", &[("name", &name)]);
                row.append(&line(&text, &["caption"]));
                let compare = gtk::Button::builder()
                    .label(t("chats.compare"))
                    .valign(gtk::Align::Center)
                    .build();
                let w = Rc::downgrade(self);
                compare.connect_clicked(move |_| {
                    if let Some(w) = w.upgrade() {
                        w.verify_chat_account(&id);
                    }
                });
                row.append(&compare);
                view.notices.append(&row);
            }
            let problem = if account["signed_out"] == true {
                t("chats.signedOut").to_string()
            } else {
                str_of(account, "problem")
            };
            if !problem.is_empty() {
                let service = str_of(account, "service");
                let service = chats::service_name(&service);
                let text = format!("{service} ({name}): {problem}");
                let problem = line(&text, &["caption", "error", "chat-notice"]);
                view.notices.append(&problem);
            }
        }
    }

    fn requests_row(&self, waiting: &[Value]) -> gtk::ListBoxRow {
        let count = waiting.iter().map(chats::news_in).sum();
        let icon = gtk::Image::from_icon_name("contact-new-symbolic");
        icon.set_size_request(40, 40);
        let names: Vec<String> = waiting.iter().map(|chat| self.chats.title(chat)).collect();
        let title = label(
            t("chats.requests"),
            if count > 0 { &["unread"] } else { &["read"] },
        );
        let below = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let who = label(&names.join(", "), &["dim-label"]);
        who.set_hexpand(true);
        below.append(&who);
        if count > 0 {
            below.append(&count_badge(count, false));
        }
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_hexpand(true);
        words.append(&title);
        words.append(&below);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&icon);
        row.append(&words);
        gtk::ListBoxRow::builder().child(&row).build()
    }

    /// A chat in a list: whose it is, its newest message and what is new.
    pub fn chat_card(&self, chat: &Value, typing: bool, avatar: i32) -> Card {
        let name = self.chats.title(chat);
        let last = &chat["last_message"];
        let failed = last["state"] == "failed";
        let count = |key: &str| chat[key].as_u64().unwrap_or_default();
        let unread = if chat["invited"] == true {
            1
        } else {
            count("unread")
        };

        let above = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        above.append(&label(
            &name,
            &["row-name", if unread > 0 { "unread" } else { "read" }],
        ));
        if chat["muted"] == true {
            above.append(&small_icon(
                "notifications-disabled-symbolic",
                t("settings.account.muted"),
            ));
        } else if chat["mentions_only"] == true {
            let says = t("chats.mentionsOnly");
            above.append(&small_icon("user-available-symbolic", says));
        }
        let (words, class) = if failed {
            (t("chats.failed").to_string(), "error")
        } else if typing {
            (t("chats.someoneTyping").to_string(), "accent")
        } else {
            (chats::preview_text(chat), "dim-label")
        };
        let words = label(&words, &["row-line", class]);
        words.set_hexpand(true);
        let below = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        below.append(&words);
        if count("unread_mentions") > 0 {
            let mention = label("@", &["accent", "heading"]);
            mention.set_tooltip_text(Some(t("chats.mentioned")));
            below.append(&mention);
        }
        if unread > 0 {
            below.append(&count_badge(unread, chats::news_in(chat) == 0));
        } else if chat["pinned"] == true {
            below.append(&small_icon("view-pin-symbolic", t("chats.pinned")));
        }
        // Tells accounts apart, so one alone needs none.
        let account = self.chats.account(&str_of(chat, "account_id"));
        let account = account.filter(|_| self.chats.accounts.borrow().len() > 1);
        let tooltip = match account {
            Some(account) => format!(
                "{name}\n{} · {}",
                chats::service_name(&str_of(&account, "service")),
                str_of(&account, "name")
            ),
            None => name.clone(),
        };
        Card {
            avatar: self.chat_avatar(&name, &str_of(chat, "avatar"), avatar),
            who: above,
            date: chat["last_date"].as_i64().unwrap_or_default() / 1000,
            unread: unread > 0,
            lines: vec![below.upcast()],
            tooltip,
        }
    }

    /// Its row among the chats.
    fn chat_row(&self, chat: &Value, typing: bool) -> gtk::Box {
        let card = self.chat_card(chat, typing, 44);
        let above = card.who;
        if card.date > 0 {
            let date = label(&super::short_date(card.date), &["caption", "dim-label"]);
            date.set_ellipsize(gtk::pango::EllipsizeMode::None);
            date.set_hexpand(true);
            date.set_halign(gtk::Align::End);
            above.append(&date);
        }
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
        lines.set_hexpand(true);
        lines.append(&above);
        for line in &card.lines {
            lines.append(line);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.append(&card.avatar);
        row.append(&lines);
        row.set_tooltip_text(Some(&card.tooltip));
        row
    }

    fn hit_row(&self, hit: &Value) -> gtk::ListBoxRow {
        let service = self.chats.service(&str_of(hit, "account_id"));
        let to_self = hit["to_self"] == true;
        let title = chats::title_of(&service, &str_of(hit, "chat_title"), to_self);
        let above = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = label(&title, &[]);
        title.set_hexpand(true);
        above.append(&title);
        let date = hit["date"].as_i64().unwrap_or_default() / 1000;
        above.append(&label(&super::short_date(date), &["caption", "dim-label"]));
        let sender = str_of(hit, "sender_name");
        let text = str_of(hit, "text");
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let words = label(
            &if sender.is_empty() {
                text
            } else {
                format!("{sender}: {text}")
            },
            &["dim-label"],
        );
        words.set_wrap(true);
        words.set_lines(2);
        let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
        row.append(&above);
        row.append(&words);
        gtk::ListBoxRow::builder().child(&row).build()
    }

    /// Pop `menu` up at a place in `over`. It is of the box around the views, as
    /// lists can't hold one.
    pub fn popup_over(&self, over: &gtk::Widget, (x, y): (f64, f64), menu: &gtk::Popover) {
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let at = over.compute_point(&self.under_views, &at).unwrap_or(at);
        let spot = gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
        super::triage::show_over(&self.under_views, &spot, menu);
        menu.popup();
    }
}
