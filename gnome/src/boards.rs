//! The user's kanban boards, as Meron's settings keep them: which there are,
//! what each shows and looks like, and what dropping a card on a column does.

use super::chat_sources::{Source, chat_account_of, is_chat};
use super::here::{BARE_BOARDS, FITTED_BOARDS};
use super::i18n::{Msg, because, msg, t, tf};
use super::menus::{self, Item};
use super::web_columns::Placed;
use super::{FOLDERS, Folder, Window, ask, folders, is_feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::rc::Rc;

const BOARDS: &str = "kanban_boards";
const COLUMN_WIDTH: &str = "kanban_column_width";
const LOCK_SCROLL: &str = "kanban_lock_scroll";
const MINIMIZED: &str = "kanban_minimized_columns";

/// What a board is called until it is named.
const NAME: Msg = msg("kanban.board.defaultName");

/// The account of a column that spans every account.
const UNIFIED: &str = "unified";

/// Which threads a column shows, as the setting keeps it: a folder of an
/// account, or a role's folder in every account.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ColumnSpec {
    pub account: String,
    pub folder: String,
    /// A saved search: the column shows what it finds, and is named after it.
    pub query: Option<String>,
}

/// A saved search on one line, as a column's key takes no line breaks.
pub fn one_line(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl ColumnSpec {
    pub fn new(account: &str, folder: &str) -> ColumnSpec {
        ColumnSpec {
            account: account.to_string(),
            folder: folder.to_string(),
            query: None,
        }
    }

    pub fn everywhere(role: &str) -> ColumnSpec {
        ColumnSpec::new(UNIFIED, role)
    }

    fn read(column: &Value) -> Option<ColumnSpec> {
        let (account, folder) = (str_of(column, "accountId"), str_of(column, "folderId"));
        let query = one_line(&str_of(column, "query"));
        (!account.is_empty() && !folder.is_empty()).then(|| ColumnSpec {
            account,
            folder,
            query: (!query.is_empty()).then_some(query),
        })
    }

    fn value(&self) -> Value {
        let mut value = json!({ "accountId": self.account, "folderId": self.folder });
        if let Some(query) = &self.query {
            value["query"] = json!(query);
        }
        value
    }

    /// What tells it from the board's other columns, as Meron's settings
    /// name it.
    pub fn key(&self) -> String {
        let query = self.query.as_ref().map(|query| format!("\n{query}"));
        format!(
            "{}\n{}{}",
            self.account,
            self.folder,
            query.unwrap_or_default()
        )
    }

    /// Whether it lists chats, of an account of a chat service.
    pub fn of_chats(&self) -> bool {
        chat_account_of(&self.account).is_some()
    }

    pub fn source(&self) -> Source {
        (self.account.clone(), self.folder.clone())
    }

    pub fn unified(&self) -> bool {
        self.account == UNIFIED
    }

    /// The folder every account has that a unified column shows.
    pub fn role(&self) -> Option<&'static Folder> {
        let role = self.folder.to_lowercase();
        self.unified()
            .then(|| FOLDERS.iter().find(|folder| folder.role == role))?
    }

    pub fn starred(&self) -> bool {
        self.unified() && self.folder.eq_ignore_ascii_case("starred")
    }

    pub fn inbox(&self) -> bool {
        self.folder.eq_ignore_ascii_case("inbox")
    }

    /// Whether marking this folder read marks what `row` lists: a feed
    /// account's inbox is all its feeds, and every account's are of mail only.
    pub fn covers(&self, row: &Value, accounts: &[Value]) -> bool {
        if self.query.is_some() {
            return false;
        }
        let id = str_of(row, "account_id");
        let feeds = accounts
            .iter()
            .any(|account| str_of(account, "id") == id && is_feeds(account));
        let folder = str_of(row, "folder_id");
        if self.unified() {
            let role = self.folder.to_lowercase();
            return !feeds
                && spans(accounts, &id)
                && (str_of(row, "folder_role") == role || same_folder(&folder, &role));
        }
        self.account == id && ((feeds && self.inbox()) || same_folder(&folder, &self.folder))
    }

    /// The tag it lists, when its saved search is just that.
    fn tag(&self) -> Option<String> {
        if self.starred() {
            return None;
        }
        let tag = self.query.as_deref()?.strip_prefix("tag:")?;
        let plain = !tag.is_empty() && !tag.contains(|c: char| c.is_whitespace() || c == '"');
        plain.then(|| tag.to_lowercase())
    }
}

/// Whether the unified view has the mail of the account `id`.
fn spans(accounts: &[Value], id: &str) -> bool {
    accounts
        .iter()
        .any(|account| str_of(account, "id") == id && account["included_in_unified"] != false)
}

/// The columns of a stored board.
pub fn columns(board: &Value) -> Vec<ColumnSpec> {
    board["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(ColumnSpec::read)
        .collect()
}

fn set_columns(board: &mut Value, columns: &[ColumnSpec]) {
    board["columns"] = columns.iter().map(ColumnSpec::value).collect();
}

/// The boards as stored, without what can't be shown. None when nothing was
/// stored; an empty list means the user deleted them all.
fn known(stored: &Value) -> Option<Vec<Value>> {
    let mut seen = BTreeSet::new();
    let boards = stored.as_array()?.iter().filter_map(|board| {
        let id = str_of(board, "id");
        if id.is_empty() || !seen.insert(id) {
            return None;
        }
        let mut board = board.clone();
        let name = str_of(&board, "name");
        let name = name.trim();
        board["name"] = json!(if name.is_empty() { NAME.t() } else { name });
        let mut kept: Vec<ColumnSpec> = Vec::new();
        for column in columns(&board) {
            if !kept.contains(&column) {
                kept.push(column);
            }
        }
        set_columns(&mut board, &kept);
        Some(board)
    });
    Some(boards.collect())
}

fn new_board(name: &str, columns: &[ColumnSpec]) -> Value {
    let mut board = json!({ "id": format!("kb-{}", glib::uuid_string_random()), "name": name });
    set_columns(&mut board, columns);
    board
}

/// Move a column to the end of another board. Whether it went: not to one that
/// has it already.
fn move_column(boards: &mut [Value], column: &ColumnSpec, from: &str, to: &str) -> bool {
    let at = |id: &str| boards.iter().position(|board| str_of(board, "id") == id);
    let (Some(from), Some(to)) = (at(from), at(to)) else {
        return false;
    };
    let (mut left, mut joined) = (columns(&boards[from]), columns(&boards[to]));
    if from == to || !left.contains(column) || joined.contains(column) {
        return false;
    }
    left.retain(|other| other != column);
    joined.push(column.clone());
    set_columns(&mut boards[from], &left);
    set_columns(&mut boards[to], &joined);
    true
}

/// `folder` after the renames, given as `[old, new]` pairs.
fn renamed<'a>(renames: &'a Value, folder: &str) -> Option<&'a str> {
    let pairs = renames.as_array()?;
    pairs.iter().find(|pair| pair[0].as_str() == Some(folder))?[1].as_str()
}

/// `column` with its saved search as `now` spells it, in the order of `before`.
fn respelled(mut column: ColumnSpec, before: &[String], now: &Value) -> ColumnSpec {
    let at = before
        .iter()
        .position(|query| column.query.as_ref() == Some(query));
    if let Some(query) = at.and_then(|at| now[at].as_str()).filter(|q| !q.is_empty()) {
        column.query = Some(query.to_string());
    }
    column
}

pub fn same_folder(one: &str, other: &str) -> bool {
    one == other || (one.eq_ignore_ascii_case("inbox") && other.eq_ignore_ascii_case("inbox"))
}

/// The card being dropped: where its conversation really is.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub thread: String,
    pub account: String,
    pub folder: String,
    pub role: String,
}

impl Card {
    /// None for what can't be carried: all of an account's feeds as one, and
    /// chats.
    pub fn of(thread: &Value) -> Option<Card> {
        (thread["all_feeds"] != true && !is_chat(thread)).then(|| Card {
            thread: str_of(thread, "thread_id"),
            account: str_of(thread, "account_id"),
            folder: str_of(thread, "folder_id"),
            role: str_of(thread, "folder_role"),
        })
    }
}

/// What dropping a card on a column does.
#[derive(Debug, PartialEq)]
pub enum Dropped {
    /// The conversation moves, losing the tag of the column it leaves.
    Move {
        untag: Option<String>,
    },
    Copy,
    /// The mail stays where it is: a column of a tag is a state, not a place.
    Tag {
        add: Option<String>,
        remove: Option<String>,
    },
    Nothing,
    Refused(&'static str),
}

const NO_SEARCH: Msg = msg("kanban.drop.savedSearchTarget");

/// As Meron decides it. `copy` is a drag with Ctrl held; feeds have no
/// copies, so theirs moves all the same.
pub fn dropped(
    source: &ColumnSpec,
    target: &ColumnSpec,
    card: &Card,
    accounts: &[Value],
    copy: bool,
) -> Dropped {
    if source == target {
        return Dropped::Nothing;
    }
    if target.of_chats() {
        return Dropped::Refused(t("kanban.drop.chatTarget"));
    }
    let account = |id: &str| accounts.iter().find(|account| str_of(account, "id") == id);
    let feeds = |id: &str| account(id).is_some_and(is_feeds);
    let there = target.account == card.account && same_folder(&target.folder, &card.folder);
    let source_tag = source.tag();
    if let Some(tag) = target.tag() {
        if source_tag.as_ref() == Some(&tag) {
            return Dropped::Nothing;
        }
        if feeds(&card.account) {
            return Dropped::Refused(t("kanban.drop.feedToMail"));
        }
        // Where the column would never list it: a tag search skips mail
        // thrown away.
        let listed = if target.unified() {
            account(&card.account).is_none_or(|account| account["included_in_unified"] != false)
        } else {
            target.account == card.account
        };
        if !listed || card.role == "trash" || card.role == "junk" {
            return Dropped::Refused(NO_SEARCH.t());
        }
        return Dropped::Tag {
            add: Some(tag),
            remove: source_tag.filter(|_| !copy),
        };
    }
    if target.unified() {
        return Dropped::Refused(t("kanban.drop.unifiedTarget"));
    }
    if target.query.is_some() {
        return Dropped::Refused(NO_SEARCH.t());
    }
    if there {
        return match source_tag {
            Some(tag) if !copy => Dropped::Tag {
                add: None,
                remove: Some(tag),
            },
            _ => Dropped::Nothing,
        };
    }
    match (feeds(&card.account), feeds(&target.account)) {
        (true, false) => Dropped::Refused(t("kanban.drop.feedToMail")),
        (false, true) => Dropped::Refused(t("kanban.drop.mailToFeed")),
        (false, false) if copy => Dropped::Copy,
        _ => Dropped::Move { untag: source_tag },
    }
}

/// The unread mail in the folders a board's columns show, each folder counted
/// once. `listed` gives an account's folders; `unified` are the accounts the
/// unified columns span.
fn unread_on<'a>(
    board: &Value,
    unified: &[String],
    listed: impl Fn(&str) -> Option<&'a Vec<Value>>,
) -> u64 {
    let mut counted: BTreeSet<(String, String)> = BTreeSet::new();
    for column in columns(board) {
        if column.query.is_some() || column.starred() {
            continue;
        }
        if let Some(role) = column.role() {
            for id in unified {
                let name = listed(id).and_then(|listed| folders::for_role(listed, role.role));
                counted.extend(name.map(|name| (id.clone(), name)));
            }
        } else {
            let name = if column.inbox() {
                "INBOX".to_string()
            } else {
                column.folder
            };
            counted.insert((column.account, name));
        }
    }
    let unread = |(id, name): &(String, String)| {
        listed(id)?
            .iter()
            .find(|folder| same_folder(&str_of(folder, "name"), name))?["unread"]
            .as_u64()
    };
    counted.iter().filter_map(unread).sum()
}

impl Window {
    /// Read the boards and how they are laid out, as another of the user's
    /// devices may have changed them.
    pub async fn read_boards(self: &Rc<Self>) {
        let saves = self.board.saves.get();
        let wanted = json!({ "keys": [BOARDS, COLUMN_WIDTH, LOCK_SCROLL, MINIMIZED] });
        let prefs = match self.core.call("app.prefsGet", wanted).await {
            Ok(prefs) => prefs["prefs"].clone(),
            Err(err) => return eprintln!("meron-gnome: boards: {err}"),
        };
        // Changed here meanwhile: what was read is older.
        if self.board.saves.get() != saves {
            return;
        }
        match known(&prefs[BOARDS]) {
            Some(boards) => {
                self.board.stored.set(true);
                self.board.boards.replace(boards);
            }
            None if !self.board.stored.get() => self.start_board(),
            None => {}
        }
        if let Some(width) = prefs[COLUMN_WIDTH].as_f64() {
            self.show_column_width(width as i32);
        }
        self.show_lock_scroll(prefs[LOCK_SCROLL] == true);
        self.board
            .minimized
            .replace(prefs[MINIMIZED].as_object().cloned().unwrap_or_default());
        self.restore_place();
        let awaited = self.board.web.awaited.take();
        if let Some(column) = awaited {
            self.show_web_column(&column);
        }
    }

    /// The board there is until the user changes it: the unified inbox, then
    /// each account's.
    fn start_board(&self) {
        let mut shown = vec![ColumnSpec::everywhere("inbox")];
        let accounts = self.accounts.borrow();
        // Local folders have no inbox.
        for account in accounts.iter().filter(|account| account["id"] != "local") {
            let inbox = if is_feeds(account) { "inbox" } else { "INBOX" };
            shown.push(ColumnSpec::new(&str_of(account, "id"), inbox));
        }
        let mut boards = self.board.boards.borrow_mut();
        if boards.is_empty() {
            boards.push(new_board(NAME.t(), &shown));
        } else {
            set_columns(&mut boards[0], &shown);
        }
    }

    /// The ID of the board to put a page on whose own is gone: the one shown,
    /// or a new one where there is none.
    pub fn board_for_pages(self: &Rc<Self>) -> String {
        if let Some(board) = self.shown_board() {
            return str_of(&board, "id");
        }
        let board = new_board(NAME.t(), &[]);
        let id = str_of(&board, "id");
        self.board.boards.borrow_mut().push(board);
        self.save_boards();
        self.redraw_strip();
        id
    }

    pub fn save_boards(self: &Rc<Self>) {
        self.board.stored.set(true);
        let boards = json!(*self.board.boards.borrow());
        self.save_board_pref(BOARDS, boards);
    }

    fn save_board_pref(self: &Rc<Self>, key: &'static str, value: Value) {
        self.board.saves.set(self.board.saves.get() + 1);
        let w = self.clone();
        glib::spawn_future_local(async move { w.set_pref(key, value).await });
    }

    pub fn save_column_width(self: &Rc<Self>, width: i32) {
        self.save_board_pref(COLUMN_WIDTH, json!(width));
    }

    pub fn save_lock_scroll(self: &Rc<Self>, on: bool) {
        self.save_board_pref(LOCK_SCROLL, json!(on));
    }

    /// The item of a column's menu that moves it to another board, if there is
    /// one. Those that hold it already can't be picked.
    pub fn move_to_board_item(
        self: &Rc<Self>,
        holds: impl Fn(&Value) -> bool,
        run: impl Fn(&Rc<Window>, &str) + 'static,
    ) -> Option<Item> {
        let shown = self.board.shown.borrow().clone();
        let run = Rc::new(run);
        let boards = self.board.boards.borrow();
        let others = boards.iter().filter(|board| str_of(board, "id") != shown);
        let items: Vec<Item> = others
            .map(|board| {
                let (w, run, id) = (Rc::downgrade(self), run.clone(), str_of(board, "id"));
                Item::new("meron-board-symbolic", &str_of(board, "name"), move || {
                    if let Some(w) = w.upgrade() {
                        run(&w, &id);
                    }
                })
                .enabled(!holds(board))
            })
            .collect();
        let groups = vec![items];
        (!groups[0].is_empty()).then(|| {
            Item::more(
                "go-jump-symbolic",
                t("threads.actions.moveTo"),
                move |menu| {
                    // There may be more of them than the screen has room for.
                    gtk::ScrolledWindow::builder()
                        .hscrollbar_policy(gtk::PolicyType::Never)
                        .propagate_natural_width(true)
                        .propagate_natural_height(true)
                        .max_content_height(360)
                        .child(&menus::list(menu, &groups))
                        .build()
                        .upcast()
                },
            )
        })
    }

    /// Move a column of the board on screen to the end of another, minimized
    /// if it was.
    pub fn move_column_to(self: &Rc<Self>, column: &ColumnSpec, to: &str) {
        let from = self.board.shown.borrow().clone();
        let moved = Placed::Mail(column.clone());
        let mut left = self.arranged();
        left.retain(|placed| *placed != moved);
        let there = self.board_of(to).map(|board| columns(&board));
        let mut order = self.arranged_on(to, &there.unwrap_or_default());
        if !move_column(&mut self.board.boards.borrow_mut(), column, &from, to) {
            return;
        }
        self.save_boards();
        // The web pages of both stay where they are, those there before it.
        order.push(moved);
        self.keep_web_order(&left);
        self.keep_web_order(&order);
        let minimized = {
            let mut all = self.board.minimized.borrow_mut();
            let was = all.remove(&format!("{from}\n{}", column.key()));
            let there = format!("{to}\n{}", column.key());
            // It may have been hidden there while minimized.
            let before = match &was {
                Some(was) => all.insert(there, was.clone()),
                None => all.remove(&there),
            };
            (was.is_some() || before.is_some()).then(|| all.clone())
        };
        if let Some(all) = minimized {
            self.save_board_pref(MINIMIZED, Value::Object(all));
        }
        self.redraw_strip();
        self.redraw_columns();
        self.count_boards();
        let name = self.board_of(to).map(|board| str_of(&board, "name"));
        self.say(&tf(
            "common.movedTo",
            &[("place", &name.unwrap_or_default())],
        ));
    }

    /// Whether the columns of the board on screen share the window's width.
    pub fn is_fitted(&self) -> bool {
        self.is_among(FITTED_BOARDS, &self.board.shown.borrow())
    }

    /// Have the columns of a board share the window's width, or not.
    pub fn save_fitted(&self, id: &str, on: bool) {
        self.keep_among(FITTED_BOARDS, id, on);
    }

    /// Whether a board is shown without its header.
    pub fn is_bare(&self, id: &str) -> bool {
        self.is_among(BARE_BOARDS, id)
    }

    /// Show a board without its header, or with it.
    pub fn set_bare(self: &Rc<Self>, id: &str, bare: bool) {
        // Kept by the board's ID, which a board not stored yet loses.
        if !self.board.stored.get() {
            self.save_boards();
        }
        self.keep_among(BARE_BOARDS, id, bare);
        if *self.board.shown.borrow() == id {
            self.show_board_head();
            // The filters in it hold only while it is there.
            if self.on_board() {
                self.clone().load_board();
            }
        }
    }

    /// Whether `key`, which lists boards of this computer, has one.
    fn is_among(&self, key: &str, id: &str) -> bool {
        let all = self.here.get(key);
        all.as_array()
            .is_some_and(|all| all.iter().any(|one| one == id))
    }

    fn keep_among(&self, key: &str, id: &str, on: bool) {
        let mut all = self.here.get(key);
        let mut all = all.as_array_mut().map(std::mem::take).unwrap_or_default();
        all.retain(|other| other != id);
        if on {
            all.push(json!(id));
        }
        if let Err(err) = self.here.set(key, json!(all)) {
            eprintln!("meron-gnome: cannot save the board's layout: {err}");
        }
    }

    fn minimized_key(&self, column: &ColumnSpec) -> String {
        format!("{}\n{}", self.board.shown.borrow(), column.key())
    }

    pub fn is_minimized(&self, column: &ColumnSpec) -> bool {
        self.board
            .minimized
            .borrow()
            .get(&self.minimized_key(column))
            == Some(&Value::Bool(true))
    }

    pub fn save_minimized(self: &Rc<Self>, column: &ColumnSpec, on: bool) {
        // Kept by the board's ID, which a board not stored yet loses.
        if !self.board.stored.get() {
            self.save_boards();
        }
        let key = self.minimized_key(column);
        let all: Map<String, Value> = {
            let mut all = self.board.minimized.borrow_mut();
            if on {
                all.insert(key, json!(true));
            } else {
                all.remove(&key);
            }
            all.clone()
        };
        self.save_board_pref(MINIMIZED, Value::Object(all));
    }

    pub fn board_of(&self, id: &str) -> Option<Value> {
        let boards = self.board.boards.borrow();
        boards
            .iter()
            .find(|board| str_of(board, "id") == id)
            .cloned()
    }

    /// The board on screen, or the one the board view would show.
    pub fn shown_board(&self) -> Option<Value> {
        let shown = self.board_of(&self.board.shown.borrow());
        shown.or_else(|| self.board.boards.borrow().first().cloned())
    }

    /// Change a board, keep it, and show it so in the strip.
    fn change_board(self: &Rc<Self>, id: &str, change: impl FnOnce(&mut Value)) {
        {
            let mut boards = self.board.boards.borrow_mut();
            let Some(board) = boards.iter_mut().find(|board| str_of(board, "id") == id) else {
                return;
            };
            change(board);
        }
        self.save_boards();
        self.redraw_strip();
    }

    /// Change which columns the board on screen has, and in what order.
    pub fn change_columns(self: &Rc<Self>, change: impl FnOnce(&mut Vec<ColumnSpec>)) {
        let id = self.board.shown.borrow().clone();
        self.change_board(&id, |board| {
            let before = columns(board);
            let mut now = before.clone();
            change(&mut now);
            set_columns(board, &now);
            self.follow_columns(&id, &before, &now);
        });
    }

    /// Ask for a name, and start a board with the unified inbox.
    pub fn new_board(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let Some(name) = ask::text(
                &w.window,
                t("kanban.actions.addBoard"),
                "",
                t("kanban.board.name"),
                NAME.t(),
                t("settings.calendars.create"),
            )
            .await
            else {
                return;
            };
            let board = new_board(&name, &[ColumnSpec::everywhere("inbox")]);
            let id = str_of(&board, "id");
            w.board.boards.borrow_mut().push(board);
            w.save_boards();
            w.show_board_of(&id);
            w.redraw_strip();
        });
    }

    /// Show a board, in place of whatever the window shows.
    pub fn show_board_of(self: &Rc<Self>, id: &str) {
        let other = *self.board.shown.borrow() != id;
        self.board.shown.replace(id.to_string());
        let open = self.on_board();
        self.show_board(true);
        if open && other {
            self.open_board();
        }
        self.select_shown_mailbox();
    }

    /// Delete a board, if the user is sure. Whether it went.
    pub async fn ask_to_delete_board(
        self: &Rc<Self>,
        over: &impl IsA<gtk::Widget>,
        id: &str,
    ) -> bool {
        let name = self.board_of(id).map(|board| str_of(&board, "name"));
        let name = name.unwrap_or_default();
        let title = tf("folders.delete.confirmTitle", &[("folder", &name)]);
        let body = tf("kanban.board.deleteMessage", &[("name", &name)]);
        let sure = ask::confirm(over, &title, &body, t("buttons.delete"), true).await;
        if sure {
            self.delete_board(id);
        }
        sure
    }

    fn delete_board(self: &Rc<Self>, id: &str) {
        let shown = self.on_board() && *self.board.shown.borrow() == id;
        let next = {
            let mut boards = self.board.boards.borrow_mut();
            let Some(at) = boards.iter().position(|board| str_of(board, "id") == id) else {
                return;
            };
            boards.remove(at);
            boards
                .get(at.saturating_sub(1))
                .map(|board| str_of(board, "id"))
        };
        self.save_boards();
        self.forget_web_columns(id);
        self.save_fitted(id, false);
        self.keep_among(BARE_BOARDS, id, false);
        if shown {
            match next {
                Some(next) => self.show_board_of(&next),
                None => self.show_board(false),
            }
        }
        self.redraw_strip();
    }

    /// Move a board `step` places down the strip, or up.
    pub fn move_board(self: &Rc<Self>, id: &str, step: i32) {
        {
            let mut boards = self.board.boards.borrow_mut();
            let Some(at) = boards.iter().position(|board| str_of(board, "id") == id) else {
                return;
            };
            let to = at as i32 + step;
            if to < 0 || to as usize >= boards.len() {
                return;
            }
            let board = boards.remove(at);
            boards.insert(to as usize, board);
        }
        self.save_boards();
        self.redraw_strip();
    }

    /// Columns of folders that were renamed show them under their new names.
    pub fn follow_renames(self: &Rc<Self>, account: &str, renames: &Value) {
        self.reread_views();
        self.change_folders_shown(account, |folder| {
            Some(renamed(renames, folder).unwrap_or(folder).to_string())
        });
    }

    /// Columns of folders that were deleted go.
    pub fn follow_removals(self: &Rc<Self>, account: &str, removed: &Value) {
        self.reread_views();
        let gone = |folder: &str| {
            let removed = removed.as_array();
            removed.is_some_and(|all| all.iter().any(|one| one.as_str() == Some(folder)))
        };
        self.change_folders_shown(account, |folder| {
            (!gone(folder)).then(|| folder.to_string())
        });
    }

    /// Every board's saved searches, for the core to put a tag's new name in.
    pub fn saved_searches(&self) -> Vec<String> {
        let boards = self.board.boards.borrow();
        let searches: BTreeSet<String> = boards
            .iter()
            .flat_map(columns)
            .filter_map(|column| column.query)
            .collect();
        searches.into_iter().collect()
    }

    /// Columns go on with their searches as the core now spells them: `now`
    /// has one for each of `before`.
    pub fn follow_searches(self: &Rc<Self>, before: &[String], now: &Value) {
        self.change_every_board(|column| Some(respelled(column, before, now)));
    }

    fn change_folders_shown(self: &Rc<Self>, account: &str, now: impl Fn(&str) -> Option<String>) {
        self.change_every_board(|mut column| {
            if column.account == account {
                column.folder = now(&column.folder)?;
            }
            Some(column)
        });
    }

    /// Change the columns of every board, or drop those `now` has none for.
    fn change_every_board(self: &Rc<Self>, now: impl Fn(ColumnSpec) -> Option<ColumnSpec>) {
        let mut changed = false;
        let mut moved: Vec<(ColumnSpec, ColumnSpec)> = Vec::new();
        for board in self.board.boards.borrow_mut().iter_mut() {
            let old = columns(board);
            let mut new: Vec<ColumnSpec> = Vec::new();
            for was in &old {
                let Some(column) = now(was.clone()) else {
                    continue;
                };
                if !new.contains(&column) {
                    if column != *was {
                        moved.push((was.clone(), column.clone()));
                    }
                    new.push(column);
                }
            }
            if new != old {
                set_columns(board, &new);
                self.follow_columns(&str_of(board, "id"), &old, &new);
                changed = true;
            }
        }
        if changed {
            self.move_own_filters(&moved);
            self.save_boards();
            if self.on_board() {
                self.open_board();
            } else {
                self.board.stale.set(true);
            }
        }
    }

    /// Count again the unread mail for the boards that show it.
    pub fn count_boards(self: &Rc<Self>) {
        self.count_people();
        let counting = |board: &Value| board["showUnreadBadge"] == true;
        let counted: Vec<Value> = {
            let boards = self.board.boards.borrow();
            // A smart folder's count always shows, as in Meron.
            let views = self.prefs.views();
            boards
                .iter()
                .filter(|board| counting(board))
                .cloned()
                .chain(views.iter().map(crate::views::counted_as_board))
                .collect()
        };
        // Only the latest count is shown, whichever ends last.
        let count = self.board.counts.get() + 1;
        self.board.counts.set(count);
        if counted.is_empty() && self.board.unreads.borrow().is_empty() {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let unified: Vec<String> = {
                let accounts = w.accounts.borrow();
                let spanned = accounts
                    .iter()
                    .filter(|account| account["included_in_unified"] != false);
                spanned.map(|account| str_of(account, "id")).collect()
            };
            if !counted.is_empty() {
                w.list_folders().await;
            }
            if w.board.counts.get() != count {
                return;
            }
            let now = {
                let mut listed = w.board.listed.borrow().clone();
                let (marks, since) = (&w.board.marks, w.board.listed_at.get());
                for (id, folders) in listed.iter_mut() {
                    marks.count_folders(id, folders, since, &w.accounts.borrow());
                }
                counted
                    .iter()
                    .map(|board| {
                        let unread = unread_on(board, &unified, |id| listed.get(id));
                        (str_of(board, "id"), unread)
                    })
                    .collect()
            };
            let changed = now != *w.board.unreads.borrow();
            if changed {
                w.board.unreads.replace(now);
                w.redraw_strip();
            }
        });
    }

    /// The unread messages in a board's chats, if it shows a count.
    pub fn board_chat_news(&self, board: &Value) -> u64 {
        if board["showUnreadBadge"] != true {
            return 0;
        }
        let columns = columns(board);
        let chats = columns.iter().filter(|column| column.of_chats());
        let sources: Vec<Source> = chats.map(ColumnSpec::source).collect();
        Window::news_among(&self.chats_of(&sources))
    }

    /// Read every account's folders, as stored, for the columns' names, the
    /// choice of columns and the boards' counts.
    pub async fn list_folders(self: &Rc<Self>) {
        let since = self.board.marks.now();
        let ids: Vec<String> = {
            let accounts = self.accounts.borrow();
            accounts
                .iter()
                .map(|account| str_of(account, "id"))
                .collect()
        };
        let mut all = std::collections::BTreeMap::new();
        for id in ids {
            let params = json!({ "account": id, "refresh": false });
            if let Ok(listed) = self.core.call("folders.list", params).await {
                let listed = listed["folders"].as_array().cloned().unwrap_or_default();
                all.insert(id, listed);
            }
        }
        self.board.listed.replace(all);
        self.board.listed_at.set(since);
    }

    /// A board's picture, or None for the plain tile.
    pub fn board_picture(&self, board: &Value) -> Option<gtk::gdk::Texture> {
        self.kept_picture(&str_of(board, "avatarUrl"))
    }

    /// Settings page for a board, embedded in the main Settings dialog.
    pub fn board_settings_page(
        self: &Rc<Self>,
        dialog: &crate::settings::SettingsDialog,
        id: &str,
    ) -> Option<adw::PreferencesPage> {
        let board = self.board_of(id)?;
        let (group, end) = self.board_settings_groups(
            &board,
            dialog.as_dialog().clone().upcast(),
            {
                let dialog = dialog.downgrade();
                Rc::new(move || {
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.rebuild_sidebar();
                        dialog.select("general");
                    }
                })
            },
            Some({
                let (w, dialog, id) = (Rc::downgrade(self), dialog.downgrade(), id.to_string());
                Rc::new(move || {
                    if let Some(dialog) = dialog.upgrade() {
                        if let Some(name) = w
                            .upgrade()
                            .and_then(|w| w.board_of(&id))
                            .map(|b| str_of(&b, "name"))
                        {
                            dialog.set_current_title(&name);
                        }
                        dialog.rebuild_sidebar();
                    }
                })
            }),
        );
        let page = adw::PreferencesPage::new();
        page.add(&group);
        page.add(&end);
        Some(page)
    }

    /// How the board looks, its name and place, and deleting it.
    pub fn board_settings(self: &Rc<Self>) {
        let Some(board) = self.shown_board() else {
            return;
        };
        let dialog = adw::PreferencesDialog::builder()
            .title(t("kanban.board.settings"))
            .search_enabled(false)
            .content_width(480)
            .build();
        let closing = dialog.downgrade();
        let (group, end) = self.board_settings_groups(
            &board,
            dialog.clone().upcast(),
            Rc::new(move || {
                if let Some(dialog) = closing.upgrade() {
                    dialog.close();
                }
            }),
            None,
        );
        let page = adw::PreferencesPage::new();
        page.add(&group);
        page.add(&end);
        dialog.add(&page);
        dialog.present(Some(&self.window));
    }

    fn board_settings_groups(
        self: &Rc<Self>,
        board: &Value,
        over: gtk::Widget,
        on_deleted: Rc<dyn Fn()>,
        on_changed: Option<Rc<dyn Fn()>>,
    ) -> (adw::PreferencesGroup, adw::PreferencesGroup) {
        let id = str_of(board, "id");
        let group = adw::PreferencesGroup::new();

        let name = adw::EntryRow::builder()
            .title(t("kanban.board.name"))
            .text(str_of(board, "name"))
            .show_apply_button(true)
            .build();
        let (w, of, changed) = (Rc::downgrade(self), id.clone(), on_changed.clone());
        name.connect_apply(move |row| {
            let Some(w) = w.upgrade() else { return };
            let typed = row.text().trim().to_string();
            if typed.is_empty() {
                // A board has a name: it keeps the one it had.
                if let Some(board) = w.board_of(&of) {
                    row.set_text(&str_of(&board, "name"));
                }
                return;
            }
            w.change_board(&of, |board| board["name"] = json!(typed));
            w.show_board_look();
            if let Some(cb) = &changed {
                cb();
            }
        });
        group.add(&name);

        // Kept at once, so whoever asks hears it took.
        let look = |key: &'static str| {
            let (w, id, changed) = (Rc::downgrade(self), id.clone(), on_changed.clone());
            move |value: Value| {
                if let Some(w) = w.upgrade() {
                    w.change_board(&id, |board| {
                        if let Some(board) = board.as_object_mut() {
                            if value.is_null() || value == "" || value == false {
                                board.remove(key);
                            } else {
                                board.insert(key.to_string(), value);
                            }
                        }
                    });
                    w.show_board_look();
                    if let Some(cb) = &changed {
                        cb();
                    }
                }
            }
        };
        let avatar = crate::avatar::new(40, None, false);
        avatar.set_icon_name(Some("meron-board-symbolic"));
        avatar.set_custom_image(self.board_picture(board).as_ref());
        let set = look("avatarUrl");
        group.add(&self.picture_choice(&id, &avatar, move |url| {
            set(json!(url));
            async { true }
        }));
        let set = look("wallpaper");
        group.add(&self.wallpaper_choice(
            t("theme.fields.background"),
            &id,
            &board["wallpaper"],
            move |chosen| {
                set(chosen);
                async { true }
            },
        ));
        let badge = adw::SwitchRow::builder()
            .title(t("settings.appearance.showUnreadAccountBadge"))
            .subtitle(t("kanban.board.showUnreadBadgeHint"))
            .active(board["showUnreadBadge"] == true)
            .build();
        let (set, w) = (look("showUnreadBadge"), Rc::downgrade(self));
        badge.connect_active_notify(move |row| {
            set(json!(row.is_active()));
            if let Some(w) = w.upgrade() {
                w.count_boards();
            }
        });
        group.add(&badge);

        let end = adw::PreferencesGroup::new();
        let delete = adw::ButtonRow::builder()
            .title(t("kanban.board.delete"))
            .build();
        delete.add_css_class("destructive-action");
        let (w, over) = (Rc::downgrade(self), over.downgrade());
        delete.connect_activated(move |_| {
            let (Some(w), Some(over)) = (w.upgrade(), over.upgrade()) else {
                return;
            };
            let (id, on_deleted) = (id.clone(), on_deleted.clone());
            glib::spawn_future_local(async move {
                if w.ask_to_delete_board(&over, &id).await {
                    on_deleted();
                }
            });
        });
        end.add(&delete);
        (group, end)
    }

    /// Carry out what dropping a card on a column does, and say so.
    pub async fn drop_card(
        self: Rc<Self>,
        card: Card,
        to: ColumnSpec,
        name: String,
        what: Dropped,
    ) {
        let feeds = self
            .account(&card.account)
            .is_some_and(|account| is_feeds(&account));
        let tags = |add: &Option<String>, remove: &Option<String>| {
            json!({
                "thread_id": card.thread,
                "folder": card.folder,
                "add": add.iter().collect::<Vec<_>>(),
                "remove": remove.iter().collect::<Vec<_>>(),
            })
        };
        let place = json!({
            "thread_id": card.thread,
            "target_account_id": to.account,
            "target_folder_id": to.folder,
        });
        // Nothing found to move is told as an answer, not as an error.
        let some = |result: Value, key: &str| match result[key].as_i64() {
            Some(..=0) => Err(t("kanban.move.noMatchingMessages").to_string()),
            _ => Ok(()),
        };
        // Mail that moves is off its column at once, and back if refused.
        let leaves = matches!(what, Dropped::Move { .. }) && !feeds;
        let mut ticket = None;
        if leaves {
            if self.board.marks.is_leaving(&card.thread) {
                return;
            }
            let row = self.listed_as(&card.thread).unwrap_or_else(|| {
                json!({
                    "thread_id": card.thread,
                    "account_id": card.account,
                    "folder_id": card.folder,
                })
            });
            self.close_leaving(std::slice::from_ref(&card.thread), None);
            let begun = self.show_leaving(&[row])[0];
            self.mark_turn(begun).await;
            ticket = Some(begun);
        }
        let done = match &what {
            Dropped::Nothing | Dropped::Refused(_) => return,
            Dropped::Tag { add, remove } => {
                let result = self.core.call("mail.setTags", tags(add, remove)).await;
                result.map(|_| String::new())
            }
            Dropped::Copy => match self.core.call("mail.copy", place).await {
                Ok(result) => {
                    some(result, "copied").map(|()| tf("common.copiedTo", &[("place", &name)]))
                }
                Err(err) => Err(err),
            },
            Dropped::Move { .. } if feeds => {
                let folder = if to.inbox() { "" } else { &to.folder };
                let params = json!({
                    "thread_id": card.thread,
                    "target_account_id": to.account,
                    "folder": folder,
                });
                let result = self.core.call("rss.moveFeed", params).await;
                result.map(|_| tf("common.movedTo", &[("place", &name)]))
            }
            Dropped::Move { untag } => {
                // First, while the conversation still has this ID.
                let untagged = match untag {
                    Some(_) => self.core.call("mail.setTags", tags(&None, untag)).await,
                    None => Ok(Value::Null),
                };
                let moved = match untagged {
                    Ok(_) => match self.core.call("mail.move", place).await {
                        Ok(result) => some(result, "moved"),
                        Err(err) => Err(err),
                    },
                    Err(err) => Err(err),
                };
                if moved.is_err() && untag.is_some() {
                    let _ = self.core.call("mail.setTags", tags(untag, &None)).await;
                }
                moved.map(|()| tf("common.movedTo", &[("place", &name)]))
            }
        };
        if let Some(ticket) = ticket {
            self.board.marks.end(ticket, done.is_ok());
            if done.is_err() {
                self.put_back(std::slice::from_ref(&card.thread));
            }
        }
        let moved = done.is_ok();
        match done {
            Ok(text) => {
                if matches!(what, Dropped::Move { .. }) {
                    // It has another ID where it is now.
                    self.close_tabs(|open| open == card.thread);
                }
                if !text.is_empty() {
                    self.say(&text);
                }
            }
            Err(err) => {
                let failed = match what {
                    Dropped::Copy => t("mail.toast.copyFailed"),
                    Dropped::Tag { .. } => t("mobile.status.messageUpdateFailed"),
                    _ => t("kanban.move.failed"),
                };
                self.say(&because(failed, &err));
            }
        }
        if leaves {
            if moved {
                self.search_is_stale(true);
            }
            self.marks_ended(&[]);
        } else {
            self.reload_quiet();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_moves_to_the_end_of_another_board() {
        let [inbox, work] = ["INBOX", "Work"].map(|folder| ColumnSpec::new("me", folder));
        let mut search = inbox.clone();
        search.query = Some("is:unread".into());
        let mut boards = [
            new_board("One", &[inbox.clone(), search.clone()]),
            new_board("Two", &[work.clone(), inbox.clone()]),
        ];
        let [one, two] = [&boards[0], &boards[1]].map(|board| str_of(board, "id"));
        // It is there already.
        assert!(!move_column(&mut boards, &inbox, &one, &two));
        assert!(!move_column(&mut boards, &search, &one, "gone"));
        assert_eq!(columns(&boards[0]), [inbox.clone(), search.clone()]);
        assert!(move_column(&mut boards, &search, &one, &two));
        assert_eq!(columns(&boards[0]), std::slice::from_ref(&inbox));
        assert_eq!(columns(&boards[1]), [work, inbox, search]);
    }

    #[test]
    fn boards_are_read_as_meron_stores_them() {
        assert_eq!(known(&Value::Null), None);
        assert_eq!(known(&json!([])), Some(vec![]));
        let stored = json!([
            { "id": "a", "name": " ", "columns": [
                { "accountId": "unified", "folderId": "inbox" },
                { "accountId": "unified", "folderId": "inbox" },
                { "accountId": "", "folderId": "inbox" },
                { "accountId": "x", "folderId": "INBOX", "query": "from:bob\n is:unread " },
            ], "later": 1 },
            { "id": "a", "name": "Again" },
            { "name": "No ID" },
        ]);
        let boards = known(&stored).unwrap();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0]["name"], NAME.t());
        // What another version keeps in it stays.
        assert_eq!(boards[0]["later"], 1);
        let shown = columns(&boards[0]);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[1].query.as_deref(), Some("from:bob is:unread"));
        assert_eq!(shown[1].key(), "x\nINBOX\nfrom:bob is:unread");
    }

    fn accounts() -> Vec<Value> {
        vec![
            json!({ "id": "a" }),
            json!({ "id": "b", "included_in_unified": false }),
            json!({ "id": "f", "provider": "rss" }),
            json!({ "id": "g", "provider": "rss" }),
        ]
    }

    fn tagged(account: &str, tag: &str) -> ColumnSpec {
        let mut column = ColumnSpec::new(account, "inbox");
        column.query = Some(format!("tag:{tag}"));
        column
    }

    fn card(account: &str, folder: &str) -> Card {
        Card {
            account: account.into(),
            folder: folder.into(),
            ..Card::default()
        }
    }

    #[test]
    fn a_card_moves_or_is_copied_to_a_folder() {
        let (all, accounts) = (ColumnSpec::everywhere("inbox"), accounts());
        let to = |folder: &str, copy| {
            let target = ColumnSpec::new("a", folder);
            dropped(&all, &target, &card("a", "INBOX"), &accounts, copy)
        };
        assert_eq!(to("Work", false), Dropped::Move { untag: None });
        assert_eq!(to("Work", true), Dropped::Copy);
        // It is there already.
        assert_eq!(to("inbox", false), Dropped::Nothing);
    }

    #[test]
    fn a_card_is_refused_where_it_cant_go() {
        let (source, accounts) = (ColumnSpec::new("a", "INBOX"), accounts());
        let mail = card("a", "INBOX");
        let refused = |target: &ColumnSpec, card: &Card| {
            matches!(
                dropped(&source, target, card, &accounts, false),
                Dropped::Refused(_)
            )
        };
        assert!(refused(&ColumnSpec::everywhere("archive"), &mail));
        assert!(refused(&ColumnSpec::new("f", "inbox"), &mail));
        assert!(refused(&ColumnSpec::new("a", "Work"), &card("f", "inbox")));
        let mut search = ColumnSpec::new("a", "INBOX");
        search.query = Some("from:bob".into());
        assert!(refused(&search, &mail));
        assert!(!refused(&ColumnSpec::new("g", "News"), &card("f", "inbox")));
        // A tag column that would never list it.
        assert!(refused(&tagged("unified", "x"), &card("b", "INBOX")));
        let trashed = Card {
            role: "trash".into(),
            ..mail
        };
        assert!(refused(&tagged("a", "x"), &trashed));
    }

    #[test]
    fn a_tag_column_changes_tags() {
        let accounts = accounts();
        let (todo, done) = (tagged("a", "Todo"), tagged("a", "done"));
        let mail = card("a", "INBOX");
        assert_eq!(
            dropped(&todo, &done, &mail, &accounts, false),
            Dropped::Tag {
                add: Some("done".into()),
                remove: Some("todo".into())
            }
        );
        assert_eq!(
            dropped(&todo, &done, &mail, &accounts, true),
            Dropped::Tag {
                add: Some("done".into()),
                remove: None
            }
        );
        // Dropped on its own folder, it only leaves the column.
        assert_eq!(
            dropped(
                &todo,
                &ColumnSpec::new("a", "INBOX"),
                &mail,
                &accounts,
                false
            ),
            Dropped::Tag {
                add: None,
                remove: Some("todo".into())
            }
        );
        assert_eq!(
            dropped(
                &todo,
                &ColumnSpec::new("a", "Work"),
                &mail,
                &accounts,
                false
            ),
            Dropped::Move {
                untag: Some("todo".into())
            }
        );
    }

    #[test]
    fn a_saved_search_follows_a_renamed_tag() {
        let (before, now) = (["tag:old".to_string()], json!(["tag:new"]));
        let column = respelled(tagged("a", "old"), &before, &now);
        assert_eq!(column.query.as_deref(), Some("tag:new"));
        let other = tagged("a", "other");
        assert!(respelled(other.clone(), &before, &now) == other);
        let plain = ColumnSpec::new("a", "INBOX");
        assert!(respelled(plain.clone(), &before, &now) == plain);
    }

    #[test]
    fn a_folder_on_a_board_twice_counts_once() {
        let a = vec![
            json!({ "name": "INBOX", "role": "inbox", "unread": 3 }),
            json!({ "name": "Work", "role": "folder", "unread": 2 }),
        ];
        let b = vec![json!({ "name": "INBOX", "role": "inbox", "unread": 5 })];
        let listed = |id: &str| match id {
            "a" => Some(&a),
            "b" => Some(&b),
            _ => None,
        };
        let board = new_board(
            "x",
            &[
                ColumnSpec::everywhere("inbox"),
                ColumnSpec::new("a", "inbox"),
                ColumnSpec::new("a", "Work"),
                tagged("a", "x"),
            ],
        );
        let unified = ["a".to_string(), "b".to_string()];
        // The inbox has two spellings here, and one folder behind them.
        assert_eq!(unread_on(&board, &unified, listed), 10);
    }

    #[test]
    fn marking_a_folder_read_covers_its_own_mail() {
        let accounts = [
            json!({ "id": "a" }),
            json!({ "id": "apart", "included_in_unified": false }),
            json!({ "id": "news", "provider": "rss" }),
        ];
        let row = |account: &str, folder: &str, role: &str| json!({ "account_id": account, "folder_id": folder, "folder_role": role });
        let covers = |spec: ColumnSpec, row: Value| spec.covers(&row, &accounts);
        let every = || ColumnSpec::everywhere("sent");
        assert!(covers(every(), row("a", "Sent Mail", "sent")));
        assert!(!covers(every(), row("a", "INBOX", "inbox")));
        assert!(!covers(every(), row("apart", "Sent", "sent")));
        assert!(!covers(
            ColumnSpec::everywhere("inbox"),
            row("news", "INBOX", "inbox")
        ));
        assert!(covers(
            ColumnSpec::new("a", "inbox"),
            row("a", "INBOX", "inbox")
        ));
        assert!(!covers(
            ColumnSpec::new("a", "inbox"),
            row("a", "Work", "folder")
        ));
        assert!(covers(
            ColumnSpec::new("news", "inbox"),
            row("news", "Tech", "folder")
        ));
        assert!(!covers(
            ColumnSpec::new("news", "Tech"),
            row("news", "Art", "folder")
        ));
        assert!(!covers(tagged("a", "x"), row("a", "INBOX", "inbox")));
    }
}
