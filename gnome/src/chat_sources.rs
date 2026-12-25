//! Chats in places made for mail folders, as in Meron: a board's column or a
//! smart folder. There an account of a chat service goes by `chat:<id>`, and
//! what stands for a folder is all of its chats, a space or a single chat. A
//! chat listed among mail carries an ID like a conversation's, so both can be
//! rows of one list, and opens in the tabs beside it.

use super::board::Filter;
use super::chat_pane::{Pane, newest_of};
use super::chats::{ChatKey, is_waiting, key_of, news_in, service_name};
use super::{Target, Window, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::rc::Rc;

const PREFIX: &str = "chat:";
const ALL: &str = "all";
const SPACE: &str = "space-";
const ONE: &str = "chat-";
/// How many messages are read to find the newest one.
const NEWEST: usize = 50;

/// An account, as a chat source or one of mail, and the folder of it.
pub type Source = (String, String);

/// The chat account that `account` names, if it isn't one of mail.
pub fn chat_account_of(account: &str) -> Option<&str> {
    account.strip_prefix(PREFIX)
}

/// The ID a chat goes by among conversations.
fn row_id((account, chat): &ChatKey) -> String {
    format!("{PREFIX}{account}/{chat}")
}

/// Whether a row of a list is a chat rather than mail.
pub fn is_chat(row: &Value) -> bool {
    row["thread_id"]
        .as_str()
        .is_some_and(|id| id.starts_with(PREFIX))
}

/// What a source lists of `chats`, in their order.
fn chats_in(source: &Source, chats: &[Value], spaces: &[Value]) -> Vec<Value> {
    let (account, folder) = source;
    let Some(account) = chat_account_of(account) else {
        return Vec::new();
    };
    let space = space_of(source, spaces);
    let listed = |chat: &&Value| {
        let id = &chat["id"];
        str_of(chat, "account_id") == account
            && match folder.strip_prefix(ONE) {
                _ if folder == ALL => true,
                Some(one) => id.as_i64().is_some_and(|id| id.to_string() == one),
                None => space.is_some_and(|space| {
                    let own = space["chat_ids"].as_array();
                    own.is_some_and(|own| own.contains(id))
                }),
            }
    };
    chats.iter().filter(listed).cloned().collect()
}

/// The space a source lists, if that is what it is.
fn space_of<'a>((account, folder): &Source, spaces: &'a [Value]) -> Option<&'a Value> {
    let (account, id) = (chat_account_of(account)?, folder.strip_prefix(SPACE)?);
    spaces.iter().find(|space| {
        str_of(space, "account_id") == account && plain(&space["id"]).as_deref() == Some(id)
    })
}

/// An ID as text, be it a number or text already.
fn plain(id: &Value) -> Option<String> {
    match id {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Mail and chats as one list, newest first; the mail is in that order
/// already.
pub fn mixed(threads: Vec<Value>, mut chats: Vec<Value>) -> Vec<Value> {
    let date_of = |chat: &Value| chat["last_date"].as_i64().unwrap_or_default();
    chats.sort_by_key(|chat| std::cmp::Reverse(date_of(chat)));
    let mut left = chats.into_iter().peekable();
    let mut rows = Vec::new();
    for thread in threads {
        let date = thread["date"].as_i64().unwrap_or_default() * 1000;
        while let Some(chat) = left.next_if(|chat| date_of(chat) >= date) {
            rows.push(chat);
        }
        rows.push(thread);
    }
    rows.extend(left);
    rows
}

/// Something that can be picked of a chat account: what it is as a folder,
/// and as people read it.
pub struct Choice {
    pub source: Source,
    pub name: String,
}

impl Window {
    /// What can be picked of a chat account, `single` with each chat too.
    pub fn chat_source_choices(&self, account: &Value, single: bool) -> Vec<Choice> {
        let id = str_of(account, "id");
        let choice = |folder: String, name: String| Choice {
            source: (format!("{PREFIX}{id}"), folder),
            name,
        };
        let mut choices = vec![choice(ALL.to_string(), "All Chats".to_string())];
        let own = |one: &&Value| str_of(one, "account_id") == id;
        for space in self.chats.folders.borrow().iter().filter(own) {
            if let Some(id) = plain(&space["id"]) {
                choices.push(choice(format!("{SPACE}{id}"), str_of(space, "title")));
            }
        }
        if single {
            for chat in self.chats.list.borrow().iter().flatten().filter(own) {
                let folder = format!("{ONE}{}", key_of(chat).1);
                choices.push(choice(folder, self.chats.title(chat)));
            }
        }
        choices
    }

    /// A chat account by its service and name.
    pub fn chat_account_label(&self, account: &Value) -> String {
        let service = str_of(account, "service");
        format!("{} · {}", service_name(&service), str_of(account, "name"))
    }

    /// The chat account a source is of, if it is on this computer.
    pub fn source_account(&self, account: &str) -> Option<Value> {
        self.chats.account(chat_account_of(account)?)
    }

    /// What a column of chats is called: its space, or else its account.
    pub fn chat_source_title(&self, source: &Source) -> String {
        if let Some(space) = space_of(source, &self.chats.folders.borrow()) {
            return str_of(space, "title");
        }
        self.source_account(&source.0).map_or_else(
            || "Chats".to_string(),
            |account| self.chat_account_label(&account),
        )
    }

    /// The chats that `sources` list, each once, as rows among mail.
    pub fn chats_of(&self, sources: &[Source]) -> Vec<Value> {
        let list = self.chats.list.borrow();
        let chats = list.as_deref().unwrap_or_default();
        let spaces = self.chats.folders.borrow();
        let mut seen = BTreeSet::new();
        sources
            .iter()
            .flat_map(|source| chats_in(source, chats, &spaces))
            .filter_map(|mut chat| {
                let id = row_id(&key_of(&chat));
                chat["thread_id"] = json!(id);
                seen.insert(id).then_some(chat)
            })
            .collect()
    }

    /// Those of `chats` that a list shows with this filter and these words.
    /// The open one stays, though it is read by now.
    pub fn chats_passing(&self, chats: Vec<Value>, filter: Filter, words: &str) -> Vec<Value> {
        let words = words.trim().to_lowercase();
        let open = self.open_thread_id.borrow().clone();
        let passes = |chat: &Value| {
            let shown = match filter {
                Filter::All => true,
                Filter::Unread => {
                    chat["unread"].as_u64().unwrap_or_default() > 0
                        || chat["invited"] == true
                        || chat["thread_id"].as_str() == open.as_deref()
                }
                Filter::Starred => false,
            };
            shown && self.chats.title(chat).to_lowercase().contains(&words)
        };
        chats.into_iter().filter(passes).collect()
    }

    /// Why a column of chats lists none.
    pub fn no_chats_text(&self, account: &str) -> String {
        let error = self.chats.load_error.borrow().clone();
        if self.chats.list.borrow().is_none() {
            return if error.is_empty() {
                "Loading chats…".to_string()
            } else {
                error
            };
        }
        match self.source_account(account) {
            Some(_) => "No Chats Yet".to_string(),
            None => "This chat account isn’t on this computer".to_string(),
        }
    }

    /// Mark the chats that `sources` list as read. Whether all of it took.
    pub async fn mark_chats_read(self: &Rc<Self>, sources: &[Source]) -> bool {
        let mut done = true;
        // One by one: a service may turn away who asks for much at once.
        for chat in self.chats_of(sources) {
            let key = key_of(&chat);
            let unread = chat["unread"].as_u64().unwrap_or_default();
            if unread == 0 || is_waiting(&chat) || self.chats.is_paused(&key.0) {
                continue;
            }
            if let Err(err) = self.mark_chat_read(&key).await {
                eprintln!("meron-gnome: chat.markRead: {err}");
                done = false;
            }
        }
        self.load_chats();
        done
    }

    async fn mark_chat_read(&self, (account, chat): &ChatKey) -> Result<(), String> {
        let of = json!({ "account_id": account, "chat_id": chat });
        let mut read = of.clone();
        read["before"] = json!("");
        read["limit"] = json!(NEWEST);
        let mut page = self.core.call("chat.messages", read.clone()).await?;
        if page["missing_newest"] == true {
            let mut fetch = of;
            fetch["before"] = json!(0);
            self.core.call("chat.fetch", fetch).await?;
            page = self.core.call("chat.messages", read).await?;
        }
        let messages = page["messages"].as_array().cloned().unwrap_or_default();
        if let Some(newest) = newest_of(&messages) {
            let params = json!({ "account_id": account, "message_id": newest });
            self.core.call("chat.markRead", params).await?;
        }
        Ok(())
    }

    /// The unread messages in `chats` that count as news.
    pub fn news_among(chats: &[Value]) -> u64 {
        chats.iter().map(news_in).sum()
    }

    /// Show a chat in the tabs beside the mail list or the board, at its
    /// newest message or at `target`.
    pub fn show_chat_beside(
        self: &Rc<Self>,
        key: &ChatKey,
        thread: &str,
        target: i64,
        place: Target,
    ) {
        let id = row_id(key);
        // It is written in at one place only.
        self.close_chat(key);
        if place == Target::Current
            && let Some(overtaken) = self.open_thread_id.replace(Some(id.clone()))
            && overtaken != id
        {
            self.preview.drop_pending(&overtaken);
        }
        let pages = (0..self.tabs.n_pages()).map(|at| self.tabs.nth_page(at));
        let mut pages = pages.filter(|page| page.keyword().is_some_and(|open| open == id));
        if let Some(page) = pages.next() {
            if place == Target::NewTab {
                self.keep_thread(&id);
            }
            let there = self.chats.open_panes().into_iter().find(|pane| {
                let root = pane.root.upgrade();
                root.is_some_and(|root| root.is_ancestor(&page.child()))
            });
            match there.filter(|pane| pane.thread == thread) {
                Some(pane) if target != 0 => pane.go_to(target),
                Some(pane) => pane.go_to_end(),
                None => {
                    if let Ok(slot) = page.child().downcast::<adw::Bin>() {
                        slot.set_child(None::<&gtk::Widget>);
                        slot.set_child(Some(&Pane::open(self, key.clone(), thread, target)));
                    }
                }
            }
            self.tabs.set_selected_page(&page);
            self.reveal_reader();
            return;
        }
        let title = self
            .chats
            .chat(key)
            .map_or_else(|| "Chat".to_string(), |chat| self.chats.title(&chat));
        let root = Pane::open(self, key.clone(), thread, target);
        self.show(&id, &root, &title, "user-available-symbolic", place);
    }

    /// Close the tabs of a chat, or of all of an account's.
    pub fn close_chat_tabs(&self, account: &str, chat: Option<i64>) {
        let all = format!("{PREFIX}{account}/");
        let one = chat.map(|chat| row_id(&(account.to_string(), chat)));
        let gone = |open: &str| match &one {
            Some(one) => open == one,
            None => open.starts_with(&all),
        };
        // What is being written is kept at once, not when the tab has faded.
        for page in (0..self.tabs.n_pages()).map(|at| self.tabs.nth_page(at)) {
            if page.keyword().is_some_and(|open| gone(&open))
                && let Ok(slot) = page.child().downcast::<adw::Bin>()
            {
                slot.set_child(None::<&gtk::Widget>);
            }
        }
        self.close_tabs(gone);
    }

    /// The chats were read again: lists of them among mail follow.
    pub fn show_chats_elsewhere(self: &Rc<Self>) {
        if self.board_open() {
            self.load_chat_columns();
        } else if self.lists_chats() && self.search.text().is_empty() {
            // What a search found on the servers may not be stored.
            let w = self.clone();
            glib::idle_add_local_once(move || w.load_threads(super::Load::Quiet));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chats() -> Vec<Value> {
        vec![
            json!({ "id": 1, "account_id": "a", "last_date": 5000 }),
            json!({ "id": 2, "account_id": "a", "last_date": 3000 }),
            json!({ "id": 1, "account_id": "b", "last_date": 1000 }),
        ]
    }

    fn ids(rows: &[Value]) -> Vec<i64> {
        rows.iter().filter_map(|row| row["id"].as_i64()).collect()
    }

    fn source(account: &str, folder: &str) -> Source {
        (account.to_string(), folder.to_string())
    }

    #[test]
    fn a_source_lists_an_account_a_space_or_one_chat() {
        let spaces = [json!({ "id": 7, "account_id": "a", "title": "Work", "chat_ids": [2] })];
        let listed = |account, folder| ids(&chats_in(&source(account, folder), &chats(), &spaces));
        assert_eq!(listed("chat:a", "all"), [1, 2]);
        assert_eq!(listed("chat:b", "all"), [1]);
        assert_eq!(listed("chat:a", "chat-1"), [1]);
        assert_eq!(listed("chat:a", "space-7"), [2]);
        // Of another account, gone, or one of mail.
        assert!(listed("chat:b", "space-7").is_empty());
        assert!(listed("chat:a", "space-8").is_empty());
        assert!(listed("a", "all").is_empty());
    }

    #[test]
    fn chats_stand_among_mail_by_date() {
        let mail = |id, date| json!({ "id": id, "thread_id": "x#INBOX#1", "date": date });
        let rows = mixed(vec![mail(10, 4), mail(11, 2)], chats());
        assert_eq!(ids(&rows), [1, 10, 2, 11, 1]);
        assert_eq!(ids(&mixed(Vec::new(), chats())), [1, 2, 1]);
    }

    #[test]
    fn a_chat_is_told_from_mail() {
        let id = row_id(&("a".to_string(), 1));
        assert!(is_chat(&json!({ "thread_id": id })));
        assert!(!is_chat(&json!({ "thread_id": "ada@example.org#INBOX#1" })));
        assert!(!is_chat(&json!({})));
        assert!(super::super::reader::MailThread::parse(&id).is_none());
    }
}
