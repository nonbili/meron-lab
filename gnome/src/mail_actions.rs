//! What a conversation's and a message's menus offer beyond reading and
//! replying: tags, source, files, printing. And what a folder's menu does
//! with all of its mail.

use super::compose::Draft;
use super::reader::MailThread;
use super::{Load, Shown, Window, ask, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// A tag as the core keeps it: small letters, words joined.
fn tag_of(typed: &str) -> Option<String> {
    let tag = typed
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    (!tag.is_empty()).then_some(tag)
}

/// The tags on any of `messages`, each once.
pub fn tags_on(messages: &[Value]) -> Vec<String> {
    let mut tags = BTreeSet::new();
    for message in messages {
        for tag in message["tags"].as_array().into_iter().flatten() {
            // One with a $ is the mail system's own mark.
            tags.extend(
                tag.as_str()
                    .filter(|tag| !tag.starts_with('$'))
                    .map(str::to_string),
            );
        }
    }
    tags.into_iter().collect()
}

/// A tag as a small pill.
pub fn tag_pill(tag: &str) -> gtk::Label {
    let pill = label(tag, &["caption", "tag"]);
    pill.set_valign(gtk::Align::Center);
    pill
}

impl Window {
    /// What can be done with one message, beside its time.
    pub fn message_menu(self: &Rc<Self>, message: &Value) -> gtk::MenuButton {
        let run = |run: fn(&Rc<Window>, &Value)| -> Rc<dyn Fn()> {
            let (w, message) = (Rc::downgrade(self), message.clone());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &message);
                }
            })
        };
        let mut items: Vec<ask::Choice> = Vec::new();
        // One read from a file is in no account to answer from.
        if !str_of(message, "account_id").is_empty() {
            items.push(("Reply", run(Window::reply_to)));
            items.push(("Forward", run(Window::forward_one)));
        }
        if let Some(translate) = self.translate_choice(message) {
            items.push(("Translate", translate));
        }
        if crate::message_window::raw_of(message).is_some() {
            items.push(("View Source", run(Window::view_source)));
            items.push(("Save as File…", run(Window::save_message)));
        }
        items.push(("Print…", run(Window::print_message)));
        let menu = ask::menu("view-more-symbolic", "Message Actions", items);
        menu.add_css_class("message-menu");
        menu
    }

    fn reply_to(self: &Rc<Self>, message: &Value) {
        let subject = str_of(message, "subject");
        let account = str_of(message, "account_id");
        self.compose(Draft::reply(
            &account,
            std::slice::from_ref(message),
            &subject,
        ));
    }

    fn forward_one(self: &Rc<Self>, message: &Value) {
        let subject = str_of(message, "subject");
        let account = str_of(message, "account_id");
        self.compose(Draft::forward(
            &account,
            std::slice::from_ref(message),
            &subject,
        ));
    }

    /// The conversation's tags, each a click away from the others that have
    /// it, and changed from its menu.
    pub fn tag_line(self: &Rc<Self>, tags: Vec<String>) -> TagLine {
        let line = TagLine {
            tags: Rc::new(RefCell::new(tags)),
            shown: gtk::Box::new(gtk::Orientation::Horizontal, 4),
        };
        line.draw(self);
        line
    }

    // feature: mail.tags
    /// Choose a conversation's tags, among those in use or new ones.
    pub fn edit_tags(self: &Rc<Self>, ids: &MailThread, line: &TagLine) {
        let (w, ids, line) = (self.clone(), ids.clone(), line.clone());
        glib::spawn_future_local(async move {
            let known = match w.core.call("mail.tagList", json!({})).await {
                Ok(known) => known,
                Err(err) => return w.say(&err),
            };
            let had: BTreeSet<String> = line.tags.borrow().iter().cloned().collect();
            let mut names = had.clone();
            for tag in known["tags"].as_array().into_iter().flatten() {
                names.insert(str_of(tag, "tag"));
            }
            let chosen = Rc::new(RefCell::new(had.clone()));
            let new = adw::EntryRow::builder().title("New Tag").build();
            let group = adw::PreferencesGroup::new();
            group.add(&new);
            for tag in names {
                let row = adw::SwitchRow::builder()
                    .title(&tag)
                    .use_markup(false)
                    .active(had.contains(&tag))
                    .build();
                row.add_prefix(&w.tag_menu(&tag, &row));
                let (chosen, tag) = (chosen.clone(), tag);
                row.connect_active_notify(move |row| {
                    if row.is_active() {
                        chosen.borrow_mut().insert(tag.clone());
                    } else {
                        chosen.borrow_mut().remove(&tag);
                    }
                });
                group.add(&row);
            }
            let (sender, typed) = (w.clone(), new.clone());
            let send = move || {
                let mut wanted = chosen.borrow().clone();
                wanted.extend(typed.text().split(',').filter_map(tag_of));
                let add: Vec<&String> = wanted.difference(&had).collect();
                let remove: Vec<&String> = had.difference(&wanted).collect();
                let params = json!({
                    "thread_id": ids.thread_id(),
                    "folder": ids.folder,
                    "add": add,
                    "remove": remove,
                });
                let (w, line) = (sender.clone(), line.clone());
                async move {
                    let result = w.core.call("mail.setTags", params).await?;
                    let tags = result["tags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|tag| tag.as_str().map(str::to_string))
                        .collect();
                    line.tags.replace(tags);
                    line.draw(&w);
                    w.reload_quiet();
                    Ok(())
                }
            };
            let (dialog, done) = crate::feeds::form("Tags", "Save", &[&group], send);
            new.connect_entry_activated(move |_| done.emit_clicked());
            dialog.present(Some(&w.front()));
            new.grab_focus();
        });
    }

    /// Rename or delete a tag wherever it is.
    fn tag_menu(self: &Rc<Self>, tag: &str, row: &adw::SwitchRow) -> gtk::MenuButton {
        let change = |delete: bool| -> Rc<dyn Fn()> {
            let (w, tag, row) = (Rc::downgrade(self), tag.to_string(), row.downgrade());
            Rc::new(move || {
                let Some(w) = w.upgrade() else { return };
                let (tag, row) = (tag.clone(), row.clone());
                glib::spawn_future_local(async move {
                    let to = if delete {
                        let title = format!("Delete the Tag {tag}?");
                        let body = "It will be taken off every message that has it.";
                        if !ask::confirm(&w.front(), &title, body, "_Delete", true).await {
                            return;
                        }
                        None
                    } else {
                        let title = format!("Rename the Tag {tag}");
                        let typed = ask::text(&w.front(), &title, "", "Name", &tag, "Rename").await;
                        match typed.as_deref().and_then(tag_of) {
                            Some(to) if to != tag => Some(to),
                            _ => return,
                        }
                    };
                    let params = json!({ "tag": tag, "to": to, "queries": [] });
                    if let Err(err) = w.core.call("mail.replaceTag", params).await {
                        return w.say_in_front(&format!("Couldn't change the tag: {err}"));
                    }
                    // Saved for every message already: the dialog has
                    // nothing left to say about this one.
                    if let Some(row) = row.upgrade() {
                        row.set_sensitive(false);
                        row.set_subtitle(&match &to {
                            Some(to) => format!("Renamed to {to}"),
                            None => "Deleted".to_string(),
                        });
                    }
                    w.reload_quiet();
                });
            })
        };
        ask::menu(
            "view-more-symbolic",
            "Tag Actions",
            vec![("Rename…", change(false)), ("Delete…", change(true))],
        )
    }

    // feature: mail.empty-folder
    /// Delete everything in Trash or Junk.
    pub fn empty_folder(self: &Rc<Self>, account: &str, folder: &Value) {
        let (w, account, folder) = (self.clone(), account.to_string(), folder.clone());
        glib::spawn_future_local(async move {
            let name = match str_of(&folder, "display_name") {
                name if name.is_empty() => str_of(&folder, "name"),
                name => name,
            };
            let title = format!("Empty {name}?");
            let body = "Every message in it will be deleted for good. This can't be undone.";
            if !ask::confirm(&w.window, &title, body, "_Empty", true).await {
                return;
            }
            let params = json!({ "account_id": account, "folder_id": folder["name"] });
            match w.core.call("mail.emptyFolder", params).await {
                Ok(_) => w.say(&format!("{name} emptied")),
                Err(err) => w.say(&format!("Couldn't empty {name}: {err}")),
            }
            w.clone().load_threads(Load::Quiet);
            w.reload_folders();
        });
    }

    pub fn read_folder(self: &Rc<Self>, account: &str, folder: &Value) {
        let params = json!({ "account_id": account, "folder_id": folder["name"] });
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = w.core.call("mail.markAllRead", params).await {
                w.say(&err);
            }
            w.clone().reload_folders();
            w.reload_quiet();
        });
    }

    /// Whether new mail in a folder is told, as its inbox's always is.
    pub fn notify_of_folder(self: &Rc<Self>, account: &str, folder: &Value, on: bool) {
        let params = json!({ "account_id": account, "folder_id": folder["name"], "enabled": on });
        let w = self.clone();
        glib::spawn_future_local(async move {
            match w.core.call("mail.folderSetNotify", params).await {
                Ok(_) if on => w.say("You will hear of new mail in this folder"),
                Ok(_) => w.say("New mail in this folder stays quiet"),
                Err(err) => w.say(&err),
            }
            w.reload_folders();
        });
    }

    /// The starred conversations and posts, as a page of threads.
    pub async fn starred(&self, query: &str) -> Result<Value, String> {
        let params = json!({ "query": query, "limit": 200 });
        let mut page = self.core.call("mail.starredItems", params).await?;
        page["threads"] = page["items"].take();
        Ok(page)
    }

    /// Search every folder for a tag.
    fn show_tag(self: &Rc<Self>, tag: &str) {
        self.show_board(false);
        self.folder.replace(Shown::Role(&super::FOLDERS[0]));
        self.search_everywhere.set_active(true);
        self.search.set_text(&format!("tag:{tag}"));
        self.inner.set_show_content(false);
    }
}

/// The pills of a conversation's tags, drawn again as they change.
#[derive(Clone)]
pub struct TagLine {
    tags: Rc<RefCell<Vec<String>>>,
    pub shown: gtk::Box,
}

impl TagLine {
    fn draw(&self, w: &Rc<Window>) {
        while let Some(child) = self.shown.first_child() {
            self.shown.remove(&child);
        }
        for tag in self.tags.borrow().iter() {
            let button = gtk::Button::builder()
                .label(tag)
                .tooltip_text("Show All with This Tag")
                .css_classes(["flat", "caption", "tag"])
                .build();
            let (w, tag) = (Rc::downgrade(w), tag.clone());
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.show_tag(&tag);
                }
            });
            self.shown.append(&button);
        }
        self.shown.set_visible(self.shown.first_child().is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_kept_as_one_word() {
        assert_eq!(tag_of(" #To Do "), Some("to-do".into()));
        assert_eq!(tag_of("  "), None);
    }

    #[test]
    fn a_conversation_has_the_tags_of_its_messages() {
        let messages = [
            json!({ "tags": ["b", "a"] }),
            json!({}),
            json!({ "tags": ["a"] }),
        ];
        assert_eq!(tags_on(&messages), ["a", "b"]);
    }
}
