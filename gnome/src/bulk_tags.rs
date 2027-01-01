//! The tags of several conversations at once: each on all of them, on some, or
//! on none, and only what is changed there is changed on them.

use super::i18n::{plain, t, tf};
use super::mail_actions::{tag_of, tags_on};
use super::reader::MailThread;
use super::{Window, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// A conversation, and the tags it has.
type Tagged = (MailThread, BTreeSet<String>);

/// What to put on a conversation that has `had`, and what to take off, for it
/// to be as `chosen` says of each tag that was changed.
fn change(had: &BTreeSet<String>, chosen: &BTreeMap<String, bool>) -> (Vec<String>, Vec<String>) {
    let of = |on: bool| {
        chosen
            .iter()
            .filter(|(tag, wanted)| **wanted == on && had.contains(*tag) != on)
            .map(|(tag, _)| tag.clone())
            .collect()
    };
    (of(true), of(false))
}

/// The tags to list: those on any of them, the most shared first, with how
/// many have each, then the rest of `known`, the most used first.
fn listed(tagged: &[Tagged], known: &[Value]) -> Vec<(String, usize)> {
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for tag in tagged.iter().flat_map(|(_, tags)| tags) {
        *used.entry(tag.clone()).or_default() += 1;
    }
    let mut others: Vec<(u64, String)> = known
        .iter()
        .map(|tag| (tag["count"].as_u64().unwrap_or(0), str_of(tag, "tag")))
        .filter(|(_, tag)| !used.contains_key(tag))
        .collect();
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut used: Vec<(String, usize)> = used.into_iter().collect();
    // By name still, among those as many have.
    used.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    used.extend(others.into_iter().map(|(_, tag)| (tag, 0)));
    used
}

impl Window {
    /// Choose the tags of `threads`, as lists have them.
    pub fn tag_several(self: &Rc<Self>, threads: &[Value]) {
        let tagged: Vec<Tagged> = threads
            .iter()
            .filter_map(|thread| {
                let ids = MailThread::parse(&str_of(thread, "thread_id"))?;
                let tags = tags_on(std::slice::from_ref(thread));
                Some((ids, tags.into_iter().collect()))
            })
            .collect();
        let w = self.clone();
        glib::spawn_future_local(async move {
            match w.core.call("mail.tagList", json!({})).await {
                Ok(known) => {
                    let known = known["tags"].as_array().map_or(&[][..], Vec::as_slice);
                    w.show_tags_of_several(tagged, known);
                }
                Err(err) => w.say(&plain(&err)),
            }
        });
    }

    fn show_tags_of_several(self: &Rc<Self>, tagged: Vec<Tagged>, known: &[Value]) {
        let chosen: Rc<RefCell<BTreeMap<String, bool>>> = Rc::default();
        let new = adw::EntryRow::builder()
            .title(t("tags.placeholder"))
            .build();
        let group = adw::PreferencesGroup::builder()
            .description(tf("mobile.mail.selectedCount", &[("count", &tagged.len())]))
            .build();
        group.add(&new);
        for (tag, count) in listed(&tagged, known) {
            let some = count > 0 && count < tagged.len();
            let check = gtk::CheckButton::builder()
                .active(count == tagged.len())
                .inconsistent(some)
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&tag)
                .activatable_widget(&check)
                .build();
            if some {
                row.set_subtitle(&format!("{count}/{}", tagged.len()));
            }
            row.add_prefix(&check);
            let (chosen, shown) = (chosen.clone(), row.downgrade());
            check.connect_toggled(move |check| {
                // On some no more: on all of them, or on none.
                check.set_inconsistent(false);
                if let Some(row) = shown.upgrade() {
                    row.set_subtitle("");
                }
                chosen.borrow_mut().insert(tag.clone(), check.is_active());
            });
            group.add(&row);
        }
        let (w, typed) = (self.clone(), new.clone());
        let tagged = Rc::new(RefCell::new(tagged));
        let send = move || {
            let mut chosen = chosen.borrow().clone();
            let typed = typed.text();
            chosen.extend(typed.split(',').filter_map(tag_of).map(|tag| (tag, true)));
            let (w, tagged) = (w.clone(), tagged.clone());
            async move { w.set_tags_of_several(&tagged, &chosen).await }
        };
        let (dialog, done) =
            crate::feeds::form(t("tags.title"), t("buttons.save"), &[&group], send);
        // The button keeps the entry, which mustn't keep the button.
        let done = done.downgrade();
        new.connect_entry_activated(move |_| {
            if let Some(done) = done.upgrade() {
                done.emit_clicked();
            }
        });
        dialog.present(Some(&self.front()));
        new.grab_focus();
    }

    /// Change the tags of each, up to one that fails. Those changed are as they
    /// are now in `tagged`, for when it is tried again.
    async fn set_tags_of_several(
        self: &Rc<Self>,
        tagged: &RefCell<Vec<Tagged>>,
        chosen: &BTreeMap<String, bool>,
    ) -> Result<(), String> {
        let all = tagged.borrow().clone();
        let mut accounts = BTreeSet::new();
        let mut finished = 0;
        let mut failed = None;
        for (at, (ids, had)) in all.iter().enumerate() {
            let (add, remove) = change(had, chosen);
            if !add.is_empty() || !remove.is_empty() {
                let params = json!({
                    "thread_id": ids.thread_id(),
                    "folder": ids.folder,
                    "add": add,
                    "remove": remove,
                });
                match self.core.call("mail.setTags", params).await {
                    Ok(result) => {
                        let now = result["tags"].as_array().into_iter().flatten();
                        let now = now.filter_map(|tag| tag.as_str().map(str::to_string));
                        tagged.borrow_mut()[at].1 = now.collect();
                        accounts.insert(ids.account.clone());
                    }
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            finished += 1;
        }
        // One open shows them too.
        for account in &accounts {
            self.conversations_changed(&json!({ "account": account }));
        }
        if !accounts.is_empty() {
            self.clone().reload_quiet();
        }
        match failed {
            None => Ok(()),
            Some(err) if finished == 0 => Err(plain(&err)),
            Some(err) => Err(super::i18n::because(
                &tf(
                    "threads.partlyDone",
                    &[("finished", &finished), ("count", &all.len())],
                ),
                &err,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(tags: &[&str]) -> BTreeSet<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    #[test]
    fn only_what_was_changed_is_changed() {
        let chosen = BTreeMap::from([("a".to_string(), true), ("b".to_string(), false)]);
        let (add, remove) = change(&tags(&["b", "c"]), &chosen);
        assert_eq!((add, remove), (vec!["a".into()], vec!["b".into()]));
        // One that has it already, if only on some of its messages, is left so.
        assert_eq!(change(&tags(&["a", "c"]), &chosen), (vec![], vec![]));
        assert_eq!(change(&tags(&["x"]), &BTreeMap::new()), (vec![], vec![]));
    }

    #[test]
    fn the_most_shared_tags_come_first() {
        let ids = MailThread::parse("a@example.org#INBOX#1").unwrap();
        let tagged = [
            (ids.clone(), tags(&["b", "shared"])),
            (ids, tags(&["a", "shared"])),
        ];
        let known = [
            json!({ "tag": "rare", "count": 1 }),
            json!({ "tag": "often", "count": 9 }),
            json!({ "tag": "a", "count": 3 }),
        ];
        let found = listed(&tagged, &known);
        let found: Vec<(&str, usize)> = found.iter().map(|(tag, n)| (tag.as_str(), *n)).collect();
        assert_eq!(
            found,
            [("shared", 2), ("a", 1), ("b", 1), ("often", 0), ("rare", 0)]
        );
    }
}
