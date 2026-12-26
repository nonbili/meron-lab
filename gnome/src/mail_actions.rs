//! What a conversation's and a message's menus offer beyond reading and
//! replying: tags, source, files, printing. And what a folder's menu does
//! with all of its mail.

use super::compose::Draft;
use super::mcp::is_feeds;
use super::reader::MailThread;
use super::{Load, Mailbox, Shown, Window, ask, label, str_of};
use adw::prelude::*;
use base64::Engine as _;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use webkit::prelude::WebViewExt;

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

/// What marks all of a folder read. A feed account is read as a whole there,
/// whatever the folder, so one of its folders goes by the conversation of all
/// its feeds.
fn reading(account: &str, folder: &Value) -> (&'static str, Value) {
    let name = str_of(folder, "name");
    if is_feeds(account) && folder["role"] == "folder" {
        let scope = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&name);
        let thread_id = format!("{account}#rss#all.{scope}");
        return (
            "rss.markRead",
            json!({ "thread_id": thread_id, "seen": true }),
        );
    }
    let params = json!({ "account_id": account, "folder_id": name });
    ("mail.markAllRead", params)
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

const QUOTE: &str = "Quote in Reply";

/// A conversation's action to answer one of its messages, by its ID, from the
/// box below.
pub const CHOOSE: &str = "reply.choose";

/// Offer it in a plain text's own menu, for what is selected in it.
fn quote_from_label(label: &gtk::Label, quote: impl Fn(&str) + 'static) {
    let menu = gio::Menu::new();
    menu.append(Some(QUOTE), Some("passage.quote"));
    label.set_extra_menu(Some(&menu));
    let action = gio::SimpleAction::new("quote", None);
    let from = label.downgrade();
    action.connect_activate(move |_, _| {
        let Some(label) = from.upgrade() else { return };
        let picked = label.selection_bounds().map(|(start, end)| {
            let text = label.text();
            let count = (end - start).max(0) as usize;
            text.chars()
                .skip(start.max(0) as usize)
                .take(count)
                .collect()
        });
        let picked: String = picked.unwrap_or_default();
        quote(&picked);
    });
    let group = gio::SimpleActionGroup::new();
    group.add_action(&action);
    label.insert_action_group("passage", Some(&group));
    // Offered only while something is selected, looked at as the menu opens.
    let click = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let of = label.downgrade();
    click.connect_pressed(move |_, _, _, _| {
        if let Some(label) = of.upgrade() {
            action.set_enabled(label.selection_bounds().is_some());
        }
    });
    label.add_controller(click);
}

/// The same for a formatted message, in WebKit's menu.
fn quote_from_page(page: &webkit::WebView, quote: impl Fn(&str) + 'static) {
    let action = gio::SimpleAction::new("quote", None);
    let from = page.downgrade();
    let quote = Rc::new(quote);
    action.connect_activate(move |_, _| {
        let Some(page) = from.upgrade() else { return };
        let quote = quote.clone();
        page.evaluate_javascript(
            "String(window.getSelection())",
            None,
            None,
            None::<&gio::Cancellable>,
            move |picked| {
                if let Ok(picked) = picked {
                    quote(&picked.to_str());
                }
            },
        );
    });
    page.connect_context_menu(move |_, menu, hit| {
        if hit.context_is_selection() {
            menu.append(&webkit::ContextMenuItem::from_gaction(&action, QUOTE, None));
        }
        // The reader's own look at it goes on after this.
        false
    });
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
        let at = Rc::new(glib::WeakRef::<gtk::MenuButton>::new());
        // One read from a file is in no account to answer from.
        if !str_of(message, "account_id").is_empty() {
            // From the box below its conversation, where it is in one.
            let (w, at, answered) = (Rc::downgrade(self), at.clone(), message.clone());
            items.push((
                "Reply",
                Rc::new(move || {
                    let known = !str_of(&answered, "message_id").is_empty();
                    let chosen = at.upgrade().filter(|_| known).is_some_and(|menu| {
                        let id = str_of(&answered, "id").to_variant();
                        menu.activate_action(CHOOSE, Some(&id)).is_ok()
                    });
                    if let Some(w) = w.upgrade().filter(|_| !chosen) {
                        w.answer_one(&answered, Draft::reply, "");
                    }
                }),
            ));
            if !super::compose::reply_all_extras(std::slice::from_ref(message)).is_empty() {
                items.push(("Reply All", run(Window::reply_all_to)));
            }
            items.push(("Forward", run(Window::forward_one)));
        }
        if let Some(translate) = self.translate_choice(message) {
            items.push(("Translate", translate));
        }
        if crate::message_window::raw_of(message).is_some() && self.core.offers("messages.saveRaw")
        {
            items.push(("View Source", run(Window::view_source)));
            items.push(("Save as File…", run(Window::save_message)));
        }
        items.push(("Print…", run(Window::print_message)));
        let menu = ask::menu("view-more-symbolic", "Message Actions", items);
        at.set(Some(&menu));
        menu.add_css_class("message-menu");
        // The core says which can be reacted to.
        if message["can_react"] == true
            && let Some(popover) = menu.popover()
            && let Some(items) = popover.child().and_downcast::<gtk::Box>()
        {
            items.prepend(&self.reaction_picker(message, popover.upcast_ref()));
        }
        menu
    }

    fn reply_all_to(self: &Rc<Self>, message: &Value) {
        self.answer_one(message, Draft::reply_all, "");
    }

    fn forward_one(self: &Rc<Self>, message: &Value) {
        self.answer_one(message, Draft::forward, "");
    }

    /// Offer "Quote in Reply" for text picked in a message shown in `body`.
    pub fn offer_quoting(self: &Rc<Self>, message: &Value, body: &gtk::Widget) {
        // What came encrypted isn't quoted, and what came from a file has no
        // account to answer from.
        if message["crypto"]["encrypted"] == true
            || str_of(message, "account_id").is_empty()
            || crate::reader::is_draft(message)
        {
            return;
        }
        let mut look = vec![body.clone()];
        while let Some(widget) = look.pop() {
            let quote = {
                let (w, message) = (Rc::downgrade(self), message.clone());
                let from = widget.downgrade();
                move |passage: &str| {
                    if let (Some(w), Some(from)) = (w.upgrade(), from.upgrade()) {
                        w.quote_in_reply(&message, passage, &from);
                    }
                }
            };
            if let Some(page) = widget.downcast_ref::<webkit::WebView>() {
                quote_from_page(page, quote);
                continue;
            }
            match widget.downcast_ref::<gtk::Label>() {
                Some(label) if label.is_selectable() => quote_from_label(label, quote),
                _ => {}
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                look.push(next);
            }
        }
    }

    /// Put a passage of `message` in the reply below its conversation, or in
    /// a new one where there is no box for it.
    fn quote_in_reply(self: &Rc<Self>, message: &Value, passage: &str, from: &gtk::Widget) {
        let quoted = super::compose::passage_quote(passage);
        if quoted.is_empty() {
            return self.say("Select what to quote first");
        }
        let below = self
            .conversation_in_front()
            .filter(|page| from.is_ancestor(page))
            .and_then(|page| crate::hotkeys::named(&page, crate::hotkeys::QUICK_REPLY))
            .and_downcast::<gtk::TextView>()
            .filter(|text| text.is_mapped() && text.is_sensitive());
        let Some(text) = below else {
            return self.answer_one(message, Draft::reply, &quoted);
        };
        let buffer = text.buffer();
        let written = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let written = written.trim_end();
        let between = if written.is_empty() { "" } else { "\n\n" };
        // What is there already stays as it is, to be undone to.
        let mut end = buffer.end_iter();
        let mut start = buffer.iter_at_offset(written.chars().count() as i32);
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut buffer.end_iter(), &format!("{between}{quoted}\n\n"));
        buffer.end_user_action();
        buffer.place_cursor(&buffer.end_iter());
        text.grab_focus();
        text.scroll_mark_onscreen(&buffer.get_insert());
    }

    /// Answer one message, from the address it came to, with `begun` written
    /// already.
    fn answer_one(
        self: &Rc<Self>,
        message: &Value,
        make: fn(&str, &[Value], &str) -> Draft,
        begun: &str,
    ) {
        let account = str_of(message, "account_id");
        let messages = std::slice::from_ref(message);
        let mut draft = make(&account, messages, &str_of(message, "subject"));
        draft.from = self
            .accounts
            .borrow()
            .iter()
            .find(|known| str_of(known, "id") == account)
            .map(|known| super::compose::answering_alias(known, messages))
            .unwrap_or_default();
        if !begun.is_empty() {
            // The passage stands for the whole.
            draft.body = format!("{begun}\n\n");
        } else if draft.answers && self.prefs.quotes() {
            draft.quote = super::compose::reply_quote(messages);
        }
        self.compose(draft);
    }

    /// The conversation's tags, each a click away from the others that have
    /// it, and changed from its menu.
    pub fn tag_line(self: &Rc<Self>, account: &str, tags: Vec<String>) -> TagLine {
        let line = TagLine {
            account: account.to_string(),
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
            let had = Rc::new(RefCell::new(had));
            // One renamed or deleted from its menu is so here at once, saved
            // or not: under its old name, saving would bring it back.
            let rows: Rc<RefCell<Vec<TagRow>>> = Rc::default();
            let replaced: Replaced = {
                let (w, line) = (Rc::downgrade(&w), line.clone());
                let rows = rows.clone();
                let (chosen, had) = (chosen.clone(), had.clone());
                Rc::new(move |tag, to| {
                    for tags in [&chosen, &had] {
                        let mut tags = tags.borrow_mut();
                        if tags.remove(tag) {
                            tags.extend(to.map(str::to_string));
                        }
                    }
                    // Renamed to one that is listed: its switch says so.
                    let other = rows
                        .borrow()
                        .iter()
                        .find(|(name, _)| Some(name.as_str()) == to)
                        .and_then(|(_, row)| row.upgrade());
                    if let (Some(row), Some(to)) = (other, to) {
                        let on = chosen.borrow().contains(to);
                        row.set_active(on);
                    }
                    let tags = with_replaced(&line.tags.borrow(), tag, to);
                    line.tags.replace(tags);
                    if let Some(w) = w.upgrade() {
                        line.draw(&w);
                    }
                })
            };
            let new = adw::EntryRow::builder().title("New Tag").build();
            let group = adw::PreferencesGroup::new();
            group.add(&new);
            for tag in names {
                let row = adw::SwitchRow::builder()
                    .title(&tag)
                    .use_markup(false)
                    .active(had.borrow().contains(&tag))
                    .build();
                row.add_prefix(&w.tag_menu(&tag, &row, &replaced));
                rows.borrow_mut().push((tag.clone(), row.downgrade()));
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
                let had = had.borrow();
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
            // The button keeps the entry, which mustn't keep the button.
            let done = done.downgrade();
            new.connect_entry_activated(move |_| {
                if let Some(done) = done.upgrade() {
                    done.emit_clicked();
                }
            });
            dialog.present(Some(&w.front()));
            new.grab_focus();
        });
    }

    /// Rename or delete a tag wherever it is.
    fn tag_menu(
        self: &Rc<Self>,
        tag: &str,
        row: &adw::SwitchRow,
        replaced: &Replaced,
    ) -> gtk::MenuButton {
        let change = |delete: bool| -> Rc<dyn Fn()> {
            let (w, tag, row) = (Rc::downgrade(self), tag.to_string(), row.downgrade());
            let replaced = replaced.clone();
            Rc::new(move || {
                let Some(w) = w.upgrade() else { return };
                let (tag, row, replaced) = (tag.clone(), row.clone(), replaced.clone());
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
                    // Boards are kept here, so their searches follow here too.
                    let queries = w.saved_searches();
                    let params = json!({ "tag": tag, "to": to, "queries": queries });
                    match w.core.call("mail.replaceTag", params).await {
                        Ok(result) => {
                            w.follow_searches(&queries, &result["queries"]);
                            // The core has changed those of smart folders.
                            w.reread_views();
                        }
                        Err(err) => {
                            return w.say_in_front(&format!("Couldn't change the tag: {err}"));
                        }
                    }
                    replaced(&tag, to.as_deref());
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
        let (method, params) = reading(account, folder);
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = w.core.call(method, params).await {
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

    /// The starred conversations and posts, as a page of threads: the latest,
    /// or the latest of `account`. The core gives every account's together, so
    /// for one it is read on until enough of them are its own. `params` has
    /// how many, where to start, the search and the list's filter.
    pub async fn starred(&self, mut params: Value, account: Option<&str>) -> Result<Value, String> {
        let wanted = params["limit"].as_u64().unwrap_or_default() as usize;
        let mut threads: Vec<Value> = Vec::new();
        loop {
            let page = self.core.call("mail.starredItems", params.clone()).await?;
            let items = page["items"].as_array().into_iter().flatten();
            threads.extend(
                items
                    .filter(|item| account.is_none_or(|id| str_of(item, "account_id") == id))
                    .cloned(),
            );
            let next = str_of(&page, "next_cursor");
            if threads.len() >= wanted
                || next.is_empty()
                || params["before_cursor"] == next.as_str()
            {
                return Ok(json!({ "threads": threads, "next_cursor": next }));
            }
            params["before_cursor"] = json!(next);
        }
    }

    /// Search every folder for a tag on a conversation of `account`.
    fn show_tag(self: &Rc<Self>, tag: &str, account: &str) {
        self.show_board(false);
        // The mailbox shown may have changed under its tab since.
        // A smart folder would only be searched for what it has itself.
        let elsewhere = match &*self.mailbox.borrow() {
            Mailbox::Account { id, .. } => id != account,
            Mailbox::View { .. } => true,
            // Which may be left out of the unified list.
            Mailbox::Unified => self
                .account(account)
                .is_some_and(|account| account["included_in_unified"] == false),
        };
        if elsewhere {
            let name = {
                let accounts = self.accounts.borrow();
                let own = accounts.iter().find(|one| str_of(one, "id") == account);
                own.map(|own| str_of(own, "display_name"))
            };
            self.mailbox.replace(match name {
                Some(name) => Mailbox::Account {
                    id: account.to_string(),
                    name,
                    feeds: is_feeds(account),
                },
                None => Mailbox::Unified,
            });
            self.account_folders.replace(None);
            self.render_folders();
            self.select_shown_mailbox();
        }
        self.folder.replace(Shown::Role(&super::FOLDERS[0]));
        self.search_everywhere.set_active(true);
        self.search.set_text(&format!("tag:{tag}"));
        self.inner.set_show_content(false);
        self.come_forward();
        // The search may be the one there was, which says nothing new.
        self.clone().load_threads(Load::Show);
    }
}

/// A tag's name, and its switch in the dialog.
type TagRow = (String, glib::WeakRef<adw::SwitchRow>);

/// Told a tag's name, and its new one unless it was deleted.
type Replaced = Rc<dyn Fn(&str, Option<&str>)>;

/// `tags` with `tag` called `to`, or gone, and none twice.
fn with_replaced(tags: &[String], tag: &str, to: Option<&str>) -> Vec<String> {
    let mut now: Vec<String> = Vec::new();
    for known in tags {
        let name = if known == tag {
            to
        } else {
            Some(known.as_str())
        };
        if let Some(name) = name.filter(|name| !now.iter().any(|one| one == name)) {
            now.push(name.to_string());
        }
    }
    now
}

/// The pills of a conversation's tags, drawn again as they change.
#[derive(Clone)]
pub struct TagLine {
    account: String,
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
            let (w, tag, account) = (Rc::downgrade(w), tag.clone(), self.account.clone());
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.show_tag(&tag, &account);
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
    fn a_replaced_tag_is_there_once() {
        let tags = ["a".to_string(), "b".to_string()];
        assert_eq!(with_replaced(&tags, "a", Some("c")), ["c", "b"]);
        assert_eq!(with_replaced(&tags, "a", Some("b")), ["b"]);
        assert_eq!(with_replaced(&tags, "a", None), ["b"]);
        assert_eq!(with_replaced(&tags, "x", Some("y")), ["a", "b"]);
    }

    #[test]
    fn a_tag_is_kept_as_one_word() {
        assert_eq!(tag_of(" #To Do "), Some("to-do".into()));
        assert_eq!(tag_of("  "), None);
    }

    #[test]
    fn reading_a_folder_of_feeds_leaves_the_others() {
        let folder = json!({ "name": "News", "role": "folder" });
        let (method, params) = reading("rss-1", &folder);
        assert_eq!(method, "rss.markRead");
        assert_eq!(params["thread_id"], "rss-1#rss#all.TmV3cw");
        let inbox = json!({ "name": "INBOX", "role": "inbox" });
        assert_eq!(reading("rss-1", &inbox).0, "mail.markAllRead");
        let (method, params) = reading("ann-x-org", &folder);
        assert_eq!(method, "mail.markAllRead");
        assert_eq!(params["folder_id"], "News");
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
