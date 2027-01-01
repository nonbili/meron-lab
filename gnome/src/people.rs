//! Smart folders that list people, as in Meron: whom one exchanges one-to-one
//! mail with, each a row of the mail list, and all the mail with one of them as
//! one conversation in the tabs beside it (see `person_pane`). It is only read
//! there; a thread of it opens to be answered.

use super::board::Filter;
use super::chat_sources::{is_chat, mixed};
use super::compose::{Draft, named_address};
use super::i18n::{because, plain, t, tf};
use super::keys::Watches;
use super::menus::{self, Item};
use super::person_pane::PersonPane;
use super::views::{folders_of, keeps_apart, lists_people};
use super::{Card, Load, Mailbox, Target, Window, ask, boards, label, short_date, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

const PREFIX: &str = "person:";
/// How many people are asked for at a time, and at most.
const PAGE: usize = 200;
const MOST: usize = 2000;
/// How long a move waits for mail being marked, which is named by where it is.
const MARKS_TAKE: Duration = Duration::from_secs(10);

/// Whom a conversation is with, in the smart folder with the ID `view`.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub view: String,
    pub addr: String,
    pub name: String,
    /// The one account whose mail with them it is, where accounts are apart.
    pub account: Option<String>,
}

impl Person {
    /// Of a row of the list.
    pub fn of(row: &Value) -> Person {
        Person {
            view: str_of(row, "view"),
            addr: str_of(row, "addr"),
            name: str_of(row, "name").trim().to_string(),
            account: row["account_id"].as_str().map(str::to_string),
        }
    }

    /// The ID they go by among conversations.
    pub fn id(&self) -> String {
        let account = self.account.as_deref().unwrap_or_default();
        format!("{PREFIX}{}/{account}/{}", self.view, self.addr)
    }

    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.addr
        } else {
            &self.name
        }
    }

    /// What the core is asked about them by.
    pub fn params(&self) -> Value {
        let mut params = json!({ "account_id": address_of(&self.view), "addr": self.addr });
        if let Some(account) = &self.account {
            params["only_account"] = json!(account);
        }
        params
    }
}

/// The account that stands for a smart folder in the core's calls.
fn address_of(view: &str) -> String {
    format!("view:{view}")
}

/// Whether a row of a list is a person rather than a conversation.
pub fn is_person(row: &Value) -> bool {
    row["thread_id"]
        .as_str()
        .is_some_and(|id| id.starts_with(PREFIX))
}

/// Whether a row stands for no conversation of mail or a feed, which what is
/// done to those can't be done to: a chat or a person.
pub fn is_no_thread(row: &Value) -> bool {
    is_chat(row) || is_person(row)
}

/// The core's `person` as a row of the list of `view`.
fn row_of(view: &str, mut person: Value) -> Value {
    person["view"] = json!(view);
    person["thread_id"] = json!(Person::of(&person).id());
    person
}

fn unread_of(row: &Value) -> u64 {
    row["unread"].as_u64().unwrap_or_default()
}

/// The mail that reading `message` reads: a reaction shown on it is mail of its
/// own.
fn unread_mails(message: &Value) -> Vec<Value> {
    match message["unread_mails"].as_array() {
        Some(mails) if !mails.is_empty() => mails.iter().map(|mail| mail["id"].clone()).collect(),
        _ => vec![message["id"].clone()],
    }
}

/// How many people `pages` pages have, and where the next one starts: the core
/// gives them from the start each time.
fn limit_of(pages: usize) -> usize {
    (pages * PAGE).min(MOST)
}

fn next_after(limit: usize, more: bool) -> String {
    if more && limit < MOST {
        limit.to_string()
    } else {
        String::new()
    }
}

/// What puts back the mail of each account that `result` tells was moved.
/// None unless every copy the move made is known.
fn ways_back(result: &Value) -> Option<Vec<Value>> {
    let moves = result["moves"].as_array().filter(|all| !all.is_empty())?;
    moves
        .iter()
        .map(|one| {
            let to = one["target_folder_id"]
                .as_str()
                .filter(|to| !to.is_empty())?;
            let uids: Vec<String> = one["target_uids"]
                .as_array()?
                .iter()
                .filter_map(|uid| Some(uid.as_u64()?.to_string()))
                .collect();
            let first = uids.first()?;
            Some(json!({
                "thread_id": format!("{}#{to}#{first}", str_of(one, "account_id")),
                "target_folder_id": one["folder_id"],
                "message_ids": uids,
            }))
        })
        .collect()
}

/// Why some accounts did nothing of what was asked, if any did not.
fn refusals(result: &Value) -> Option<String> {
    let failures = result["failures"].as_array().into_iter().flatten();
    let why: Vec<String> = failures.map(|one| str_of(one, "message")).collect();
    (!why.is_empty()).then(|| why.join("; "))
}

/// Where someone's mail goes.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Archive,
    Junk,
    Trash,
}

impl Place {
    fn role(self) -> &'static str {
        match self {
            Place::Archive => "archive",
            Place::Junk => "junk",
            Place::Trash => "trash",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Place::Archive => t("folders.roles.archive"),
            Place::Junk => t("folders.roles.junk"),
            Place::Trash => t("folders.roles.trash"),
        }
    }
}

/// Someone whose mail is being moved out of a smart folder.
struct Leaving {
    view: String,
    row: String,
    unread: u64,
}

#[derive(Default)]
pub struct People {
    /// The unread mail from the people of each smart folder, by its ID, and
    /// how often it was asked for: only the latest answer counts.
    unread: RefCell<HashMap<String, u64>>,
    counts: RefCell<HashMap<String, u64>>,
    /// The latest reading of the list.
    asked: Cell<u64>,
    /// The smart folders whose folders are being fetched.
    fetching: RefCell<Vec<String>>,
    /// How often that was asked for.
    fetches: Cell<u64>,
    /// A read of the list meanwhile may still have them.
    leaving: RefCell<Vec<Leaving>>,
    /// How much is being marked read.
    marking: Cell<usize>,
    /// The conversations open, told as smart folders change.
    pub panes: Watches,
}

impl People {
    /// The unread mail the strip shows for the smart folder `view`.
    pub fn unread(&self, view: &str) -> u64 {
        self.unread.borrow().get(view).copied().unwrap_or_default()
    }

    /// For a count of `view` asked for now.
    fn counting(&self, view: &str) -> u64 {
        let mut counts = self.counts.borrow_mut();
        let count = counts.entry(view.to_string()).or_default();
        *count += 1;
        *count
    }

    fn is_leaving(&self, view: &str, row: &str) -> bool {
        let leaving = self.leaving.borrow();
        leaving.iter().any(|one| one.view == view && one.row == row)
    }
}

impl Window {
    /// The smart folder shown, if it lists people.
    pub fn people_shown(&self) -> Option<String> {
        match &*self.mailbox.borrow() {
            Mailbox::View { id, .. } => self
                .view_of(id)
                .is_some_and(|view| lists_people(&view))
                .then(|| id.clone()),
            _ => None,
        }
    }

    /// Whether a smart folder lists `person` still, should they write.
    pub fn may_list(&self, person: &Person) -> bool {
        let view = self.view_of(&person.view).filter(lists_people);
        view.is_some_and(|view| match &person.account {
            None => !keeps_apart(&view),
            Some(account) => {
                keeps_apart(&view) && folders_of(&view).iter().any(|(of, _)| of == account)
            }
        })
    }

    /// The search, the filter and its button, for what the list shows.
    pub fn follow_list_kind(&self) {
        let people = self.people_shown().is_some();
        let words = if people {
            t("people.search")
        } else {
            t("threads.searchMessages")
        };
        self.search.set_placeholder_text(Some(words));
        // They are for finding mail.
        self.mail_search.options.button.set_visible(!people);
        let filter = self.list_filter.get();
        let on = if people {
            filter == Filter::Unread
        } else {
            filter != Filter::All || self.list_attachments.get()
        };
        if on {
            self.filter_button.add_css_class("filter-on");
        } else {
            self.filter_button.remove_css_class("filter-on");
        }
    }

    /// Fill the list with the people of the smart folder `view`.
    pub fn load_people(self: Rc<Self>, view: String, load: Load) {
        let query = self.search.text().trim().to_string();
        if load == Load::Fetch {
            // A search is of what is stored, and needs it too.
            return self.fetch_people(view);
        }
        if load == Load::Show {
            self.thread_stack.set_visible_child_name("loading");
            self.pager.restart();
            self.awaiting_sync.replace(None);
        }
        let more = match load {
            Load::More => match self.pager.begin() {
                Some(more) => Some(more),
                None => return,
            },
            _ => None,
        };
        let limit = limit_of(self.pager.limit() / super::more::PAGE);
        // Of the other filters, which are for mail, one may be on still.
        let unread_only = self.list_filter.get() == Filter::Unread;
        let mut params = json!({
            "account_id": address_of(&view),
            "query": query,
            "limit": limit,
        });
        if unread_only {
            params["unread_only"] = json!(true);
            // The one being read stays, though they have nothing unread by now.
            let open = self.open_thread_id.borrow().clone();
            let threads = self.threads.borrow();
            let open = threads
                .iter()
                .find(|row| is_person(row) && row["thread_id"].as_str() == open.as_deref())
                .map(Person::of)
                .filter(|open| open.view == view);
            if let Some(open) = open {
                params["keep_addr"] = json!(open.addr);
                if let Some(account) = open.account {
                    params["keep_account"] = json!(account);
                }
            }
        }
        let asked = self.people.asked.get() + 1;
        self.people.asked.set(asked);
        let count = self.people.counting(&view);
        let fetches = self.people.fetches.get();
        glib::spawn_future_local(async move {
            let result = self.core.call("mail.people", params).await;
            if let Ok(page) = &result {
                // Of this smart folder still, if another is shown by now.
                self.show_people_count(&view, count, page["unread"].as_u64().unwrap_or(0));
            }
            let narrowed = unread_only || !query.is_empty();
            let nobody = |page: &Value| page["people"].as_array().is_none_or(Vec::is_empty);
            let awaited = match &result {
                Ok(page) if !narrowed && nobody(page) => self.never_synced(&view).await,
                _ => None,
            };
            let still = self.people.asked.get() == asked
                && self.people_shown().as_deref() == Some(&*view)
                && self.search.text().trim() == query
                && (self.list_filter.get() == Filter::Unread) == unread_only;
            if !still {
                if let Some(more) = &more {
                    self.pager.end(more);
                }
                return;
            }
            let page = match result {
                Ok(page) => page,
                Err(err) => {
                    eprintln!("meron-gnome: mail.people: {err}");
                    if let Some(more) = &more {
                        self.pager.failed(more);
                    }
                    // What is listed stays.
                    if load == Load::Show || self.threads.borrow().is_empty() {
                        self.show_people_failed(&err);
                    }
                    return;
                }
            };
            let next = next_after(limit, page["more"] == true);
            let people: Vec<Value> = page["people"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|person| row_of(&view, person.clone()))
                .filter(|row| !self.people.is_leaving(&view, &str_of(row, "thread_id")))
                .collect();
            let shown = self.threads.borrow().clone();
            match &more {
                Some(more) if self.pager.follows(more) => {
                    let had = shown.iter().filter(|row| is_person(row)).count();
                    let count = people.len().saturating_sub(had);
                    self.pager.grew(more, next, count, false);
                }
                // Another list took its place, though it is one of the same.
                Some(_) => return,
                None => self.pager.reread(next),
            }
            let filter = if unread_only {
                Filter::Unread
            } else {
                Filter::All
            };
            let chats = self.chats_of(&self.view_chats(&view));
            let rows = mixed(people, self.chats_passing(chats, filter, &query));
            // Those are of lists of mail.
            self.listed.take();
            self.clone().fill_list(&self.thread_list, &shown, &rows);
            // The first mail of its folders may be on its way: the spinner stays
            // until that is in, or fails (see sync_failed).
            let awaited = awaited.filter(|_| {
                rows.is_empty()
                    && (load != Load::Quiet
                        || self.thread_stack.visible_child_name().as_deref() == Some("loading"))
            });
            let waiting = awaited.is_some();
            // Shown with no fetch after it (as a search is cleared), it would
            // wait on a sync nobody started.
            if waiting && load == Load::Show && self.people.fetches.get() == fetches {
                self.clone().fetch_people(view.clone());
            }
            self.awaiting_sync.replace(awaited);
            self.show_no_people(narrowed);
            self.thread_stack
                .set_visible_child_name(if !rows.is_empty() {
                    "list"
                } else if waiting {
                    "loading"
                } else {
                    "empty"
                });
            self.threads.replace(rows);
        });
    }

    /// A folder of a smart folder that was never fetched but will be, by its
    /// account and ID.
    async fn never_synced(&self, view: &str) -> Option<(String, String)> {
        let params = json!({
            "account": address_of(view),
            "folder_role": "inbox",
            "scope": "folder",
            "query": "",
            "limit": 1,
            "refresh": false,
        });
        let page = self.core.call("messages.unifiedRecent", params).await;
        let page = page.ok()?;
        let folders = page["unsynced_folders"].as_array()?.iter();
        folders
            .map(|folder| (str_of(folder, "account_id"), str_of(folder, "folder_id")))
            .find(|(account, _)| {
                let account = self.account(account);
                account.is_some_and(|account| account["paused"] != true)
            })
    }

    /// Fetch the mail of a smart folder's folders, then read its people again.
    fn fetch_people(self: Rc<Self>, view: String) {
        self.people.fetches.set(self.people.fetches.get() + 1);
        if self.people.fetching.borrow().contains(&view) {
            return;
        }
        self.people.fetching.borrow_mut().push(view.clone());
        glib::spawn_future_local(async move {
            let params = json!({
                "account": address_of(&view),
                "folder_role": "inbox",
                "scope": "folder",
                "query": "",
                // Also how much of a folder is synced.
                "limit": super::more::PAGE,
                "refresh": true,
            });
            // An account that can't be reached says so above the list.
            if let Err(err) = self.core.call("messages.unifiedRecent", params).await {
                eprintln!("meron-gnome: messages.unifiedRecent: {err}");
            }
            self.people.fetching.borrow_mut().retain(|of| *of != view);
            if self.people_shown().as_deref() == Some(&*view) {
                self.load_threads(Load::Quiet);
            }
        });
    }

    fn show_no_people(&self, narrowed: bool) {
        let (title, text) = if narrowed {
            (t("people.noMatch"), t("empty.adjustSearchFilter"))
        } else {
            (t("people.empty"), t("people.emptyText"))
        };
        self.thread_empty.set_icon_name(Some(super::views::PEOPLE));
        self.thread_empty.set_title(title);
        self.thread_empty.set_description(Some(text));
        self.thread_empty.set_child(None::<&gtk::Widget>);
    }

    fn show_people_failed(self: &Rc<Self>, why: &str) {
        self.thread_empty.set_icon_name(Some(super::views::PEOPLE));
        self.thread_empty.set_title(t("people.loadFailed"));
        self.thread_empty.set_description(Some(&plain(why)));
        let again = gtk::Button::builder()
            .label(t("chat.retry"))
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        let w = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.load_threads(Load::Show);
            }
        });
        self.thread_empty.set_child(Some(&again));
        self.thread_stack.set_visible_child_name("empty");
    }

    /// Count the unread mail of the smart folders that list people.
    pub fn count_people(self: &Rc<Self>) {
        for view in self.prefs.views().iter().filter(|view| lists_people(view)) {
            let (w, view) = (self.clone(), str_of(view, "id"));
            let count = self.people.counting(&view);
            glib::spawn_future_local(async move {
                let params = json!({ "account_id": address_of(&view), "limit": 1 });
                match w.core.call("mail.people", params).await {
                    Ok(page) => {
                        w.show_people_count(&view, count, page["unread"].as_u64().unwrap_or(0));
                    }
                    Err(err) => eprintln!("meron-gnome: mail.people: {err}"),
                }
            });
        }
    }

    /// Show the count asked for as `count`, unless there is a later one.
    fn show_people_count(&self, view: &str, count: u64, unread: u64) {
        if self.people.counts.borrow().get(view) != Some(&count) {
            return;
        }
        let gone: u64 = {
            let leaving = self.people.leaving.borrow();
            let here = leaving.iter().filter(|one| one.view == view);
            here.map(|one| one.unread).sum()
        };
        self.set_people_unread(view, unread.saturating_sub(gone));
    }

    fn set_people_unread(&self, view: &str, unread: u64) {
        let before = self
            .people
            .unread
            .borrow_mut()
            .insert(view.to_string(), unread);
        if before.unwrap_or_default() != unread {
            self.redraw_strip();
        }
    }

    /// What the row of someone shows (see `thread_row`).
    pub fn person_card(self: &Rc<Self>, row: &Value) -> Card {
        let person = Person::of(row);
        let unread = unread_of(row);
        let weight = if unread > 0 { "unread" } else { "read" };
        let avatar = crate::avatar::new(40, Some(person.title()), true);
        self.picture(&avatar, &person.addr);
        let who = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let name = boards::one_line(person.title());
        who.append(&label(&name, &["row-name", weight]));
        let account = person.account.as_deref().and_then(|id| self.account(id));
        // One without a color for the bar at the row's edge is named.
        let is_marked = |account: &Value| !str_of(account, "color").is_empty();
        let named = account.as_ref().filter(|account| !is_marked(account));
        let account = account.as_ref().map(crate::account_name);
        if let (Some(_), Some(name)) = (named, &account) {
            who.append(&label(name, &["caption", "dim-label"]));
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let said = label(&said_last(row), &["row-line", "dim-label"]);
        said.set_hexpand(true);
        line.append(&said);
        if unread > 0 {
            let count = if unread > 999 {
                "999+".to_string()
            } else {
                unread.to_string()
            };
            let badge = label(&count, &["count-badge"]);
            badge.set_valign(gtk::Align::Center);
            line.append(&badge);
        }
        let mut tooltip = vec![person.name.clone(), person.addr.clone()];
        tooltip.extend(account);
        tooltip.retain(|part| !part.is_empty());
        Card {
            avatar,
            who,
            date: row["date"].as_i64().unwrap_or_default(),
            unread: unread > 0,
            lines: vec![line.upcast()],
            tooltip: tooltip.join("\n"),
        }
    }

    /// What someone's row says, for who can't see it.
    pub fn person_says(&self, row: &Value) -> String {
        let person = Person::of(row);
        let mut says = Vec::new();
        if unread_of(row) > 0 {
            says.push(t("common.unread").to_string());
        }
        says.extend([boards::one_line(person.title()), said_last(row)]);
        if let Some(date) = row["date"].as_i64().filter(|date| *date > 0) {
            says.push(short_date(date));
        }
        says.join(", ")
    }

    /// Show the mail with someone in the tabs, which `open_thread` found none
    /// of it in.
    pub fn open_person(self: &Rc<Self>, row: &Value, target: Target) {
        let person = Person::of(row);
        let (id, title) = (person.id(), person.title().to_string());
        let view = PersonPane::open(self, person);
        self.show(&id, &view, &title, super::views::PEOPLE, target);
    }

    /// The menu of someone in the list. What moves mail takes theirs in the
    /// smart folder's own folders, and leaves the rest of the conversation.
    pub fn person_items(self: &Rc<Self>, row: &Value) -> menus::Groups {
        let item = |icon, text: &str, run: fn(&Rc<Window>, &Value)| {
            let (w, row) = (Rc::downgrade(self), row.clone());
            Item::new(icon, text, move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &row);
                }
            })
        };
        let mut marks = Vec::new();
        if unread_of(row) > 0 {
            marks.push(item(
                "meron-mail-read-symbolic",
                t("threads.actions.markAsRead"),
                |w, row| w.mark_person_read(&Person::of(row), None),
            ));
        }
        let mut open = Vec::new();
        if self.prefs.tabs() {
            open.push(item(
                "tab-new-symbolic",
                t("threads.actions.openInNewTab"),
                |w, row| w.clone().open_thread(row.clone(), Target::NewTab),
            ));
        }
        let whom = vec![
            item(
                "document-edit-symbolic",
                t("composer.actions.newMessage"),
                |w, row| {
                    let to = named_address(&str_of(row, "name"), &str_of(row, "addr"));
                    // Not to show them another address of the user's.
                    w.compose(Draft {
                        account: str_of(row, "last_account_id"),
                        ..Draft::to(&to)
                    });
                },
            ),
            item("system-users-symbolic", t("contacts.open"), |w, row| {
                w.show_contact(&str_of(row, "addr"))
            }),
            item(
                "edit-copy-symbolic",
                t("chat.copyEmailAddress"),
                |w, row| {
                    gtk::prelude::WidgetExt::display(&w.window)
                        .clipboard()
                        .set_text(&str_of(row, "addr"));
                    w.say(t("common.copied"));
                },
            ),
        ];
        let (mut moves, mut gone) = (Vec::new(), Vec::new());
        if row["placed"].as_u64().unwrap_or_default() > 0 {
            moves.push(item("folder-symbolic", t("chats.archive"), |w, row| {
                w.move_person(row, Place::Archive)
            }));
            moves.push(item(
                "mail-mark-junk-symbolic",
                t("threads.actions.markAsSpam"),
                |w, row| w.move_person(row, Place::Junk),
            ));
            let trash = item(
                "user-trash-symbolic",
                t("threads.actions.moveToTrash"),
                |w, row| w.move_person(row, Place::Trash),
            );
            gone.push(trash.danger());
        }
        let mut groups = vec![open, marks, whom, moves, gone];
        groups.retain(|group| !group.is_empty());
        groups
    }

    /// Mark the mail someone sent as read, or only one `message` of it with
    /// what reads with it.
    pub fn mark_person_read(self: &Rc<Self>, person: &Person, message: Option<&Value>) {
        let mut params = person.params();
        let mut count = None;
        if let Some(message) = message {
            let mails = unread_mails(message);
            // What the user wrote isn't counted, though it can be unread.
            let own = message["outgoing"] == true
                && message["unread_mails"]
                    .as_array()
                    .is_none_or(|mails| mails.is_empty());
            count = Some(if own { 0 } else { mails.len() as u64 });
            params["message_ids"] = json!(mails);
        }
        let (row, view) = (person.id(), person.view.clone());
        self.mark_people(&view, params, Some(&row), count, Vec::new());
    }

    /// Mark the mail counted in a smart folder that lists people as read, and
    /// its chats. The rest of its folders' mail isn't shown there, and stays.
    pub fn mark_all_people_read(self: &Rc<Self>, view: &str) {
        let params = json!({ "account_id": address_of(view) });
        self.mark_people(view, params, None, None, self.view_chats(view));
    }

    fn mark_people(
        self: &Rc<Self>,
        view: &str,
        params: Value,
        row: Option<&str>,
        count: Option<u64>,
        chats: Vec<super::chat_sources::Source>,
    ) {
        self.show_people_read(view, row, count);
        let whole = row.is_none();
        let (w, id, asked) = (self.clone(), view.to_string(), self.view_of(view));
        self.people.marking.set(self.people.marking.get() + 1);
        glib::spawn_future_local(async move {
            w.marks_ended_before().await;
            // What is counted depends on its folders and how they are shown.
            let failed = if w.view_of(&id) == asked {
                match w.core.call("mail.markPeopleRead", params).await {
                    Ok(result) => refusals(&result),
                    Err(err) => Some(err),
                }
            } else {
                None
            };
            w.people.marking.set(w.people.marking.get() - 1);
            let chats_read = chats.is_empty() || w.mark_chats_read(&chats).await;
            if let Some(err) = failed {
                w.say(&because(t("notification.markReadFailed"), &err));
            } else if !chats_read {
                w.say(t("notification.markReadFailed"));
            } else if whole {
                w.say(&because(
                    t("threads.actions.markAllAsRead"),
                    &t("buttons.done"),
                ));
            }
            // As it is in the store, whichever way it went.
            w.people_mail_changed(&id);
        });
    }

    /// Show the mail of one `row`, or of all, as read already: `count` of it,
    /// or all.
    fn show_people_read(self: &Rc<Self>, view: &str, row: Option<&str>, count: Option<u64>) {
        let shown = self.threads.borrow().clone();
        let mut rows = shown.clone();
        let mut read = 0;
        for one in rows.iter_mut().filter(|one| is_person(one)) {
            let is_it = one["view"] == view && row.is_none_or(|row| one["thread_id"] == row);
            if is_it {
                let before = unread_of(one);
                let gone = count.unwrap_or(before).min(before);
                one["unread"] = json!(before - gone);
                read += gone;
            }
        }
        if rows != shown {
            self.clone().fill_list(&self.thread_list, &shown, &rows);
            self.threads.replace(rows);
        }
        let left = match row {
            Some(_) => self.people.unread(view).saturating_sub(read),
            None => 0,
        };
        self.set_people_unread(view, left);
    }

    /// Wait for other mail being marked: the core may be told of it where it
    /// is now.
    async fn marks_ended_before(&self) {
        let step = Duration::from_millis(50);
        for _ in 0..MARKS_TAKE.as_millis() / step.as_millis() {
            if self.board.marks.is_settled() {
                return;
            }
            glib::timeout_future(step).await;
        }
    }

    /// The same, with that of people.
    async fn all_marks_ended(&self) {
        let step = Duration::from_millis(50);
        for _ in 0..MARKS_TAKE.as_millis() / step.as_millis() {
            if self.people.marking.get() == 0 {
                break;
            }
            glib::timeout_future(step).await;
        }
        self.marks_ended_before().await;
    }

    /// Mail of a smart folder's accounts was changed from here: what shows it
    /// looks again.
    fn people_mail_changed(self: &Rc<Self>, view: &str) {
        let folders = self.view_of(view).map(|view| folders_of(&view));
        let accounts: BTreeSet<String> = folders
            .unwrap_or_default()
            .into_iter()
            .map(|(account, _)| account)
            .collect();
        for account in accounts {
            self.conversations_changed(&json!({ "account": account }));
        }
        self.clone().reload_quiet();
        self.clone().load_badges();
    }

    /// Archive, report as spam or move to Trash the mail with someone that is
    /// in the smart folder's folders. That takes them out of its list, until
    /// they write again.
    fn move_person(self: &Rc<Self>, row: &Value, to: Place) {
        let (w, row) = (self.clone(), row.clone());
        glib::spawn_future_local(async move {
            let person = Person::of(&row);
            let placed = row["placed"].as_u64().unwrap_or_default();
            // Usually it is the one message of a stranger, which can be undone.
            if to != Place::Archive && placed > 1 {
                let title = if to == Place::Junk {
                    t("threads.actions.markAsSpam")
                } else {
                    t("threads.actions.moveToTrash")
                };
                let body = tf(
                    "people.moveConfirm",
                    &[("name", &person.title()), ("count", &placed)],
                );
                if !ask::confirm(&w.window, title, &body, title, true).await {
                    return;
                }
            }
            let id = person.id();
            if w.people.is_leaving(&person.view, &id) {
                return;
            }
            w.people.leaving.borrow_mut().push(Leaving {
                view: person.view.clone(),
                row: id.clone(),
                unread: unread_of(&row),
            });
            w.take_off_list(&person.view, &id);
            w.close_tabs(|open| open == id);
            w.all_marks_ended().await;
            let mut params = person.params();
            params["target_role"] = json!(to.role());
            // Mail that came in since hasn't been seen, nor asked about.
            params["placed_key"] = row["placed_key"].clone();
            let result = w.core.call("mail.movePerson", params).await;
            match &result {
                Err(err) => w.say(&because(t("mail.toast.moveFailed"), err)),
                Ok(result) => w.say_moved(&person.view, result, to),
            }
            let mut leaving = w.people.leaving.borrow_mut();
            leaving.retain(|one| one.view != person.view || one.row != id);
            drop(leaving);
            w.people_mail_changed(&person.view);
        });
    }

    fn take_off_list(self: &Rc<Self>, view: &str, id: &str) {
        let shown = self.threads.borrow().clone();
        let Some(at) = shown.iter().position(|row| row["thread_id"] == id) else {
            return;
        };
        let unread = self.people.unread(view);
        self.set_people_unread(view, unread.saturating_sub(unread_of(&shown[at])));
        let mut rows = shown.clone();
        rows.remove(at);
        self.clone().fill_list(&self.thread_list, &shown, &rows);
        if rows.is_empty() {
            let narrowed =
                self.list_filter.get() == Filter::Unread || !self.search.text().trim().is_empty();
            self.show_no_people(narrowed);
            self.thread_stack.set_visible_child_name("empty");
        }
        self.threads.replace(rows);
    }

    /// Say where someone's mail went, and offer to put it back.
    fn say_moved(self: &Rc<Self>, view: &str, result: &Value, to: Place) {
        let failure = refusals(result).map(|why| because(t("mail.toast.moveFailed"), &why));
        let moved = result["moves"]
            .as_array()
            .is_some_and(|all| !all.is_empty());
        if !moved {
            if let Some(failure) = failure {
                self.say(&failure);
            } else if to == Place::Archive {
                self.say(t("mail.toast.alreadyArchived"));
            }
            return;
        }
        // Of several accounts, some can have failed.
        let mut says = tf("common.movedTo", &[("place", &to.name())]);
        if let Some(failure) = failure {
            says = format!("{says}. {failure}");
        }
        let Some(back) = ways_back(result) else {
            return self.say(&says);
        };
        let (w, view) = (Rc::downgrade(self), view.to_string());
        self.offer_undo(&self.toasts, &says, move || {
            let Some(w) = w.upgrade() else { return };
            let (back, view) = (back.clone(), view.clone());
            glib::spawn_future_local(async move {
                let mut failure = None;
                // One account out of reach leaves the others to go back.
                for back in back {
                    let failed = match w.core.call("mail.move", back).await {
                        Ok(result) => super::triage::nothing_done(&result).map(str::to_string),
                        Err(err) => Some(err),
                    };
                    failure = failure.or(failed);
                }
                if let Some(why) = failure {
                    w.say(&because(t("notification.undoFailed"), &why));
                }
                w.people_mail_changed(&view);
            });
        });
    }

    /// The smart folders changed: conversations with someone none of them
    /// lists any more close, and the others look again.
    pub fn people_views_changed(&self) {
        self.close_tabs(|open| {
            open.strip_prefix(PREFIX)
                .and_then(|rest| {
                    let mut parts = rest.splitn(3, '/');
                    let (view, account) = (parts.next()?, parts.next()?);
                    Some(Person {
                        view: view.to_string(),
                        addr: parts.next()?.to_string(),
                        name: String::new(),
                        account: (!account.is_empty()).then(|| account.to_string()),
                    })
                })
                .is_some_and(|person| !self.may_list(&person))
        });
        self.people.panes.tell();
    }
}

/// The last thing said between someone and the user.
fn said_last(row: &Value) -> String {
    let said = ["preview", "subject"]
        .map(|key| boards::one_line(&str_of(row, key)))
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_else(|| t("threads.noSubject").to_string());
    if row["outgoing"] == true {
        tf("people.you", &[("text", &said)])
    } else {
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_told_from_mail_and_chats() {
        let row = row_of("v1", json!({ "addr": "ada@example.org", "name": "Ada" }));
        assert!(is_person(&row) && is_no_thread(&row) && !is_chat(&row));
        let mail = json!({ "thread_id": "ada@example.org#INBOX#1" });
        assert!(!is_person(&mail) && !is_no_thread(&mail));
        assert!(!is_person(&json!({})));
        assert!(super::super::reader::MailThread::parse(&str_of(&row, "thread_id")).is_none());
        // Someone is listed once for each account, where those are apart.
        let apart = json!({ "addr": "ada@example.org", "account_id": "me@example.org" });
        let apart = row_of("v1", apart);
        assert_ne!(apart["thread_id"], row["thread_id"]);
        assert_eq!(
            Person::of(&apart).params()["only_account"],
            "me@example.org"
        );
        assert!(Person::of(&row).params().get("only_account").is_none());
        assert_eq!(Person::of(&row).params()["account_id"], "view:v1");
        assert_eq!(Person::of(&row).title(), "Ada");
        assert_eq!(Person::of(&apart).title(), "ada@example.org");
    }

    #[test]
    fn the_list_goes_on_until_the_core_gives_no_more() {
        assert_eq!(next_after(limit_of(1), true), "200");
        assert_eq!(next_after(limit_of(1), false), "");
        assert_eq!(limit_of(30), 2000);
        assert_eq!(next_after(limit_of(30), true), "");
    }

    #[test]
    fn a_move_is_undone_only_as_a_whole() {
        let known = json!({
            "account_id": "a", "folder_id": "INBOX", "target_folder_id": "Trash",
            "target_uids": [7, 8],
        });
        let back = ways_back(&json!({ "moves": [known] })).unwrap();
        assert_eq!(
            back,
            [json!({
                "thread_id": "a#Trash#7",
                "target_folder_id": "INBOX",
                "message_ids": ["7", "8"],
            })]
        );
        let unknown = json!({ "account_id": "b", "folder_id": "INBOX", "target_uids": null });
        assert!(ways_back(&json!({ "moves": [known, unknown] })).is_none());
        assert!(ways_back(&json!({ "moves": [] })).is_none());
    }

    #[test]
    fn reading_a_message_reads_the_reactions_on_it() {
        let plain = json!({ "id": "a#INBOX#1", "unread": true });
        assert_eq!(unread_mails(&plain), [json!("a#INBOX#1")]);
        let mails = json!([{ "id": "a#INBOX#2" }, { "id": "a#INBOX#3" }]);
        let reacted = json!({ "id": "a#Sent#1", "unread_mails": mails });
        assert_eq!(
            unread_mails(&reacted),
            [json!("a#INBOX#2"), json!("a#INBOX#3")]
        );
    }
}
