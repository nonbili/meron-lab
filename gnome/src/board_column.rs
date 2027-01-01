//! One column of the board: making it, its menu, and loading what it lists.

use super::board::{Column, Filter, nothing_here, unread_in};
use super::board_search::narrowed;
use super::boards::{ColumnSpec, columns};
use super::i18n::{plain, t};
use super::menus::Item;
use super::more::Pager;
use super::{FOLDERS, Load, Window, folders, is_feeds, label, menus, str_of, unified_title};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

impl Window {
    /// The unread mail of a column's folder, or of the `threads` it shows where
    /// that isn't all.
    pub(super) fn show_column_count(&self, column: &Column, threads: &[Value]) {
        let (spec, accounts) = (&column.spec, self.accounts.borrow());
        let counted = column.counted.borrow();
        let unread = counted.as_ref().map(|counted| {
            let role = spec.role().map(|role| role.role);
            let each = counted.iter().map(|(account, (unread, since))| {
                let folder = json!({
                    "account_id": account,
                    "folder_id": spec.folder,
                    "folder_role": role,
                });
                self.board.marks.count(&folder, *unread, *since, &accounts)
            });
            each.sum()
        });
        let unread = unread.unwrap_or_else(|| unread_in(threads));
        column.count.set_label(&unread.to_string());
        column.count.set_visible(unread > 0);
    }

    pub(super) fn column_of_feeds(&self, spec: &ColumnSpec) -> bool {
        self.account(&spec.account)
            .is_some_and(|account| is_feeds(&account))
    }

    /// What a column is called: its search, or its folder.
    pub(super) fn column_title(&self, spec: &ColumnSpec) -> String {
        if let Some(query) = &spec.query {
            return query.clone();
        }
        if spec.of_chats() {
            return self.chat_source_title(&spec.source());
        }
        if spec.starred() {
            return t("kanban.columns.unifiedStarred").to_string();
        }
        if spec.unified() {
            return match spec.role() {
                Some(role) => unified_title(role).to_string(),
                None => spec.folder.clone(),
            };
        }
        if spec.inbox() {
            return match self.account(&spec.account) {
                Some(account) if is_feeds(&account) => str_of(&account, "display_name"),
                _ => FOLDERS[0].label.to_string(),
            };
        }
        let listed = self.board.listed.borrow();
        let row = listed.get(&spec.account).and_then(|listed| {
            folders::tree(listed).into_iter().find(|row| {
                let folder = row.folder.as_ref();
                folder.is_some_and(|folder| str_of(folder, "name") == spec.folder)
            })
        });
        row.map_or_else(|| spec.folder.clone(), |row| row.leaf)
    }

    pub(super) fn new_column(self: &Rc<Self>, spec: ColumnSpec) -> Rc<Column> {
        let service = super::frame::service_mark(14);
        service.set_visible(false);
        let avatar = match self.account(&spec.account) {
            Some(account) => self.account_avatar(&account, 28),
            None if spec.of_chats() => {
                let account = self.source_account(&spec.account).unwrap_or_default();
                let picture = str_of(&account, "avatar");
                self.chat_avatar(&str_of(&account, "name"), &picture, 28)
            }
            None => crate::avatar::new(28, Some(t("accounts.unified")), true),
        };
        let title = label(&self.column_title(&spec), &["heading", "column-name"]);
        title.set_tooltip_text(Some(&self.column_place(&spec)));
        let (switch, name): (Option<gtk::MenuButton>, gtk::Widget) = if spec.of_chats() {
            title.set_hexpand(true);
            // A long name is cut short: it would make the column wider than
            // others.
            title.set_max_width_chars(1);
            (None, title.clone().upcast())
        } else {
            let (button, place) = self.folder_switch(&spec, &title);
            (Some(button), place.upcast())
        };
        let count = gtk::Label::new(None);
        count.add_css_class("count-badge");
        count.set_valign(gtk::Align::Center);
        count.set_halign(gtk::Align::Center);
        count.set_visible(false);
        let minimize = super::column_fold::button();
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(t("kanban.actions.columnActions"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("kanban-head");
        let tile = gtk::Overlay::builder()
            .child(&avatar)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        tile.add_overlay(&service);
        head.append(&tile);
        head.append(&name);
        head.append(&count);
        head.append(&minimize);
        head.append(&menu);

        let list = gtk::ListBox::new();
        list.add_css_class("kanban-list");
        let list_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let pager = Pager::new(list_scroll);
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("kanban-column");
        widget.append(&head);
        widget.append(&pager.widget);

        let column = Rc::new(Column {
            spec,
            widget,
            avatar,
            avatar_name: RefCell::default(),
            service,
            title: title.clone(),
            switch,
            list,
            count,
            counted: RefCell::default(),
            stored: RefCell::default(),
            pager,
            asked: RefCell::default(),
            menu: menu.clone(),
            threads: RefCell::default(),
            minimized: Rc::default(),
            turn: OnceCell::new(),
            loads_started: Cell::new(0),
            load_shown: Cell::new(0),
            fetch_started: Cell::new(0),
            live: Cell::new(false),
            fetched: Cell::new(false),
        });
        self.wire_column_menu(&column, &head);
        self.show_column_filter(&column);
        super::switch_folder::offer(&column, self.can_switch(&column.spec));
        self.make_draggable(&column.widget, &head);
        self.take_cards(&column);
        self.wire_triage(&column.list);

        // The column holds its widgets, so what they do holds it weakly: one
        // taken off the board would stay in memory.
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        column.pager.connect(move || {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.load_column(c, Load::More);
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        column.list.connect_row_activated(move |_, row| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            let thread = c.threads.borrow().get(row.index() as usize).cloned();
            if let Some(thread) = thread {
                w.open_row(row, thread);
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        super::on_double_click(&column.list, move |index| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            let thread = c.threads.borrow().get(index).cloned();
            if let Some(thread) = thread {
                w.keep_thread(&str_of(&thread, "thread_id"));
            }
        });

        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        let saved = move |minimized: bool| {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.save_minimized(&c.spec, minimized);
            }
        };
        let w = Rc::downgrade(self);
        let turn = super::column_fold::foldable(
            &column.widget,
            &head,
            &minimize,
            &title,
            &[name, menu.upcast(), column.pager.widget.clone().upcast()],
            &column.minimized,
            self.is_minimized(&column.spec),
            move |widget, minimized| {
                if let Some(w) = w.upgrade() {
                    w.board.fit(widget, minimized);
                }
            },
            saved,
        );
        let _ = column.turn.set(turn);
        column
    }

    /// The column's menu, from its button and from a right click on its head,
    /// which is all there is of it while minimized.
    fn wire_column_menu(self: &Rc<Self>, column: &Rc<Column>, head: &gtk::Box) {
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
        column.menu.set_create_popup_func(move |button| {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                let items = w.column_items(&c);
                button.set_popover(Some(&menus::popover(&items)));
            }
        });
        let click = gtk::GestureClick::builder().button(3).build();
        let (w, c, over) = (Rc::downgrade(self), Rc::downgrade(column), head.downgrade());
        click.connect_pressed(move |click, _, x, y| {
            let (Some(w), Some(c), Some(over)) = (w.upgrade(), c.upgrade(), over.upgrade()) else {
                return;
            };
            click.set_state(gtk::EventSequenceState::Claimed);
            let menu = menus::popover(&w.column_items(&c));
            menu.set_halign(gtk::Align::Start);
            w.popup_over(over.upcast_ref(), (x, y), &menu);
        });
        head.add_controller(click);
    }

    /// What can be done with a column, in groups, as in Meron.
    fn column_items(self: &Rc<Self>, column: &Rc<Column>) -> menus::Groups {
        let spec = &column.spec;
        let item = |icon, text: &str, run: fn(&Rc<Window>, Rc<Column>)| {
            let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
            Item::new(icon, text, move || {
                if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                    run(&w, c);
                }
            })
        };
        let read = item(
            "meron-mail-read-symbolic",
            t("threads.actions.markAllAsRead"),
            |w, c| w.mark_read(vec![c.spec.clone()]),
        )
        // Its badge shows whenever there is something to read, but may count
        // only what is shown, where this marks the whole folder.
        .enabled(column.count.get_visible() || column.is_narrowed());
        let remove = item(
            "window-close-symbolic",
            t("kanban.actions.hideColumn"),
            |w, c| {
                w.change_columns(|columns| columns.retain(|other| *other != c.spec));
                w.redraw_columns();
            },
        );
        let (held, moved) = (spec.clone(), spec.clone());
        let elsewhere = self.move_to_board_item(
            move |board| columns(board).contains(&held),
            move |w, board| w.move_column_to(&moved, board),
        );
        if spec.of_chats() {
            return vec![vec![read], elsewhere.into_iter().chain([remove]).collect()];
        }

        let mut filters = Vec::new();
        if !column.minimized.get() {
            let (now, only) = self.column_filter(column);
            for (icon, text, filter) in [
                ("meron-inbox-symbolic", t("filters.all"), Filter::All),
                ("mail-unread-symbolic", t("filters.unread"), Filter::Unread),
                ("starred-symbolic", t("filters.starred"), Filter::Starred),
            ] {
                let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
                let filtered = Item::new(icon, text, move || {
                    if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                        w.filter_column(c, |own| own.filter = Some(filter));
                    }
                });
                filters.push(filtered.on(now == filter));
            }
            let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
            let attached = Item::new(
                "mail-attachment-symbolic",
                t("filters.hasAttachment"),
                move || {
                    if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                        w.filter_column(c, |own| own.attachments = Some(!only));
                    }
                },
            );
            filters.push(attached.on(only));
        }

        let folder = self.column_folder(spec);
        let role = folder.as_ref().map(|folder| str_of(folder, "role"));
        let role = role.unwrap_or_default();
        let feeds = self.column_of_feeds(spec);
        let mut acts = Vec::new();
        if self.marking_read(spec).is_some() {
            acts.push(read);
        }
        let empties = match role.as_str() {
            "trash" => Some(t("threads.actions.emptyTrash")),
            "junk" => Some(t("threads.actions.emptyJunk")),
            _ => None,
        };
        if let Some(text) = empties {
            let empty = item("edit-clear-all-symbolic", text, |w, c| {
                if let Some(folder) = w.column_folder(&c.spec) {
                    w.empty_folder(&c.spec.account, &folder);
                }
            });
            acts.push(empty.danger());
        }
        acts.push(item(
            "edit-find-symbolic",
            t("kanban.actions.search"),
            |w, c| {
                w.limit_search(Some(c.clone()));
                c.widen();
                w.board
                    .save_sensitive(c.spec.query.is_none() && !c.spec.starred());
                w.board.search.grab_focus();
                if !w.board.search.text().is_empty() {
                    w.clone().load_board();
                }
            },
        ));
        let searching = !self.board.search.text().trim().is_empty()
            && match self.board.search_column.borrow().as_ref() {
                Some(searched) => Rc::ptr_eq(searched, column),
                None => true,
            };
        if searching && spec.query.is_none() && !spec.starred() {
            acts.push(item(
                "bookmark-new-symbolic",
                t("kanban.actions.saveSearchAsColumn"),
                |w, c| w.save_search(&c.spec, &w.board.search.text()),
            ));
        }
        if spec.query.is_some() {
            acts.push(item(
                "document-edit-symbolic",
                t("kanban.actions.editSearch"),
                |w, c| w.edit_search(&c.spec),
            ));
        }

        let mut whole = vec![item(
            "view-refresh-symbolic",
            if feeds {
                t("feeds.actions.syncFeeds")
            } else {
                t("threads.actions.syncMailbox")
            },
            |w, c| w.clone().load_column(c, Load::Fetch),
        )];
        if folder.is_some() && !feeds && self.core.offers("messages.exportUids") {
            whole.push(item(
                "document-save-symbolic",
                t("folders.exportEml"),
                |w, c| {
                    let title = w.column_title(&c.spec);
                    w.export_folder(&c.spec.account, &c.spec.folder, &title);
                },
            ));
        }
        whole.extend(elsewhere);
        whole.push(remove);

        let mut own = Vec::new();
        if !spec.unified() {
            own.push(item(
                "folder-new-symbolic",
                t("folders.newFolderOrLabel"),
                |w, c| {
                    let listed = w.folders_listed(&c.spec.account);
                    let from = c.spec.clone();
                    w.make_folder(&from.account.clone(), &listed, move |w, folder| {
                        // The column goes on to it, as in Meron.
                        let mut to = from.clone();
                        to.folder = folder.to_string();
                        w.switch_column(&from, to);
                    });
                },
            ));
        }
        // The server's special folders stay, and so do those with one in
        // them.
        if let Some(folder) = folder.filter(|_| role == "folder") {
            own.push(item(
                "document-edit-symbolic",
                t("folders.rename.action"),
                |w, c| {
                    if let Some(folder) = w.column_folder(&c.spec) {
                        w.rename_folder(&c.spec.account, &folder);
                    }
                },
            ));
            let listed = self.folders_listed(&spec.account);
            if !super::folder_actions::holds_special(&listed, &folder) {
                let delete = item("user-trash-symbolic", t("folders.delete.action"), |w, c| {
                    if let Some(folder) = w.column_folder(&c.spec) {
                        let listed = w.folders_listed(&c.spec.account);
                        w.delete_folder(&c.spec.account, &listed, &folder);
                    }
                });
                own.push(delete.danger());
            }
        }
        vec![filters, acts, whole, own]
    }

    fn folders_listed(&self, account: &str) -> Vec<Value> {
        let listed = self.board.listed.borrow();
        listed.get(account).cloned().unwrap_or_default()
    }

    /// The folder a column shows, where it is one of an account: not of all
    /// of them, nor a search in it.
    fn column_folder(&self, spec: &ColumnSpec) -> Option<Value> {
        if spec.unified() || spec.of_chats() || spec.query.is_some() {
            return None;
        }
        self.folders_listed(&spec.account)
            .into_iter()
            .find(|folder| {
                super::folder_actions::same_folder(&str_of(folder, "name"), &spec.folder)
            })
    }

    /// Show the chats as they are known now in the columns of them.
    pub(super) fn load_chat_columns(self: &Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.iter().filter(|column| column.spec.of_chats()) {
            self.load_chat_column(column);
        }
    }

    fn load_chat_column(self: &Rc<Self>, column: &Rc<Column>) {
        let (board, spec) = (&self.board, &column.spec);
        // Drawn again, the column would drop the card being dragged.
        if board.carried.borrow().is_some() {
            return board.redraw.set(true);
        }
        let account = self.source_account(&spec.account).unwrap_or_default();
        let name = str_of(&account, "name");
        if *column.avatar_name.borrow() != name {
            crate::avatar::set_name(&column.avatar, &name);
            column.avatar_name.replace(name);
        }
        self.show_chat_picture(&column.avatar, &str_of(&account, "avatar"));
        let service = str_of(&account, "service");
        column.service.set_visible(!service.is_empty());
        column
            .service
            .set_icon_name(Some(super::accounts::service_icon(&service)));
        // The title leaves the service to this mark, which so has to say it.
        column
            .service
            .update_property(&[gtk::accessible::Property::Label(
                super::chats::service_name(&service),
            )]);
        column.title.set_label(&self.column_title(spec));
        column
            .title
            .set_tooltip_text(Some(&self.column_place(spec)));
        let all = self.chats_of(&[spec.source()]);
        let unread = Window::news_among(&all);
        column.count.set_label(&unread.to_string());
        column.count.set_visible(unread > 0);

        let searched = board.search_column.borrow().clone();
        let searched = searched.is_none_or(|at| Rc::ptr_eq(&at, column));
        let typed = board.search.text();
        let words = if searched { typed.trim() } else { "" };
        let says = if all.is_empty() {
            self.no_chats_text(&spec.account)
        } else if words.is_empty() {
            t("empty.noChats").to_string()
        } else {
            t("chats.noResults").to_string()
        };
        // Chats have no stars: filtered by them, there are none to show.
        let says = match self.board_filter().0 {
            Filter::Starred if !all.is_empty() => t("empty.noStarredItems").to_string(),
            Filter::Unread if !all.is_empty() && words.is_empty() => {
                t("kanban.emptyUnreadColumn").to_string()
            }
            _ => says,
        };
        let chats = self.chats_passing(all, self.board_filter().0, words);
        let shown = column.threads.borrow().clone();
        if shown != chats || chats.is_empty() {
            self.clone().fill_list(&column.list, &shown, &chats);
            column.list.set_placeholder(Some(&nothing_here(&says)));
            column.threads.replace(chats);
        }
    }

    pub(super) fn load_column(self: Rc<Self>, column: Rc<Column>, load: Load) {
        if column.spec.of_chats() {
            return self.load_chat_column(&column);
        }
        let typed = self.board.search.text().to_string();
        let (filter, attachments) = self.column_filter(&column);
        // The search applies to every column, or only the one it is limited to.
        let searched = self
            .board
            .search_column
            .borrow()
            .as_ref()
            .is_none_or(|c| Rc::ptr_eq(c, &column));
        let query = narrowed(
            column.spec.query.as_deref(),
            if searched { &typed } else { "" },
        );
        // Another search or filter makes it another list.
        let asked = Some((query.clone(), filter, attachments));
        if *column.asked.borrow() != asked {
            column.asked.replace(asked.clone());
            column.live.set(false);
            column.pager.restart();
            if searched
                && !typed.trim().is_empty()
                && !column.spec.starred()
                && load != Load::Fetch
                && self.searches_server(&column.spec.account)
            {
                let (w, at) = (Rc::downgrade(&self), Rc::downgrade(&column));
                column.pager.search(move || {
                    if let (Some(w), Some(column)) = (w.upgrade(), at.upgrade()) {
                        w.load_column(column, Load::Fetch);
                    }
                });
            }
        }
        let more = match load {
            Load::More => match column.pager.begin() {
                Some(more) => Some(more),
                None => return,
            },
            _ => None,
        };
        let limit = column.pager.limit();
        let seq = column.loads_started.get() + 1;
        column.loads_started.set(seq);
        if load == Load::Fetch {
            column.fetch_started.set(seq);
            column.pager.asked();
        }
        let since = self.board.marks.now();
        let was_live = column.live.get();
        glib::spawn_future_local(async move {
            let (method, mut params) = reading(&column.spec, &query, filter.name(), attachments);
            params["refresh"] = json!(load == Load::Fetch);
            match &more {
                Some(more) => params["before_cursor"] = json!(more.cursor),
                // Redrawn, it goes as far as it did.
                None => params["limit"] = json!(limit),
            }
            let result = self.core.call(method, params).await;
            let board = &self.board;
            // The servers' answer to a search shows over a redraw of what is
            // stored, which has less.
            let live_search = load == Load::Fetch && !query.is_empty();
            // Another search, filter or column to search makes it another
            // list, which this says nothing of.
            let current = board.search.text() == typed
                && *column.asked.borrow() == asked
                && self.column_filter(&column) == (filter, attachments);
            // Asked again since, the servers' later answer is the one to show.
            if live_search && seq < column.fetch_started.get() {
                return;
            }
            if live_search && current {
                column.pager.searched();
            }
            let result = match result {
                Ok(result) => result,
                Err(err) => {
                    if let Some(more) = &more {
                        column.pager.failed(more);
                    }
                    self.say(&plain(&err));
                    // Nothing more comes: what is stored is all there is.
                    if live_search && more.is_none() && current {
                        self.load_column(column, Load::Quiet);
                    }
                    return;
                }
            };
            if !current {
                // Nothing if it is another list by now.
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            if let Some(more) = &more
                && !column.pager.follows(more)
            {
                return;
            }
            // Never fetched, it isn't empty yet: what comes in is told.
            if result["folder_synced"] == false
                && load != Load::Fetch
                && !column.fetched.replace(true)
            {
                self.clone().load_column(column.clone(), Load::Fetch);
            }
            if live_search && super::more::is_partial_search(&result) {
                self.say(t("threads.searchServerUnavailable"));
            }
            // The servers answered while the store was read, which may have
            // less.
            let outdone = load == Load::Quiet && column.live.get() && !was_live;
            if outdone || (seq < column.load_shown.get() && !live_search) {
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            // Drawn again, the column would drop the card being dragged.
            if board.carried.borrow().is_some() {
                board.redraw.set(true);
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            column.load_shown.set(seq.max(column.load_shown.get()));
            if more.is_none() {
                column
                    .live
                    .set(live_search && searched && !typed.trim().is_empty());
            }
            let page = &result[if column.spec.starred() {
                "items"
            } else {
                "threads"
            }];
            let mut threads = page.as_array().cloned().unwrap_or_default();
            let mut stored = column.stored.borrow_mut();
            stored.keep(&threads, since, more.is_some());
            drop(stored);
            self.show_marked(&mut threads, since);
            let shown = column.threads.borrow().clone();
            let next = str_of(&result, "next_cursor");
            let threads = match &more {
                Some(more) => {
                    let threads = super::more::joined(shown.clone(), threads);
                    let count = threads.len() - shown.len();
                    let partly = super::more::is_partial(&result);
                    column.pager.grew(more, next, count, partly);
                    threads
                }
                None => {
                    column.pager.reread(next);
                    threads
                }
            };
            // The folder's own count, where the column shows all of it.
            let counted = result["folder_unread"].as_u64();
            let counted = counted.filter(|_| query.is_empty()).map(|unread| {
                // A later page counts only the accounts it is from.
                let mut all = match &more {
                    Some(_) => column.counted.take().unwrap_or_default(),
                    None => BTreeMap::new(),
                };
                let by_account = result["folder_unreads"].as_object();
                match by_account.filter(|_| column.spec.unified()) {
                    Some(by_account) => all.extend(by_account.iter().map(|(account, unread)| {
                        (account.clone(), (unread.as_u64().unwrap_or(0), since))
                    })),
                    None => {
                        all.insert(column.spec.account.clone(), (unread, since));
                    }
                }
                all
            });
            column.counted.replace(counted);
            self.show_column_count(&column, &threads);
            let made = self.clone().fill_list(&column.list, &shown, &threads);
            // Emptied, a list lets go of what it says when empty.
            let says = if column.pager.is_searching() {
                t("crypto.lookup.searching")
            } else if !query.is_empty() || attachments {
                t("empty.noMatchingMail")
            } else {
                match filter {
                    Filter::Unread => t("kanban.emptyUnreadColumn"),
                    Filter::Starred => t("kanban.emptyStarredColumn"),
                    Filter::All => t("empty.nothingHereYet"),
                }
            };
            column.list.set_placeholder(Some(&nothing_here(says)));
            *column.threads.borrow_mut() = threads;
            self.carry_cards(&column, &made);
        });
    }
}

/// The call that reads a column, and its parameters.
fn reading(
    spec: &ColumnSpec,
    query: &str,
    filter: &str,
    attachments: bool,
) -> (&'static str, Value) {
    let mut params = json!({
        "limit": super::more::PAGE,
        "query": query,
        "filter": filter,
        "attachments": attachments,
    });
    if spec.starred() {
        return ("mail.starredItems", params);
    }
    if spec.unified() {
        params["folder_role"] = json!(spec.folder.to_lowercase());
        return ("messages.unifiedRecent", params);
    }
    params["account"] = json!(spec.account);
    params["folder"] = json!(spec.folder);
    params["group"] = json!(true);
    ("messages.recent", params)
}

/// The accounts whose mail was to be marked read and wasn't, and why: one may
/// fail while the rest go on.
pub(super) fn refused(result: &Value) -> Vec<(String, String)> {
    let failures = result["failures"].as_array().into_iter().flatten();
    failures
        .map(|one| (str_of(one, "account_id"), str_of(one, "message")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_is_read_from_where_it_shows() {
        let (method, params) = reading(&ColumnSpec::everywhere("sent"), "", "unread", false);
        assert_eq!(method, "messages.unifiedRecent");
        assert_eq!(params["folder_role"], "sent");
        let some =
            json!({ "ok": false, "failures": [{ "account_id": "a", "message": "Offline" }] });
        assert_eq!(refused(&some), [("a".to_string(), "Offline".to_string())]);
        assert!(refused(&json!({ "ok": true, "failures": [] })).is_empty());
        assert!(refused(&json!({ "ok": true })).is_empty());
        assert_eq!(params["filter"], "unread");
        let (method, params) = reading(&ColumnSpec::new("a", "Work"), "x", "", true);
        assert_eq!(method, "messages.recent");
        assert_eq!(params["folder"], "Work");
        assert_eq!(params["attachments"], true);
        let starred = ColumnSpec::everywhere("starred");
        assert_eq!(reading(&starred, "", "", false).0, "mail.starredItems");
    }
}
