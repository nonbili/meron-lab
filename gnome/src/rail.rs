//! The strip of mailboxes on the left: its rows, their unread counts, and which
//! of them is chosen.

use super::folder_switcher::{FOLDERS, Shown};
use super::i18n::{t, with_keys};
use super::{Load, Mailbox, Window, accounts, chats, frame, is_feeds, str_of, views};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

/// Rows of the icon strip before the account avatars.
pub(super) const RAIL_MAIL: i32 = 0;

/// The widgets of the strip.
pub(super) struct Strip {
    pub(super) root: gtk::Box,
    pub(super) compose: gtk::Button,
    pub(super) mailboxes: gtk::ListBox,
    pub(super) calendar: gtk::ToggleButton,
}

impl Strip {
    pub(super) fn new(outbox: &gtk::Button) -> Strip {
        // Left: a slim strip of icons, as in Meron. Compose on top, then one
        // icon per mailbox (names in tooltips), the calendar at the bottom.
        let compose = gtk::Button::from_icon_name("document-edit-symbolic");
        compose.set_tooltip_text(Some(&with_keys("notify.newMessage", "Ctrl+N")));
        compose.set_action_name(Some("win.compose"));
        compose.set_halign(gtk::Align::Center);
        compose.set_css_classes(&["circular", "suggested-action", "compose"]);
        let mailboxes = gtk::ListBox::new();
        mailboxes.add_css_class("rail-list");
        frame::divide_groups(&mailboxes);
        // More of them than fit are scrolled to, with no scrollbar in the way.
        let mailbox_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .vexpand(true)
            .child(&mailboxes)
            .css_classes(["rail-scroll"])
            .build();
        // Mail, the board and the full calendar are one choice: the strip's
        // calendar button stays pressed while the calendar is open.
        let calendar_icon = gtk::Image::from_icon_name("x-office-calendar-symbolic");
        calendar_icon.set_pixel_size(20);
        let calendar = gtk::ToggleButton::builder()
            .child(&frame::rail_item(&frame::tile(&calendar_icon)))
            .tooltip_text(t("calendar.title"))
            .css_classes(["rail-button"])
            .build();
        // The line over the buttons at the bottom goes with the last of them.
        let pinned = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pinned.append(&frame::rail_divider());
        pinned.append(outbox);
        pinned.append(&calendar);
        let any_pinned = {
            let (pinned, outbox, calendar) = (pinned.clone(), outbox.clone(), calendar.clone());
            move || pinned.set_visible(outbox.get_visible() || calendar.get_visible())
        };
        let shown = any_pinned.clone();
        outbox.connect_visible_notify(move |_| shown());
        calendar.connect_visible_notify(move |_| any_pinned());
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 0);
        rail.add_css_class("rail");
        // Not as wide as its tiles, which center their icons, would have it.
        rail.set_hexpand(false);
        rail.append(&compose);
        rail.append(&frame::rail_divider());
        rail.append(&mailbox_scroll);
        rail.append(&pinned);
        Strip {
            root: rail,
            compose,
            mailboxes,
            calendar,
        }
    }
}

impl Window {
    /// Open what is picked in the strip.
    pub(super) fn wire_rail(self: &Rc<Self>) {
        let w = self.clone();
        self.mailboxes.connect_row_activated(move |_, row| {
            let mailbox = match w.rail().into_iter().nth(row.index() as usize) {
                Some(views::Rail::Unified) => Mailbox::Unified,
                Some(views::Rail::View(view)) => Mailbox::View {
                    id: str_of(&view, "id"),
                    name: str_of(&view, "name"),
                },
                Some(views::Rail::Board(board)) => {
                    w.show_board_of(&str_of(&board, "id"));
                    return;
                }
                Some(views::Rail::Account(account)) => Mailbox::Account {
                    id: str_of(&account, "id"),
                    name: crate::account_name(&account),
                    feeds: is_feeds(&account),
                },
                Some(views::Rail::Chats) => return w.show_chats_of(""),
                Some(views::Rail::Chat(account)) => {
                    return w.show_chats_of(&str_of(&account, "id"));
                }
                None => return,
            };
            w.show_mailbox(mailbox);
        });

        // Pressing the calendar again while it is open keeps it open, like
        // picking the mailbox already shown.
        let w = self.clone();
        self.calendar_button.connect_clicked(move |button| {
            if button.is_active() {
                w.open_full_calendar();
            } else {
                button.set_active(true);
            }
        });
    }

    /// Show a mailbox's list, in place of whatever the window shows.
    pub(super) fn show_mailbox(self: &Rc<Self>, mailbox: Mailbox) {
        self.show_board(false);
        // One account's own folder means nothing in another: go back to
        // its Inbox. A folder every account has stays chosen.
        if *self.mailbox.borrow() != mailbox {
            let mut folder = self.folder.borrow_mut();
            if matches!(*folder, Shown::Own { .. }) {
                *folder = Shown::Role(&FOLDERS[0]);
            }
        }
        *self.mailbox.borrow_mut() = mailbox;
        self.account_folders.replace(None);
        self.render_folders();
        self.inner.set_show_content(false);
        // What is stored shows at once; new items follow from the servers.
        self.clone().load_threads(Load::Show);
        self.clone().load_threads(Load::Fetch);
        self.select_shown_mailbox();
    }

    /// Choose in the strip what the window shows.
    pub(super) fn select_shown_mailbox(&self) {
        self.keep_place();
        // While the calendar is open, no mailbox is the chosen one.
        if self.on_calendar() {
            return;
        }
        let board = self.on_board().then(|| self.board.shown.borrow().clone());
        let mailbox = self.mailbox.borrow();
        let chats = self.on_chats().then(|| {
            let listed = self.chats.listed_account();
            let id = listed.map(|account| str_of(&account, "id"));
            // One left out of the strip is among all chats.
            id.filter(|id| !self.prefs.hides(id)).unwrap_or_default()
        });
        let is_shown = |item: &views::Rail| match (item, &board, &*mailbox) {
            (views::Rail::Chats, ..) => chats.as_deref() == Some(""),
            (views::Rail::Chat(item), ..) => chats.as_ref() == Some(&str_of(item, "id")),
            _ if chats.is_some() => false,
            (views::Rail::Board(item), Some(shown), _) => str_of(item, "id") == *shown,
            (views::Rail::View(item), None, Mailbox::View { id, .. })
            | (views::Rail::Account(item), None, Mailbox::Account { id, .. }) => {
                str_of(item, "id") == *id
            }
            _ => false,
        };
        let index = self
            .rail()
            .iter()
            .position(is_shown)
            .map_or(RAIL_MAIL, |at| at as i32);
        self.mailboxes
            .select_row(self.mailboxes.row_at_index(index).as_ref());
    }

    /// Go back to the unified inbox if `account` is the one shown.
    pub(super) fn leave_account(self: &Rc<Self>, account: &str) {
        let shown = matches!(&*self.mailbox.borrow(), Mailbox::Account { id, .. } if id == account);
        if !shown {
            return;
        }
        self.mailbox.replace(Mailbox::Unified);
        self.folder.replace(Shown::Role(&FOLDERS[0]));
        self.account_folders.replace(None);
        self.render_folders();
    }

    /// The mailbox icons, each with its unread count as a badge.
    /// `unreads` holds each account's unread count in its inbox, as
    /// `messages.unifiedRecent` reports it.
    pub(super) fn render_mailboxes(&self, unreads: &Value) {
        self.unreads.replace(unreads.clone());
        let unreads = &self.marked_unreads();
        let focused = self
            .mailboxes
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .map(|row| row.index());
        let unread_in = |account: Option<&str>| -> u64 {
            match account {
                Some(id) => unreads[id].as_u64().unwrap_or(0),
                None => unreads
                    .as_object()
                    .map(|all| all.values().filter_map(Value::as_u64).sum())
                    .unwrap_or(0),
            }
        };
        self.tray.set_unread(unread_in(None));
        self.mailboxes.remove_all();
        let inbox_icon = gtk::Image::from_icon_name("mail-unread-symbolic");
        inbox_icon.set_pixel_size(20);
        // What Preferences leaves out of the strip keeps its place, unseen, so
        // a row's index says what it opens either way.
        let unified = mailbox_row(
            &inbox_icon,
            t("kanban.columns.unifiedInbox"),
            unread_in(None),
            "mail",
        );
        unified.set_visible(self.prefs.unified());
        self.mailboxes.append(&unified);
        let badge = |unread: u64| if self.prefs.badges() { unread } else { 0 };
        let chats_icon = gtk::Image::from_icon_name("chat-message-new-symbolic");
        chats_icon.set_pixel_size(20);
        let chats = mailbox_row(
            &chats_icon,
            t("chats.title"),
            badge(self.chats.unread()),
            "mail",
        );
        chats.set_visible(self.prefs.all_chats() && self.offers_all_chats());
        self.mailboxes.append(&chats);
        for view in self.prefs.views() {
            let counted = self.board.unreads.borrow();
            let id = str_of(&view, "id");
            let chats = Window::news_among(&self.chats_of(&self.view_chats(&id)));
            let mail = if views::lists_people(&view) {
                self.people.unread(&id)
            } else {
                counted.get(&id).copied().unwrap_or(0)
            };
            let unread = mail + chats;
            let row = mailbox_row(
                &self.view_tile(&view),
                &str_of(&view, "name"),
                unread,
                "views",
            );
            self.mailboxes.append(&row);
        }
        for board in self.board.boards.borrow().iter() {
            let icon: gtk::Widget = match self.board_picture(board) {
                Some(picture) => {
                    let avatar = crate::avatar::new(frame::TILE, None, false);
                    avatar.set_custom_image(Some(&picture));
                    avatar.upcast()
                }
                None => {
                    let icon = gtk::Image::from_icon_name("meron-board-symbolic");
                    icon.set_pixel_size(20);
                    icon.upcast()
                }
            };
            let counted = self.board.unreads.borrow();
            let unread = counted.get(&str_of(board, "id")).copied().unwrap_or(0)
                + self.board_chat_news(board);
            self.mailboxes.append(&mailbox_row(
                &icon,
                &str_of(board, "name"),
                unread,
                "boards",
            ));
        }
        for item in self.rail_accounts() {
            let (avatar, name, unread, account) = match &item {
                views::Rail::Account(account) => (
                    self.account_avatar(account, frame::TILE),
                    crate::account_name(account),
                    unread_in(Some(&str_of(account, "id"))),
                    account,
                ),
                views::Rail::Chat(account) => {
                    let name = str_of(account, "name");
                    let service = str_of(account, "service");
                    (
                        self.chat_avatar(&name, &str_of(account, "avatar"), frame::TILE),
                        format!("{name} · {}", chats::service_name(&service)),
                        account["unread"].as_u64().unwrap_or_default(),
                        account,
                    )
                }
                _ => continue,
            };
            let service = matches!(item, views::Rail::Chat(_)).then(|| str_of(account, "service"));
            let away = frame::Away::of(account);
            let row = account_row(&avatar, &name, badge(unread), service.as_deref(), away);
            row.set_visible(!self.prefs.hides(&str_of(account, "id")));
            self.mailboxes.append(&row);
        }
        self.show_rail_keys();
        self.select_shown_mailbox();
        if let Some(row) = focused.and_then(|index| self.mailboxes.row_at_index(index)) {
            row.grab_focus();
        }
    }

    /// Draw the strip again with the counts it has.
    pub(super) fn redraw_strip(&self) {
        let unreads = self.unreads.borrow().clone();
        self.render_mailboxes(&unreads);
    }

    /// The strip shows which of mail, the board and the calendar is open:
    /// one row, or the calendar button, never both.
    pub(super) fn sync_rail(&self) {
        let calendar = self.on_calendar();
        self.calendar_button.set_active(calendar);
        if calendar {
            self.keep_place();
            self.mailboxes.unselect_all();
        } else {
            self.select_shown_mailbox();
        }
    }

    pub(super) fn badge_seq(&self) -> u64 {
        let seq = self.badges_started.get() + 1;
        self.badges_started.set(seq);
        seq
    }

    /// Show counts asked for as `seq`, at `since`, unless later ones are
    /// already shown.
    pub(super) fn show_badges(self: &Rc<Self>, seq: u64, since: u64, unreads: &Value) {
        if seq > self.badges_shown.get() {
            self.badges_shown.set(seq);
            self.unreads_at.set(since);
            self.render_mailboxes(unreads);
            self.count_boards();
            // Read here, or on another device.
            self.withdraw(self.told.take_read(unreads));
        }
    }

    /// The unread mail the strip shows, with what is being marked.
    pub(super) fn marked_unreads(&self) -> Value {
        let mut unreads = self.unreads.borrow().clone();
        let (marks, since) = (&self.board.marks, self.unreads_at.get());
        let accounts = self.accounts.borrow();
        for (account, unread) in unreads.as_object_mut().into_iter().flatten() {
            let inbox = json!({
                "account_id": account,
                "folder_id": "INBOX",
                "folder_role": "inbox",
            });
            let stored = unread.as_u64().unwrap_or(0);
            *unread = json!(marks.count(&inbox, stored, since, &accounts));
        }
        unreads
    }

    /// Recount the unread mail in the inboxes for the rail's badges.
    pub(super) fn load_badges(self: Rc<Self>) {
        let seq = self.badge_seq();
        let since = self.board.marks.now();
        glib::spawn_future_local(async move {
            let params = json!({
                "limit": 50,
                "refresh": false,
                "query": "",
                "folder_role": FOLDERS[0].role,
                "scope": "folder",
            });
            if let Ok(result) = self.core.call("messages.unifiedRecent", params).await {
                self.show_badges(seq, since, &result["folder_unreads"]);
            }
        });
    }
}

/// A mailbox in the icon strip: just its icon, the name as tooltip, and the
/// unread count as a badge on the corner. A line parts it from those of
/// another `group`.
fn mailbox_row(
    icon: &impl IsA<gtk::Widget>,
    title: &str,
    unread: u64,
    group: &str,
) -> gtk::ListBoxRow {
    tile_row(&frame::tile(icon), title, unread, group)
}

/// The same for an account, marked with its chat service, if it is of one,
/// and when nothing comes from it.
fn account_row(
    avatar: &adw::Avatar,
    title: &str,
    unread: u64,
    service: Option<&str>,
    away: Option<frame::Away>,
) -> gtk::ListBoxRow {
    let tile = frame::tile(avatar);
    if let Some(service) = service {
        frame::mark_service(&tile, accounts::service_icon(service));
    }
    if let Some(away) = away {
        away.mark(&tile, service.is_some());
    }
    let row = tile_row(&tile, title, unread, "accounts");
    if let Some(away) = away {
        let tooltip = row.tooltip_text().unwrap_or_default();
        row.set_tooltip_text(Some(&format!("{tooltip} — {}", away.says())));
    }
    row
}

fn tile_row(tile: &gtk::Overlay, title: &str, unread: u64, group: &str) -> gtk::ListBoxRow {
    if unread > 0 {
        let badge = frame::badge();
        badge.set_label(&if unread > 99 {
            "99+".to_string()
        } else {
            unread.to_string()
        });
        tile.add_overlay(&badge);
    }
    gtk::ListBoxRow::builder()
        .name(group)
        .child(&frame::rail_item(tile))
        .tooltip_text(title)
        .build()
}
