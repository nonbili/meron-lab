//! Meron's smart folders: folders of any mail accounts read as one list, or,
//! with a search, only their mail that matches. They sit in the strip between
//! the unified inbox and the boards, are kept with the settings every Meron
//! app shares, and the core reads one as it does the unified inbox.

use super::boards::ColumnSpec;
use super::chat_sources::{Source, chat_account_of};
use super::i18n::{fill_in, t, tf};
use super::{FOLDERS, Load, Mailbox, Shown, Window, ask, folders, is_feeds, label, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

pub const VIEWS: &str = "custom_views";

/// What a smart folder's `groupBy` is where it lists people. Any other is of a
/// newer version, and stays.
const BY_PERSON: &str = "person";
const BY_PERSON_AND_ACCOUNT: &str = "personAccount";

/// What one that lists people can take in, in its `include`, of senders never
/// written to, beyond personal mail. Others are of a newer version, and stay.
const AUTOMATED: &str = "automated";
const NEWSLETTERS: &str = "newsletters";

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
pub type Folder = (String, String);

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

/// Whether a smart folder lists the people one exchanges mail with rather than
/// threads. A search lists the mail that matches, whatever else is set.
pub fn lists_people(view: &Value) -> bool {
    (view["groupBy"] == BY_PERSON || keeps_apart(view)) && !is_search(view)
}

/// Whether one that lists people lists them once for each account.
pub fn keeps_apart(view: &Value) -> bool {
    view["groupBy"] == BY_PERSON_AND_ACCOUNT
}

fn includes(view: &Value, kind: &str) -> bool {
    let included = view["include"].as_array();
    included.is_some_and(|kinds| kinds.iter().any(|included| included == kind))
}

/// Take `kind` in to what `view` lists, or leave it out.
fn include(view: &mut Value, kind: &str, on: bool) {
    let mut kinds = view["include"].as_array().cloned().unwrap_or_default();
    kinds.retain(|included| included != kind);
    if on {
        kinds.push(json!(kind));
    }
    if !kinds.is_empty() {
        view["include"] = json!(kinds);
    } else if let Some(view) = view.as_object_mut() {
        view.remove("include");
    }
}

pub fn folders_of(view: &Value) -> Vec<Folder> {
    let folders = view["folders"].as_array().into_iter().flatten();
    folders
        .map(|folder| (str_of(folder, "accountId"), str_of(folder, "folderId")))
        .filter(|(account, folder)| !account.is_empty() && !folder.is_empty())
        .collect()
}

/// `view` as a board of its folders, which is how its unread mail is counted.
/// A search has no count: its folders have mail it doesn't list. Nor do those
/// of one that lists people, whose mail is counted by itself.
pub fn counted_as_board(view: &Value) -> Value {
    let columns = if is_search(view) || lists_people(view) {
        json!([])
    } else {
        view["folders"].clone()
    };
    json!({ "id": view["id"], "columns": columns })
}

/// What a smart folder is said to list.
#[derive(Clone, Copy, PartialEq)]
enum Lists<'a> {
    /// Threads, or only those that match a search.
    Mail(&'a str),
    /// People, with those of each account `apart` or not, and with senders of
    /// these kinds of mail or not.
    People {
        apart: bool,
        automated: bool,
        newsletters: bool,
    },
}

/// What `view` is saved as with these picked. The folders the form didn't
/// list stay: their account may not be on this computer yet.
fn edited(view: &Value, name: &str, lists: Lists, picked: &[Folder], offered: &[Folder]) -> Value {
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
    let query = match lists {
        Lists::Mail(query) => query.trim(),
        Lists::People { .. } => "",
    };
    if query.is_empty() {
        now.as_object_mut().map(|view| view.remove("query"));
    } else {
        now["query"] = json!(query);
    }
    match lists {
        Lists::People {
            apart,
            automated,
            newsletters,
        } => {
            now["groupBy"] = json!(if apart {
                BY_PERSON_AND_ACCOUNT
            } else {
                BY_PERSON
            });
            include(&mut now, AUTOMATED, automated);
            include(&mut now, NEWSLETTERS, newsletters);
        }
        Lists::Mail(_) if now["groupBy"] == BY_PERSON || keeps_apart(&now) => {
            now.as_object_mut().map(|view| view.remove("groupBy"));
        }
        Lists::Mail(_) => {}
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

    pub fn view_of(&self, id: &str) -> Option<Value> {
        let views = self.prefs.views();
        views.into_iter().find(|view| str_of(view, "id") == id)
    }

    /// Whether the mail list shows mail of `account`.
    pub fn lists_mail_of(&self, account: &Value) -> bool {
        match &*self.mailbox.borrow() {
            Mailbox::Account { id, .. } => account["id"] == **id,
            Mailbox::Unified => account["included_in_unified"] != false,
            Mailbox::View { id, .. } => self.view_of(id).is_some_and(|view| {
                folders_of(&view)
                    .iter()
                    .any(|(of, _)| account["id"] == **of)
            }),
        }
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
        self.people_views_changed();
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
                let avatar = crate::avatar::new(crate::frame::TILE, None, false);
                avatar.set_custom_image(Some(&picture));
                avatar.upcast()
            }
            None => {
                let icon = gtk::Image::from_icon_name(icon_of(view));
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
            choices.push((
                "meron-mail-read-symbolic",
                t("threads.actions.markAllAsRead"),
                act(|w, id| w.mark_view_read(id)),
            ));
        }
        choices.push((
            "document-edit-symbolic",
            t("views.edit"),
            act(|w, id| w.edit_view(id)),
        ));
        choices.push((
            "user-trash-symbolic",
            t("views.delete"),
            act(|w, id| w.delete_view(id)),
        ));
        choices
    }

    fn mark_view_read(self: &Rc<Self>, id: &str) {
        let Some(view) = self.view_of(id) else { return };
        if lists_people(&view) {
            return self.mark_all_people_read(id);
        }
        let calls = folders_of(&view)
            .into_iter()
            // One it can't read here has nothing to mark either.
            .filter(|(account, _)| self.account(account).is_some())
            .map(|(account, folder)| {
                let params = json!({ "account": account, "folder": folder });
                let spec = ColumnSpec::new(&account, &folder);
                (spec, "messages.markAllRead", params)
            })
            .collect();
        self.mark_folders_read(calls, self.view_chats(id), true);
    }

    /// Move a smart folder `step` places down the strip, or up.
    pub fn move_view(self: &Rc<Self>, id: &str, step: isize) {
        let mut views = self.prefs.views();
        let from = views.iter().position(|view| str_of(view, "id") == id);
        let to = from.and_then(|at| at.checked_add_signed(step));
        if let (Some(from), Some(to)) = (from, to.filter(|to| *to < views.len())) {
            let view = views.remove(from);
            views.insert(to, view);
            let w = self.clone();
            glib::spawn_future_local(async move { w.save_views(views).await });
        }
    }

    fn delete_view(self: &Rc<Self>, id: &str) {
        let Some(view) = self.view_of(id) else { return };
        let (w, id) = (self.clone(), id.to_string());
        glib::spawn_future_local(async move {
            let title = t("views.deleteTitle");
            let body = tf("views.deleteMessage", &[("name", &str_of(&view, "name"))]);
            if ask::confirm(&w.window, title, &body, t("buttons.delete"), true).await {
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
            look.set_label(t("views.saveSearch"));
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
                    Mailbox::View { id, .. } => w
                        .view_of(id)
                        .is_some_and(|view| is_search(&view) || lists_people(&view)),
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
                    return w.say(t("kanban.actions.saveSearchNeedsFields"));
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
        let name = adw::EntryRow::builder().title(t("views.name")).build();
        name.set_text(&if is_new && query.is_empty() {
            t("views.defaultName").to_string()
        } else if is_new {
            query.to_string()
        } else {
            str_of(&view, "name")
        });
        let search = adw::EntryRow::builder()
            .title(t("views.queryPlaceholder"))
            .text(query)
            .build();
        let kinds = [t("settings.sections.messages"), t("views.people")];
        let kind = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .can_shrink(false)
            .build();
        for title in kinds {
            kind.add(adw::Toggle::builder().label(title).build());
        }
        kind.set_active(u32::from(lists_people(&view)));
        let kind_row = adw::ActionRow::builder().title(t("views.lists")).build();
        kind_row.add_suffix(&kind);
        let apart = adw::SwitchRow::builder()
            .title(t("views.separateAccounts"))
            .subtitle(t("views.separateAccountsHint"))
            .active(keeps_apart(&view))
            .build();
        let automated = adw::SwitchRow::builder()
            .title(t("views.includeAutomated"))
            .subtitle(t("views.includeAutomatedHint"))
            .active(includes(&view, AUTOMATED))
            .build();
        let newsletters = adw::SwitchRow::builder()
            .title(t("views.includeNewsletters"))
            .subtitle(t("views.includeNewslettersHint"))
            .active(includes(&view, NEWSLETTERS))
            .build();
        look.add(&name);
        look.add(&kind_row);
        look.add(&search);
        look.add(&apart);
        look.add(&automated);
        look.add(&newsletters);
        let picture = Rc::new(RefCell::new(str_of(&view, "avatarUrl")));
        let avatar = crate::avatar::new(36, None, false);
        avatar.set_custom_image(self.kept_picture(&picture.borrow()).as_ref());
        let kept = picture.clone();
        look.add(
            &self.picture_choice(&str_of(&view, "id"), &avatar, move |url| {
                kept.replace(url);
                async { true }
            }),
        );

        let places = adw::PreferencesGroup::builder()
            .title(t("search.scope.label"))
            .build();
        let mut checks: Vec<(Folder, gtk::CheckButton)> = Vec::new();
        let accounts: Vec<Value> = {
            let accounts = self.accounts.borrow();
            let mail = accounts.iter().filter(|account| !is_feeds(account));
            mail.cloned().collect()
        };
        let only = accounts.len() == 1;
        // Local folders are no account to write from.
        let mail_accounts = accounts.iter().filter(|account| account["id"] != "local");
        let may_be_apart = mail_accounts.count() > 1 || apart.is_active();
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
                    Some("inbox") => FOLDERS[0].label.t(),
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
        // What it lists says what else there is to choose.
        let follow = {
            let (places, avatar) = (places.downgrade(), avatar.downgrade());
            let (kind, search) = (kind.downgrade(), search.downgrade());
            let (apart, kind_row) = (apart.downgrade(), kind_row.downgrade());
            let taken_in = [automated.downgrade(), newsletters.downgrade()];
            Rc::new(move || {
                let (Some(places), Some(avatar)) = (places.upgrade(), avatar.upgrade()) else {
                    return;
                };
                let (Some(kind), Some(search), Some(apart), Some(kind_row)) = (
                    kind.upgrade(),
                    search.upgrade(),
                    apart.upgrade(),
                    kind_row.upgrade(),
                ) else {
                    return;
                };
                let people = kind.active() == 1;
                // The words are kept, for changing one's mind.
                let searches = !people && !search.text().trim().is_empty();
                search.set_visible(!people);
                apart.set_visible(people && may_be_apart);
                for row in taken_in.iter().filter_map(|row| row.upgrade()) {
                    row.set_visible(people);
                }
                kind_row.set_subtitle(if people { t("views.peopleHint") } else { "" });
                places.set_description(Some(if people {
                    t("views.peopleFoldersHint")
                } else if searches {
                    t("views.searchFoldersHint")
                } else {
                    t("views.foldersHint")
                }));
                avatar.set_icon_name(Some(icon(searches, people)));
                // A saved search is one of mail.
                for section in chat_sections.iter().filter_map(|section| section.upgrade()) {
                    section.set_visible(!searches);
                }
            })
        };
        follow();
        let typed = follow.clone();
        search.connect_changed(move |_| typed());
        kind.connect_active_notify(move |_| follow());

        let w = Rc::downgrade(self);
        let (named, searched) = (name.clone(), search.clone());
        let send = move || {
            let typed = named.text().trim().to_string();
            let query = searched.text();
            let lists = if kind.active() == 1 {
                Lists::People {
                    apart: apart.is_active(),
                    automated: automated.is_active(),
                    newsletters: newsletters.is_active(),
                }
            } else {
                Lists::Mail(&query)
            };
            // The chats aren't offered then, though they may have been picked.
            let of_mail = matches!(lists, Lists::Mail(query) if !query.trim().is_empty());
            let is_chats = |folder: &Folder| chat_account_of(&folder.0).is_some();
            let on = |(folder, check): &(Folder, gtk::CheckButton)| {
                let picked = check.is_active() && !(of_mail && is_chats(folder));
                picked.then(|| folder.clone())
            };
            let chosen: Vec<Folder> = checks.iter().filter_map(on).collect();
            let offered: Vec<Folder> = checks.iter().map(|(folder, _)| folder.clone()).collect();
            let mut now = edited(&view, &typed, lists, &chosen, &offered);
            let picture = picture.borrow().clone();
            if picture.is_empty() {
                now.as_object_mut().map(|view| view.remove("avatarUrl"));
            } else {
                now["avatarUrl"] = json!(picture);
            }
            let w = w.clone();
            async move {
                if typed.is_empty() {
                    return Err(fill_in("views.name"));
                }
                let folders = folders_of(&now);
                if folders.iter().all(|folder| of_mail && is_chats(folder)) {
                    return Err(t("rules.chooseFolder").to_string());
                }
                let Some(w) = w.upgrade() else { return Ok(()) };
                let (id, name) = (str_of(&now, "id"), str_of(&now, "name"));
                let mut views = w.prefs.views();
                match views.iter_mut().find(|view| str_of(view, "id") == id) {
                    Some(view) => *view = now,
                    None => views.push(now),
                }
                if !w.save_views(views).await {
                    return Err(t("mobile.android.fileSaveFailed").to_string());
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
            t("views.add")
        } else {
            t("views.edit")
        };
        let action = if is_new {
            t("settings.calendars.create")
        } else {
            t("buttons.save")
        };
        let (dialog, _) = crate::feeds::form(title, action, &[&look, &places], send);
        dialog.set_content_height(620);
        dialog.present(Some(&self.window));
        name.grab_focus();
    }
}

/// The icon of people.
pub const PEOPLE: &str = "system-users-symbolic";

/// The icon of a smart folder without a picture.
pub fn icon_of(view: &Value) -> &'static str {
    icon(is_search(view), lists_people(view))
}

fn icon(search: bool, people: bool) -> &'static str {
    if people {
        PEOPLE
    } else if search {
        "folder-saved-search-symbolic"
    } else {
        "meron-smart-folder-symbolic"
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
        let now = edited(&view, " Plans ", Lists::Mail(""), &offered[1..], &offered);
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
        view["groupBy"] = json!("person");
        assert_eq!(counted_as_board(&view)["columns"], json!([]));
        view["query"] = json!("from:maya");
        assert_eq!(counted_as_board(&view)["columns"], json!([]));
    }

    #[test]
    fn a_smart_folder_lists_people_or_mail() {
        let view = |group: &str, query: &str| json!({ "groupBy": group, "query": query });
        assert!(lists_people(&view("person", "")));
        assert!(lists_people(&view("personAccount", " ")));
        assert!(!lists_people(&view("person", "from:maya")));
        assert!(!lists_people(&view("sender", "")));
        assert!(!lists_people(&json!({})));

        let saved = |view: &Value, lists| edited(view, "Work", lists, &[], &[]);
        let search = json!({ "id": "a", "query": "from:maya" });
        let by_person = |apart| Lists::People {
            apart,
            automated: false,
            newsletters: false,
        };
        let people = saved(&search, by_person(false));
        assert_eq!(people["groupBy"], "person");
        assert!(people.get("query").is_none());
        let apart = saved(&people, by_person(true));
        assert!(keeps_apart(&apart) && lists_people(&apart));
        assert!(saved(&apart, Lists::Mail("")).get("groupBy").is_none());
        // One of a newer version stays.
        let newer = saved(&view("sender", ""), Lists::Mail(""));
        assert_eq!(newer["groupBy"], "sender");
    }

    #[test]
    fn a_list_of_people_takes_in_what_is_chosen() {
        let saved = |view: &Value, automated, newsletters| {
            let lists = Lists::People {
                apart: false,
                automated,
                newsletters,
            };
            edited(view, "Work", lists, &[], &[])
        };
        let plain = saved(&json!({ "id": "a" }), false, false);
        assert!(plain.get("include").is_none());
        let both = saved(&plain, true, true);
        assert_eq!(both["include"], json!(["automated", "newsletters"]));
        assert!(includes(&both, AUTOMATED) && includes(&both, NEWSLETTERS));
        assert!(saved(&both, false, false).get("include").is_none());
        // One of a newer version stays.
        let newer = json!({ "id": "a", "include": ["lists", "automated"] });
        let now = saved(&newer, false, true);
        assert_eq!(now["include"], json!(["lists", "newsletters"]));
    }
}
