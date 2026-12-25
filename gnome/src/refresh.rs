//! Keeping an open conversation up to date: the core fetches what is missing
//! from it as it is opened, such as one's own replies from Sent, and mail
//! arrives while it is read. As in Meron, it is read again when the core says
//! its account's mail changed.

use super::reader::{Drawn, MailThread, is_draft, with};
use super::{Window, fold, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

/// Told as an account's mail changes.
pub type Watch = Rc<dyn Fn()>;

/// By account.
type Watched = (String, Weak<dyn Fn()>);

#[derive(Default)]
pub struct Watches(RefCell<Vec<Watched>>);

/// How far the date of a sent reply's copy may be from when it was sent.
const COPY_WINDOW: i64 = 10 * 60;

/// What a message can change in without looking any different.
const UNSEEN: [&str; 3] = ["unread", "seen", "starred"];

impl Window {
    /// Tell `watch` when mail of `account` changes, for as long as its owner
    /// keeps it.
    pub fn watch_mail(&self, account: &str, watch: &Watch) {
        let mut watches = self.mail_watches.0.borrow_mut();
        watches.retain(|(_, old)| old.strong_count() > 0);
        watches.push((account.to_string(), Rc::downgrade(watch)));
    }

    /// The core changed what it stores of an account, or of any when `detail`
    /// names none: its open conversations look again.
    pub fn conversations_changed(&self, detail: &Value) {
        let account = str_of(detail, "account");
        let watches: Vec<Watch> = self
            .mail_watches
            .0
            .borrow()
            .iter()
            .filter(|(of, _)| account.is_empty() || *of == account)
            .filter_map(|(_, watch)| watch.upgrade())
            .collect();
        for watch in watches {
            watch();
        }
    }
}

/// The unread messages of `now` that `before` did not have. One shown before
/// is not among them: it was marked unread again, and stays so.
pub fn arrived(before: &[Value], now: &[Value]) -> Vec<String> {
    let known: HashSet<String> = before.iter().map(|one| str_of(one, "id")).collect();
    now.iter()
        .filter(|message| message["unread"] == true)
        .map(|message| str_of(message, "id"))
        .filter(|id| !known.contains(id))
        .collect()
}

/// What arrived in an open conversation, read as it is seen there. As in
/// Meron, each message counts as read once its end was on screen, in a window
/// in use, for as long as Preferences says.
pub struct Arrivals {
    window: Weak<Window>,
    ids: MailThread,
    messages: Weak<RefCell<Vec<Value>>>,
    bodies: Weak<fold::Bodies>,
    rows: Weak<RefCell<Vec<Drawn>>>,
    /// Those not read yet, and for how many seconds each was seen.
    waiting: RefCell<Vec<(String, u32)>>,
    looking: Cell<bool>,
}

impl Arrivals {
    pub fn new(
        window: Weak<Window>,
        ids: &MailThread,
        messages: Weak<RefCell<Vec<Value>>>,
        bodies: Weak<fold::Bodies>,
        rows: Weak<RefCell<Vec<Drawn>>>,
    ) -> Arrivals {
        Arrivals {
            window,
            ids: ids.clone(),
            messages,
            bodies,
            rows,
            waiting: RefCell::default(),
            looking: Cell::new(false),
        }
    }

    /// Mark the messages `arrived` read, each once it was seen.
    pub fn read_once_seen(self: &Rc<Self>, arrived: Vec<String>) {
        let arrived = arrived.into_iter().map(|id| (id, 0));
        self.waiting.borrow_mut().extend(arrived);
        if self.waiting.borrow().is_empty() || self.looking.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            // Drawn first.
            glib::timeout_future(std::time::Duration::from_millis(300)).await;
            while this.look().await {
                glib::timeout_future_seconds(1).await;
            }
            this.waiting.borrow_mut().clear();
            this.looking.set(false);
        });
    }

    /// Look once, and mark what was seen for long enough. False when there is
    /// nothing left to wait for.
    async fn look(&self) -> bool {
        let (Some(w), Some(messages)) = (self.window.upgrade(), self.messages.upgrade()) else {
            return false;
        };
        let Some(needed) = w.prefs.read_after() else {
            return false;
        };
        let due: Vec<Value> = {
            let messages = messages.borrow();
            let mut due = Vec::new();
            self.waiting.borrow_mut().retain_mut(|(id, seen)| {
                // Read elsewhere, or gone.
                let Some(message) = messages
                    .iter()
                    .find(|one| str_of(one, "id") == *id && one["unread"] == true)
                else {
                    return false;
                };
                if !self.is_seen(id) {
                    *seen = 0;
                    return true;
                }
                if *seen >= needed {
                    due.push(message.clone());
                    return false;
                }
                *seen += 1;
                true
            });
            due
        };
        if !due.is_empty() {
            for message in &due {
                // In the folder it is in, which may not be the conversation's.
                let Some(raw) = crate::message_window::raw_of(message) else {
                    continue;
                };
                let of = json!({ "folder": raw["folder"], "uids": [raw["uid"]], "seen": true });
                let params = with(self.ids.params(), of);
                if let Err(err) = w.core.call("messages.markRead", params).await {
                    w.say(&err);
                    continue;
                }
                let id = str_of(message, "id");
                for shown in messages.borrow_mut().iter_mut() {
                    if str_of(shown, "id") == id {
                        shown["unread"] = json!(false);
                    }
                }
            }
            w.reload_quiet();
        }
        !self.waiting.borrow().is_empty()
    }

    fn is_seen(&self, id: &str) -> bool {
        let (Some(bodies), Some(rows)) = (self.bodies.upgrade(), self.rows.upgrade()) else {
            return false;
        };
        let row = rows
            .borrow()
            .iter()
            .find(|(of, _)| of == id)
            .and_then(|(_, row)| row.upgrade());
        row.is_some_and(|row| {
            let in_use = row
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|window| window.is_active());
            in_use && bodies.shows_end_of(&row)
        })
    }
}

fn looks_same(a: &Value, b: &Value) -> bool {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return a == b;
    };
    let seen = |key: &&String| !UNSEEN.contains(&key.as_str());
    a.keys().filter(seen).count() == b.keys().filter(seen).count()
        && a.iter()
            .filter(|(key, _)| seen(key))
            .all(|(key, value)| b.get(key) == Some(value))
}

/// Whether a message's text is still on its way: the core tells once it is
/// there.
fn is_coming(message: &Value) -> bool {
    message["body_missing"] == true && message["body_loading"] == true
}

/// A conversation showing `shown`, once `read` from the store again: its
/// messages, and whether they look any different. `more` says the
/// conversation goes on before what was read.
pub fn merge(shown: &[Value], read: Vec<Value>, more: bool) -> (Vec<Value>, bool) {
    // Moved or deleted as a whole: it stays until the reader leaves it.
    if read.is_empty() {
        return (shown.to_vec(), false);
    }
    let id = |message: &Value| str_of(message, "id");
    let date = |message: &Value| message["date"].as_i64().unwrap_or(0);
    let known: HashSet<String> = shown.iter().map(id).collect();
    let drafts: HashSet<String> = shown
        .iter()
        .filter(|message| is_draft(message))
        .map(|message| str_of(message, "message_id"))
        .collect();
    let copies = copies(shown, &read, &known);

    let first = date(&read[0]);
    let read_ids: HashSet<String> = read.iter().map(id).collect();
    // What was shown and is not in what was read, but still belongs.
    let mut messages: Vec<Value> = shown
        .iter()
        .filter(|message| {
            if fold::is_stand_in(&id(message)) {
                !copies.contains(&id(message))
            } else {
                more && date(message) <= first && !read_ids.contains(&id(message))
            }
        })
        .cloned()
        .collect();
    for message in read {
        let old = shown.iter().find(|old| id(old) == id(&message));
        let missing = message["body_missing"] == true;
        match old {
            // Never back to a message without its text.
            Some(old) if missing && old["body_missing"] != true => messages.push(old.clone()),
            Some(_) => messages.push(message),
            // Told again once its text is there.
            None if is_coming(&message) => {}
            // One being written, here or elsewhere, is saved again and again.
            None if is_draft(&message) && !drafts.contains(&str_of(&message, "message_id")) => {}
            None => messages.push(message),
        }
    }
    // Stable: those of one moment stay as the core has them.
    messages.sort_by_key(date);
    let differs = messages.len() != shown.len()
        || messages
            .iter()
            .zip(shown)
            .any(|(new, old)| !looks_same(new, old));
    (messages, differs)
}

/// The stand-ins for sent replies whose copies from the server are in `read`.
/// Servers may rewrite the Message-ID and the text, so a copy is one of mine
/// not shown before, from about then: the one saying the same, or else the
/// nearest in time.
fn copies(shown: &[Value], read: &[Value], known: &HashSet<String>) -> HashSet<String> {
    let date = |message: &Value| message["date"].as_i64().unwrap_or(0);
    let mut candidates: Vec<&Value> = read
        .iter()
        .filter(|message| {
            message["outgoing"] == true
                && !is_draft(message)
                // Not shown yet, so it takes no place.
                && !is_coming(message)
                && !known.contains(&str_of(message, "id"))
        })
        .collect();
    let mut waiting: Vec<&Value> = shown
        .iter()
        .filter(|message| fold::is_stand_in(&str_of(message, "id")))
        .collect();
    let mut found = HashSet::new();
    for same_text in [true, false] {
        waiting.retain(|local| {
            let nearest = candidates
                .iter()
                .enumerate()
                .filter(|(_, copy)| {
                    !same_text || fold::copy_says(&str_of(copy, "body"), &str_of(local, "body"))
                })
                .map(|(at, copy)| ((date(copy) - date(local)).abs(), at))
                .filter(|(apart, _)| *apart <= COPY_WINDOW)
                .min();
            let Some((_, at)) = nearest else { return true };
            candidates.remove(at);
            found.insert(str_of(local, "id"));
            false
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, date: i64) -> Value {
        json!({ "id": id, "date": date, "body": id, "outgoing": false })
    }

    fn mine(id: &str, date: i64, body: &str) -> Value {
        json!({ "id": id, "date": date, "body": body, "outgoing": true })
    }

    fn ids(messages: &[Value]) -> Vec<String> {
        messages.iter().map(|one| str_of(one, "id")).collect()
    }

    #[test]
    fn a_reply_found_in_sent_takes_its_place() {
        let shown = [message("a", 100), message("c", 300)];
        let read = vec![message("a", 100), mine("b", 200, "Yes"), message("c", 300)];
        let (messages, differs) = merge(&shown, read, false);
        assert!(differs);
        assert_eq!(ids(&messages), ["a", "b", "c"]);
    }

    #[test]
    fn being_read_draws_nothing_again() {
        let mut unread = message("a", 100);
        unread["unread"] = json!(true);
        let (messages, differs) = merge(&[unread], vec![message("a", 100)], false);
        assert!(!differs);
        assert_ne!(messages[0]["unread"], true);
        let mut edited = message("a", 100);
        edited["body"] = json!("other");
        assert!(merge(&[message("a", 100)], vec![edited], false).1);
    }

    #[test]
    fn only_new_unread_messages_arrived() {
        let unread = |id: &str| json!({ "id": id, "date": 1, "unread": true });
        // "a" was read here, then marked unread again.
        let now = [unread("a"), message("b", 2), unread("c")];
        assert_eq!(arrived(&[message("a", 1)], &now), ["c"]);
    }

    #[test]
    fn a_sent_reply_shows_once() {
        let shown = [
            message("a", 100),
            mine("local-send-1", 1000, "One"),
            mine("local-send-2", 1010, "Two"),
        ];
        // The later one's copy comes first, and takes only its own place.
        let read = vec![message("a", 100), mine("s2", 1012, "Two\n\n> quoted")];
        let (messages, _) = merge(&shown, read, false);
        assert_eq!(ids(&messages), ["a", "local-send-1", "s2"]);
        let read = vec![
            message("a", 100),
            mine("s1", 1003, "O n e, reflowed"),
            mine("s2", 1012, "Two"),
        ];
        let (messages, _) = merge(&messages, read, false);
        assert_eq!(ids(&messages), ["a", "s1", "s2"]);
    }

    #[test]
    fn a_sent_reply_stays_until_its_copy_comes() {
        let shown = [mine("old", 100, "Yes"), mine("local-send-1", 5000, "Yes")];
        // Neither one shown before, nor one from long ago, is its copy.
        let read = vec![mine("older", 90, "Yes"), mine("old", 100, "Yes")];
        let (messages, _) = merge(&shown, read, false);
        assert_eq!(ids(&messages), ["older", "old", "local-send-1"]);
    }

    #[test]
    fn a_sent_reply_stays_while_its_copys_text_is_coming() {
        let shown = [mine("local-send-1", 1000, "One")];
        let mut copy = mine("s1", 1003, "");
        copy["body_missing"] = json!(true);
        copy["body_loading"] = json!(true);
        let (messages, differs) = merge(&shown, vec![message("a", 100), copy], false);
        assert!(differs);
        assert_eq!(ids(&messages), ["a", "local-send-1"]);
        let read = vec![message("a", 100), mine("s1", 1003, "One")];
        assert_eq!(ids(&merge(&messages, read, false).0), ["a", "s1"]);
    }

    #[test]
    fn drafts_come_only_where_they_were_and_go() {
        let draft = |id: &str, of: &str| json!({ "id": id, "date": 200, "folder_role": "drafts", "message_id": of });
        let shown = [message("a", 100), draft("d1", "<x>")];
        let read = vec![
            message("a", 100),
            draft("d2", "<x>"),
            draft("d3", "<being written>"),
        ];
        let (messages, _) = merge(&shown, read, false);
        assert_eq!(ids(&messages), ["a", "d2"]);
        let (messages, _) = merge(&messages, vec![message("a", 100)], false);
        assert_eq!(ids(&messages), ["a"]);
    }

    #[test]
    fn earlier_messages_stay_past_a_page() {
        let shown = [message("a", 100), message("b", 200)];
        let read = || vec![message("b", 200), message("c", 300)];
        assert_eq!(ids(&merge(&shown, read(), true).0), ["a", "b", "c"]);
        assert_eq!(ids(&merge(&shown, read(), false).0), ["b", "c"]);
        assert_eq!(ids(&merge(&shown, Vec::new(), false).0), ["a", "b"]);
    }

    #[test]
    fn a_text_still_coming_is_waited_for() {
        let mut bare = message("a", 100);
        bare["body_missing"] = json!(true);
        bare["body_loading"] = json!(true);
        let mut new = bare.clone();
        new["id"] = json!("b");
        let (messages, differs) = merge(&[message("a", 100)], vec![bare, new], false);
        assert!(!differs);
        assert_eq!(ids(&messages), ["a"]);
    }
}
