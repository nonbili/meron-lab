//! Meron's smart folders: folders of any mail accounts read as one list, or,
//! with a search, only their mail that matches. They sit in the strip between
//! the unified inbox and the boards, are kept with the settings every Meron
//! app shares, and the core reads one as it does the unified inbox.

use super::chat_sources::{Source, chat_account_of};
use super::{FOLDERS, Load, Mailbox, Shown, Window, ask, folders, is_feeds, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

pub const VIEWS: &str = "custom_views";

/// What an item of the strip opens, in the order they stand there.
pub enum Rail {
    Unified,
    /// Every chat account's chats.
    Chats,
    View(Value),
    Board(Value),
    Account(Value),
    /// An account of a chat service.
    Chat(Value),
}

/// A folder of an account, by their ids.
type Folder = (String, String);

/// The smart folders in `stored` that can be shown: each with an id of its
/// own and a name.
pub fn readable(stored: &Value) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter(|view| {
            let id = str_of(view, "id");
            !id.is_empty() && !str_of(view, "name").trim().is_empty() && seen.insert(id)
        })
        .cloned()
        .collect()
}

pub fn is_search(view: &Value) -> bool {
    !str_of(view, "query").trim().is_empty()
}

fn folders_of(view: &Value) -> Vec<Folder> {
    let folders = view["folders"].as_array().into_iter().flatten();
    folders
        .map(|folder| (str_of(folder, "accountId"), str_of(folder, "folderId")))
        .filter(|(account, folder)| !account.is_empty() && !folder.is_empty())
        .collect()
}

/// `view` as a board of its folders, which is how its unread mail is counted.
/// A search has no count: its folders have mail it doesn't list.
pub fn counted_as_board(view: &Value) -> Value {
    let columns = if is_search(view) {
        json!([])
    } else {
        view["folders"].clone()
    };
    json!({ "id": view["id"], "columns": columns })
}

/// What `view` is saved as with these picked. The folders the form didn't
/// list stay: their account may not be on this computer yet.
fn edited(view: &Value, name: &str, query: &str, picked: &[Folder], offered: &[Folder]) -> Value {
    let kept = folders_of(view)
        .into_iter()
        .filter(|folder| !offered.contains(folder) || picked.contains(folder));
    let mut folders: Vec<Folder> = kept.collect();
    for folder in picked {
        if !folders.contains(folder) {
            folders.push(folder.clone());
        }
    }
    let mut now = view.clone();
    if !now.is_object() {
        now = json!({ "id": glib::uuid_string_random().as_str() });
    }
    now["name"] = json!(name.trim());
    now["folders"] = folders
        .iter()
        .map(|(account, folder)| json!({ "accountId": account, "folderId": folder }))
        .collect();
    if query.trim().is_empty() {
        now.as_object_mut().map(|view| view.remove("query"));
    } else {
        now["query"] = json!(query.trim());
    }
    now
}

impl Window {
    /// What the strip holds, in order: a row's place says what it opens.
    pub fn rail(&self) -> Vec<Rail> {
        let boards = self.board.boards.borrow();
        [Rail::Unified, Rail::Chats]
            .into_iter()
            .chain(self.prefs.views().into_iter().map(Rail::View))
            .chain(boards.iter().cloned().map(Rail::Board))
            .chain(self.rail_accounts())
            .collect()
    }

    fn view_of(&self, id: &str) -> Option<Value> {
        let views = self.prefs.views();
        views.into_iter().find(|view| str_of(view, "id") == id)
    }

    /// The chats a smart folder lists, by where they are from. A search is one
    /// of mail.
    pub fn view_chats(&self, id: &str) -> Vec<Source> {
        let view = self.view_of(id).filter(|view| !is_search(view));
        let mut folders = view.map(|view| folders_of(&view)).unwrap_or_default();
        folders.retain(|(account, _)| chat_account_of(account).is_some());
        folders
    }

    /// Whether the mail list shows a smart folder with chats in it.
    pub fn lists_chats(&self) -> bool {
        match &*self.mailbox.borrow() {
            Mailbox::View { id, .. } => !self.view_chats(id).is_empty(),
            _ => false,
        }
    }

    /// Keep the smart folders as they are now. Whether it took.
    async fn save_views(self: &Rc<Self>, views: Vec<Value>) -> bool {
        self.change_pref(VIEWS, json!(views)).await
    }

    /// Show the smart folders as they are now, and leave one that is gone.
    pub fn views_changed(self: &Rc<Self>) {
        self.redraw_strip();
        self.count_boards();
        let shown = match &*self.mailbox.borrow() {
            Mailbox::View { id, .. } => id.clone(),
            _ => return,
        };
        match self.view_of(&shown) {
            Some(view) => {
                self.mailbox.replace(Mailbox::View {
                    id: shown,
                    name: str_of(&view, "name"),
                });
                self.render_folders();
            }
            None => {
                self.mailbox.replace(Mailbox::Unified);
                self.folder.replace(Shown::Role(&FOLDERS[0]));
                self.render_folders();
                self.select_shown_mailbox();
            }
        }
        self.clone().load_threads(Load::Show);
        self.clone().load_threads(Load::Fetch);
    }

    /// The core follows a folder's new name, or its end, in the smart folders
    /// itself: they are read again.
    pub fn reread_views(self: &Rc<Self>) {
        if self.prefs.views().is_empty() {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let before = w.prefs.get(VIEWS);
            w.read_prefs().await;
            if w.prefs.get(VIEWS) != before {
                w.views_changed();
            }
        });
    }

    /// A smart folder's picture, or its icon.
    pub fn view_tile(&self, view: &Value) -> gtk::Widget {
        match self.kept_picture(&str_of(view, "avatarUrl")) {
            Some(picture) => {
                let avatar = adw::Avatar::new(36, None, false);
                avatar.set_custom_image(Some(&picture));
                avatar.upcast()
            }
            None => {
                let icon = gtk::Image::from_icon_name(icon(is_search(view)));
                icon.set_pixel_size(20);
                icon.upcast()
            }
        }
    }

    /// What can be done with a smart folder.
    pub fn view_choices(self: &Rc<Self>, id: &str) -> Vec<ask::Choice<'static>> {
        let act = |run: fn(&Rc<Window>, &str)| -> Rc<dyn Fn()> {
            let (w, id) = (Rc::downgrade(self), id.to_string());
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &id);
                }
            })
        };
        let mut choices: Vec<ask::Choice<'static>> = Vec::new();
        let views = self.prefs.views();
        let at = views.iter().position(|view| str_of(view, "id") == id);
        let Some(at) = at else {
            return choices;
        };
        if !is_search(&views[at]) {
            choices.push(("Mark All as Read", act(|w, id| w.mark_view_read(id))));
        }
        choices.push(("Edit Smart Folder…", act(|w, id| w.edit_view(id))));
        if at > 0 {
            choices.push(("Move Up", act(|w, id| w.move_view(id, -1))));
        }
        if at + 1 < views.len() {
            choices.push(("Move Down", act(|w, id| w.move_view(id, 1))));
        }
        choices.push(("Delete Smart Folder…", act(|w, id| w.delete_view(id))));
        choices
    }

    fn mark_view_read(self: &Rc<Self>, id: &str) {
        let Some(view) = self.view_of(id) else { return };
        let w = self.clone();
        let chats = self.view_chats(id);
        glib::spawn_future_local(async move {
            for (account, folder) in folders_of(&view) {
                // One it can't read here has nothing to mark either.
                if w.account(&account).is_none() {
                    continue;
                }
                let params = json!({ "account": account, "folder": folder });
                if let Err(err) = w.core.call("messages.markAllRead", params).await {
                    w.say(&format!("Couldn't mark it all as read: {err}"));
                    // Some of it may be.
                    return w.mail_changed();
                }
            }
            if !chats.is_empty() && !w.mark_chats_read(&chats).await {
                w.say("Couldn't mark every chat as read");
            } else {
                w.say("All marked as read");
            }
            w.mail_changed();
        });
    }

    fn move_view(self: &Rc<Self>, id: &str, step: isize) {
        let mut views = self.prefs.views();
        let from = views.iter().position(|view| str_of(view, "id") == id);
        let to = from.and_then(|at| at.checked_add_signed(step));
        if let (Some(from), Some(to)) = (from, to.filter(|to| *to < views.len())) {
            views.swap(from, to);
            let w = self.clone();
            glib::spawn_future_local(async move { w.save_views(views).await });
        }
    }

    fn delete_view(self: &Rc<Self>, id: &str) {
        let Some(view) = self.view_of(id) else { return };
        let (w, id) = (self.clone(), id.to_string());
        glib::spawn_future_local(async move {
            let title = format!("Delete {}?", str_of(&view, "name"));
            let body = "The folders it shows, and their mail, stay as they are.";
            if ask::confirm(&w.window, &title, body, "_Delete", true).await {
                // As they are now: they may have changed while it asked.
                let mut views = w.prefs.views();
                views.retain(|view| str_of(view, "id") != id);
                w.save_views(views).await;
            }
        });
    }

    pub fn new_view(self: &Rc<Self>) {
        self.view_form(Value::Null, "", Vec::new());
    }

    fn edit_view(self: &Rc<Self>, id: &str) {
        if let Some(view) = self.view_of(id) {
            let (query, folders) = (str_of(&view, "query"), folders_of(&view));
            self.view_form(view, &query, folders);
        }
    }

    /// "Save as Smart Folder" among the search's options.
    pub fn wire_saving_searches(self: &Rc<Self>) {
        let save = &self.mail_search.options.save;
        if let Some(look) = save.child().and_downcast::<adw::ButtonContent>() {
            look.set_label("Save as Smart Folder");
        }
        // A search of a saved search, or of what is starred, has no folders
        // of its own to keep to.
        let (w, offered) = (Rc::downgrade(self), save.downgrade());
        self.mail_search
            .options
            .button
            .connect_active_notify(move |_| {
                let (Some(w), Some(save)) = (w.upgrade(), offered.upgrade()) else {
                    return;
                };
                // The folder chosen last says nothing of a smart folder.
                let starred = *w.folder.borrow() == Shown::Starred;
                let none = match &*w.mailbox.borrow() {
                    Mailbox::View { id, .. } => w.view_of(id).is_some_and(|view| is_search(&view)),
                    Mailbox::Account { feeds, .. } => *feeds || starred,
                    Mailbox::Unified => starred,
                };
                save.set_visible(!none);
            });
        let w = Rc::downgrade(self);
        save.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            glib::spawn_future_local(async move {
                let Some(query) = w.built_query(&w.mail_search).await else {
                    return;
                };
                if let Some(popover) = w.mail_search.options.button.popover() {
                    popover.popdown();
                }
                if query.trim().is_empty() {
                    return w.say("Fill in what to look for first");
                }
                w.list_folders().await;
                let searched = w.folders_searched();
                w.view_form(Value::Null, &query, searched);
            });
        });
    }

    /// The folders a search of what is shown looks in.
    fn folders_searched(&self) -> Vec<Folder> {
        let mailbox = self.mailbox.borrow().clone();
        let listed = self.board.listed.borrow();
        let everywhere = self.search_all.get();
        let of_account = |id: &str, shown: &Shown| -> Vec<Folder> {
            let Some(listed) = listed.get(id) else {
                return Vec::new();
            };
            let names: Vec<String> = if everywhere {
                listed
                    .iter()
                    .filter(|folder| !matches!(folder["role"].as_str(), Some("trash" | "junk")))
                    .map(|folder| str_of(folder, "name"))
                    .collect()
            } else {
                match shown {
                    Shown::Own { name, .. } => vec![name.clone()],
                    Shown::Role(known) => {
                        folders::for_role(listed, known.role).into_iter().collect()
                    }
                    Shown::Starred => Vec::new(),
                }
            };
            names
                .into_iter()
                .map(|name| (id.to_string(), name))
                .collect()
        };
        let shown = self.folder.borrow().clone();
        match mailbox {
            Mailbox::View { id, .. } => self
                .view_of(&id)
                .map(|view| folders_of(&view))
                .map(|mut folders| {
                    folders.retain(|(account, _)| chat_account_of(account).is_none());
                    if !everywhere {
                        return folders;
                    }
                    // Every folder of the accounts it lists any of.
                    let ids: BTreeSet<String> = folders.into_iter().map(|(id, _)| id).collect();
                    ids.iter().flat_map(|id| of_account(id, &shown)).collect()
                })
                .unwrap_or_default(),
            Mailbox::Account { id, .. } => of_account(&id, &shown),
            Mailbox::Unified => {
                let accounts = self.accounts.borrow();
                accounts
                    .iter()
                    .filter(|account| account["included_in_unified"] != false)
                    .filter(|account| !is_feeds(account))
                    .flat_map(|account| of_account(&str_of(account, "id"), &shown))
                    .collect()
            }
        }
    }

    /// The form of a smart folder: `view` to change, or a new one.
    fn view_form(self: &Rc<Self>, view: Value, query: &str, picked: Vec<Folder>) {
        let (w, query) = (self.clone(), query.to_string());
        glib::spawn_future_local(async move {
            w.list_folders().await;
            w.show_view_form(view, &query, &picked);
        });
    }

    fn show_view_form(self: &Rc<Self>, view: Value, query: &str, picked: &[Folder]) {
        let is_new = view.is_null();
        let view = if is_new {
            json!({ "id": glib::uuid_string_random().as_str() })
        } else {
            view
        };
        let look = adw::PreferencesGroup::new();
        let name = adw::EntryRow::builder().title("Name").build();
        name.set_text(&if is_new && query.is_empty() {
            "Smart Folder".to_string()
        } else if is_new {
            query.to_string()
        } else {
            str_of(&view, "name")
        });
        let search = adw::EntryRow::builder()
            .title("Only Mail Matching a Search (Optional)")
            .text(query)
            .build();
        look.add(&name);
        look.add(&search);
        let picture = Rc::new(RefCell::new(str_of(&view, "avatarUrl")));
        let avatar = adw::Avatar::new(36, None, false);
        avatar.set_icon_name(Some(icon(!query.is_empty())));
        avatar.set_custom_image(self.kept_picture(&picture.borrow()).as_ref());
        let kept = picture.clone();
        look.add(
            &self.picture_choice(&str_of(&view, "id"), &avatar, move |url| {
                kept.replace(url);
                async { true }
            }),
        );

        let places = adw::PreferencesGroup::builder().title("Folders").build();
        let hint = {
            let places = places.downgrade();
            move |query: &str| {
                if let Some(places) = places.upgrade() {
                    places.set_description(Some(if query.trim().is_empty() {
                        "Shown together in one list"
                    } else {
                        "Only their mail that matches the search is listed"
                    }));
                }
            }
        };
        hint(query);
        search.connect_changed(move |search| hint(&search.text()));
        let mut checks: Vec<(Folder, gtk::CheckButton)> = Vec::new();
        let accounts: Vec<Value> = {
            let accounts = self.accounts.borrow();
            let mail = accounts.iter().filter(|account| !is_feeds(account));
            mail.cloned().collect()
        };
        let only = accounts.len() == 1;
        for account in &accounts {
            let id = str_of(account, "id");
            let section = adw::ExpanderRow::builder()
                .title(glib::markup_escape_text(&str_of(account, "display_name")))
                .build();
            section.add_prefix(&self.account_avatar(account, 28));
            let listed = self.board.listed.borrow();
            let listed = listed.get(&id).map(Vec::as_slice).unwrap_or_default();
            let mut any = false;
            for row in folders::tree(listed) {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                line.set_margin_start(12 + row.depth as i32 * 18);
                line.set_margin_end(12);
                line.set_height_request(40);
                let Some(folder) = &row.folder else {
                    // Only a step on the way to others.
                    line.append(&label(&row.leaf, &["dim-label"]));
                    section.add_row(&line_row(&line));
                    continue;
                };
                // The server's own name for it is a shout.
                let shown = match folder["role"].as_str() {
                    Some("inbox") => FOLDERS[0].label,
                    _ => row.leaf.as_str(),
                };
                let folder = (id.clone(), str_of(folder, "name"));
                let check = gtk::CheckButton::builder()
                    .label(shown)
                    .active(picked.contains(&folder))
                    .hexpand(true)
                    .build();
                any |= check.is_active();
                line.append(&check);
                section.add_row(&line_row(&line));
                checks.push((folder, check));
            }
            section.set_expanded(any || only);
            places.add(&section);
        }

        let mut chat_sections: Vec<glib::WeakRef<adw::ExpanderRow>> = Vec::new();
        for account in self.chats.accounts.borrow().iter() {
            let section = adw::ExpanderRow::builder()
                .title(glib::markup_escape_text(&self.chat_account_label(account)))
                .build();
            let (name, picture) = (str_of(account, "name"), str_of(account, "avatar"));
            section.add_prefix(&self.chat_avatar(&name, &picture, 28));
            let mut any = false;
            for choice in self.chat_source_choices(account, true) {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                line.set_margin_start(12);
                line.set_margin_end(12);
                line.set_height_request(40);
                let check = gtk::CheckButton::builder()
                    .active(picked.contains(&choice.source))
                    .child(&label(&choice.name, &[]))
                    .hexpand(true)
                    .build();
                any |= check.is_active();
                line.append(&check);
                section.add_row(&line_row(&line));
                checks.push((choice.source, check));
            }
            section.set_expanded(any);
            places.add(&section);
            chat_sections.push(section.downgrade());
        }
        // A saved search is one of mail.
        let only_mail = move |search: &adw::EntryRow| {
            for section in chat_sections.iter().filter_map(|section| section.upgrade()) {
                section.set_visible(search.text().trim().is_empty());
            }
        };
        only_mail(&search);
        search.connect_changed(only_mail);

        let w = Rc::downgrade(self);
        let (named, searched) = (name.clone(), search.clone());
        let send = move || {
            let typed = named.text().trim().to_string();
            // The chats aren't offered then, though they may have been picked.
            let of_mail = !searched.text().trim().is_empty();
            let is_chats = |folder: &Folder| chat_account_of(&folder.0).is_some();
            let on = |(folder, check): &(Folder, gtk::CheckButton)| {
                let picked = check.is_active() && !(of_mail && is_chats(folder));
                picked.then(|| folder.clone())
            };
            let chosen: Vec<Folder> = checks.iter().filter_map(on).collect();
            let offered: Vec<Folder> = checks.iter().map(|(folder, _)| folder.clone()).collect();
            let mut now = edited(&view, &typed, &searched.text(), &chosen, &offered);
            let picture = picture.borrow().clone();
            if picture.is_empty() {
                now.as_object_mut().map(|view| view.remove("avatarUrl"));
            } else {
                now["avatarUrl"] = json!(picture);
            }
            let w = w.clone();
            async move {
                if typed.is_empty() {
                    return Err("Give it a name".to_string());
                }
                let folders = folders_of(&now);
                if folders.iter().all(|folder| of_mail && is_chats(folder)) {
                    return Err("Choose a folder".to_string());
                }
                let Some(w) = w.upgrade() else { return Ok(()) };
                let (id, name) = (str_of(&now, "id"), str_of(&now, "name"));
                let mut views = w.prefs.views();
                match views.iter_mut().find(|view| str_of(view, "id") == id) {
                    Some(view) => *view = now,
                    None => views.push(now),
                }
                if !w.save_views(views).await {
                    return Err("Couldn't save it".to_string());
                }
                if is_new {
                    // A search still in the field would narrow the new one.
                    w.search.set_text("");
                    w.show_mailbox(Mailbox::View { id, name });
                }
                Ok(())
            }
        };
        let title = if is_new {
            "New Smart Folder"
        } else {
            "Edit Smart Folder"
        };
        let action = if is_new { "Create" } else { "Save" };
        let (dialog, _) = crate::feeds::form(title, action, &[&look, &places], send);
        dialog.set_content_height(620);
        dialog.present(Some(&self.window));
        name.grab_focus();
    }
}

fn icon(search: bool) -> &'static str {
    if search {
        "folder-saved-search-symbolic"
    } else {
        "view-list-symbolic"
    }
}

fn line_row(line: &gtk::Box) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder()
        .child(line)
        .activatable(false)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(account: &str, name: &str) -> Folder {
        (account.to_string(), name.to_string())
    }

    #[test]
    fn only_what_has_an_id_and_a_name_is_shown() {
        let stored = json!([
            { "id": "a", "name": "Work" },
            { "id": "a", "name": "Again" },
            { "id": "b", "name": " " },
            { "name": "None" },
            null,
        ]);
        let names: Vec<String> = readable(&stored)
            .iter()
            .map(|v| str_of(v, "name"))
            .collect();
        assert_eq!(names, ["Work"]);
        assert!(readable(&Value::Null).is_empty());
    }

    #[test]
    fn a_folder_the_form_does_not_list_stays() {
        let view = json!({
            "id": "a",
            "name": "Work",
            "query": "is:unread",
            "avatarUrl": "/media/avatars/a/1.png",
            "folders": [
                { "accountId": "away@example.org", "folderId": "INBOX" },
                { "accountId": "user1@example.org", "folderId": "INBOX" },
            ],
        });
        let offered = [
            folder("user1@example.org", "INBOX"),
            folder("user1@example.org", "Projects"),
        ];
        let now = edited(&view, " Plans ", "", &offered[1..], &offered);
        assert_eq!(
            folders_of(&now),
            [
                folder("away@example.org", "INBOX"),
                folder("user1@example.org", "Projects"),
            ]
        );
        assert_eq!(now["name"], "Plans");
        assert_eq!(now["avatarUrl"], view["avatarUrl"]);
        assert!(now.get("query").is_none());
    }

    #[test]
    fn a_search_has_no_count() {
        let mut view = json!({
            "id": "a",
            "name": "Work",
            "folders": [{ "accountId": "user1@example.org", "folderId": "INBOX" }],
        });
        assert_eq!(counted_as_board(&view)["columns"], view["folders"]);
        view["query"] = json!("from:maya");
        assert_eq!(counted_as_board(&view)["columns"], json!([]));
    }
}
