//! What a right click on the strip's icons offers, as in Meron: the settings
//! of what it opens, marking it read, and taking it off the strip.

use super::boards::ColumnSpec;
use super::chats::is_waiting;
use super::i18n::{Msg, msg, t};
use super::prefs::{ALL_CHATS, CALENDAR_IN_STRIP, UNIFIED};
use super::views::Rail;
use super::{Window, ask, boards, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::rc::Rc;

type Choices = Vec<ask::Choice<'static>>;
/// What a click so far down offers.
type Offer = Rc<dyn Fn(&Rc<Window>, f64) -> Choices>;

impl Window {
    pub fn wire_rail_menus(self: &Rc<Self>) {
        let offer = |on: &gtk::Widget, choices: Offer| {
            let w = Rc::downgrade(self);
            let click = gtk::GestureClick::builder()
                .button(gtk::gdk::BUTTON_SECONDARY)
                .build();
            click.connect_pressed(move |click, _, x, y| {
                let (Some(w), Some(on)) = (w.upgrade(), click.widget()) else {
                    return;
                };
                let choices = choices(&w, y);
                if !choices.is_empty() {
                    click.set_state(gtk::EventSequenceState::Claimed);
                    let menu = ask::popover(choices);
                    // From the pointer on: centered on it, as it would be, it
                    // stands out of the window.
                    menu.set_halign(gtk::Align::Start);
                    w.popup_over(&on, (x, y), &menu);
                }
            });
            on.add_controller(click);
        };
        offer(
            self.mailboxes.upcast_ref(),
            Rc::new(|w, y| {
                let row = w.mailboxes.row_at_y(y as i32);
                let at = row.map(|row| row.index() as usize);
                at.and_then(|at| w.rail().into_iter().nth(at))
                    .map(|item| w.rail_choices(&item))
                    .unwrap_or_default()
            }),
        );
        offer(
            self.calendar_button.upcast_ref(),
            Rc::new(|w, _| {
                vec![
                    (
                        "emblem-system-symbolic",
                        t("calendar.manageCalendars"),
                        w.doing(|w| w.preferences_on("calendars")),
                    ),
                    w.hiding(CALENDAR_IN_STRIP),
                ]
            }),
        );
    }

    /// `run` as what a menu does, which doesn't keep the window.
    fn doing(self: &Rc<Self>, run: impl Fn(&Rc<Window>) + 'static) -> Rc<dyn Fn()> {
        let w = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(w) = w.upgrade() {
                run(&w);
            }
        })
    }

    /// Takes what the setting `key` shows off the strip.
    fn hiding(self: &Rc<Self>, key: &'static str) -> ask::Choice<'static> {
        let hide = self.doing(move |w| {
            let w = w.clone();
            glib::spawn_future_local(async move { w.change_pref(key, json!(false)).await });
        });
        (
            "view-conceal-symbolic",
            t("sidenav.actions.hideFromSideNav"),
            hide,
        )
    }

    fn hiding_account(self: &Rc<Self>, id: &str) -> ask::Choice<'static> {
        let id = id.to_string();
        let hide = self.doing(move |w| {
            glib::spawn_future_local(w.hide_from_strip(&id, true));
        });
        (
            "view-conceal-symbolic",
            t("sidenav.actions.hideFromSideNav"),
            hide,
        )
    }

    fn settings_of(self: &Rc<Self>, page: String) -> Rc<dyn Fn()> {
        self.doing(move |w| w.preferences_on(&page))
    }

    fn rail_choices(self: &Rc<Self>, item: &Rail) -> Choices {
        match item {
            Rail::Unified => self.unified_choices(),
            Rail::Chats => self.all_chats_choices(),
            Rail::View(view) => self.view_choices(&str_of(view, "id")),
            Rail::Board(board) => self.board_choices(board),
            Rail::Account(account) => self.account_choices(account),
            Rail::Chat(account) => self.chat_account_choices(account),
        }
    }

    fn has_unread(&self, account: &str) -> bool {
        self.marked_unreads()[account].as_u64().unwrap_or(0) > 0
    }

    fn unified_choices(self: &Rc<Self>) -> Choices {
        let inboxes: Vec<ColumnSpec> = in_unified(&self.accounts.borrow())
            .into_iter()
            .filter(|id| self.has_unread(id))
            .map(|id| ColumnSpec::new(&id, "inbox"))
            .collect();
        let mut choices = Choices::new();
        if !inboxes.is_empty() {
            let read = self.doing(move |w| w.mark_read(inboxes.clone()));
            choices.push((
                "meron-mail-read-symbolic",
                t("threads.actions.markAllAsRead"),
                read,
            ));
        }
        choices.push(self.hiding(UNIFIED));
        choices
    }

    /// Whether everybody's chats have an icon to show: with several accounts,
    /// or where one has none of its own.
    pub fn offers_all_chats(&self) -> bool {
        let accounts = self.chats.accounts.borrow();
        let hidden = |account: &Value| self.prefs.hides(&str_of(account, "id"));
        accounts.len() > 1 || accounts.iter().any(hidden)
    }

    fn all_chats_choices(self: &Rc<Self>) -> Choices {
        let accounts = self.chats.accounts.borrow().clone();
        let all: Vec<ColumnSpec> = accounts
            .iter()
            .map(|account| ColumnSpec::new(&format!("chat:{}", str_of(account, "id")), "all"))
            .collect();
        let sources: Vec<_> = all.iter().map(|one| one.source()).collect();
        // What the badge leaves out, as of muted chats, is marked too.
        let unread = self.chats_of(&sources).iter().any(|chat| {
            chat["unread"].as_u64().unwrap_or_default() > 0
                && !is_waiting(chat)
                && !self.chats.is_paused(&str_of(chat, "account_id"))
        });
        let mut choices = Choices::new();
        if unread {
            let read = self.doing(move |w| w.mark_read(all.clone()));
            choices.push((
                "meron-mail-read-symbolic",
                t("threads.actions.markAllAsRead"),
                read,
            ));
        }
        if accounts.iter().any(|account| account["can_join"] == true) {
            choices.push((
                "list-add-symbolic",
                t("chats.joinChat"),
                self.doing(|w| w.join_chat()),
            ));
        }
        if let Some(first) = accounts.first() {
            let page = format!("chat:{}", str_of(first, "id"));
            choices.push((
                "emblem-system-symbolic",
                t("chats.accounts"),
                self.settings_of(page),
            ));
        }
        choices.push(self.hiding(ALL_CHATS));
        choices
    }

    fn board_choices(self: &Rc<Self>, board: &Value) -> Choices {
        let id = str_of(board, "id");
        let mut choices = vec![(
            "emblem-system-symbolic",
            t("kanban.board.settings"),
            self.settings_of(format!("board:{id}")),
        )];
        let columns = boards::columns(board);
        if !columns.is_empty() {
            let read = self.doing(move |w| w.mark_read(columns.clone()));
            choices.push((
                "meron-mail-read-symbolic",
                t("kanban.actions.markAllColumnsRead"),
                read,
            ));
        }
        // Its own menu hides the header, and is gone with it.
        if self.is_bare(&id) {
            let of = id.clone();
            choices.push((
                "view-reveal-symbolic",
                t("gnome.board.showHeader"),
                self.doing(move |w| w.set_bare(&of, false)),
            ));
        }
        let delete = self.doing(move |w| {
            let (w, id) = (w.clone(), id.clone());
            glib::spawn_future_local(async move { w.ask_to_delete_board(&w.window, &id).await });
        });
        choices.push(("user-trash-symbolic", t("kanban.board.delete"), delete));
        choices
    }

    fn account_choices(self: &Rc<Self>, account: &Value) -> Choices {
        let id = str_of(account, "id");
        let mut choices = vec![(
            "emblem-system-symbolic",
            t("settings.account.accountSettings"),
            self.settings_of(format!("account:{id}")),
        )];
        // Local folders have nothing to tell of or to check.
        if id != "local" {
            if self.has_unread(&id) {
                let inbox = ColumnSpec::new(&id, "inbox");
                let read = self.doing(move |w| w.mark_read(vec![inbox.clone()]));
                choices.push((
                    "meron-mail-read-symbolic",
                    t("threads.actions.markAllAsRead"),
                    read,
                ));
            }
            for (key, method, (icons, says)) in [
                ("muted", "account.setMuted", MUTING),
                ("paused", "account.setPaused", PAUSING),
            ] {
                if !self.core.offers(method) {
                    continue;
                }
                let on = account[key] == true;
                let params = json!({ "id": id, "enabled": !on });
                let change = self.doing(move |w| {
                    let (w, params) = (w.clone(), params.clone());
                    glib::spawn_future_local(async move {
                        w.set_account(method, params).await;
                        w.reload_quiet();
                    });
                });
                choices.push((icons[usize::from(on)], says[usize::from(on)].t(), change));
            }
        }
        choices.push(self.hiding_account(&id));
        choices
    }

    fn chat_account_choices(self: &Rc<Self>, account: &Value) -> Choices {
        let id = str_of(account, "id");
        let mut choices = vec![(
            "emblem-system-symbolic",
            t("settings.account.accountSettings"),
            self.settings_of(format!("chat:{id}")),
        )];
        for (key, (icons, says)) in [("muted", MUTING), ("paused", PAUSING)] {
            let (id, on) = (id.clone(), account[key] == true);
            let change = self.doing(move |w| {
                let (w, id) = (w.clone(), id.clone());
                glib::spawn_future_local(async move { w.change_chat_account(&id, key, !on).await });
            });
            choices.push((icons[usize::from(on)], says[usize::from(on)].t(), change));
        }
        choices.push(self.hiding_account(&id));
        let leaving = account.clone();
        let leave = self.doing(move |w| w.sign_out_of_chat(&leaving));
        choices.push((
            "application-exit-symbolic",
            t("settings.signOut.title"),
            leave,
        ));
        choices
    }
}

/// What turns these on, and what turns them off again: the icons, and what
/// they say.
type Switch = ([&'static str; 2], [Msg; 2]);
const MUTING: Switch = (
    [
        "notifications-disabled-symbolic",
        "preferences-system-notifications-symbolic",
    ],
    [
        msg("settings.account.muteNotifications"),
        msg("settings.account.unmuteNotifications"),
    ],
);
const PAUSING: Switch = (
    [
        "media-playback-pause-symbolic",
        "media-playback-start-symbolic",
    ],
    [
        msg("settings.account.pauseAccount"),
        msg("settings.account.resumeChecking"),
    ],
);

/// The accounts whose inboxes make up the unified one.
fn in_unified(accounts: &[Value]) -> Vec<String> {
    accounts
        .iter()
        .filter(|account| account["included_in_unified"] != false)
        .map(|account| str_of(account, "id"))
        .filter(|id| id != "local")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unified_inbox_is_of_the_accounts_in_it() {
        let accounts = [
            json!({ "id": "a" }),
            json!({ "id": "b", "included_in_unified": false }),
            json!({ "id": "c", "included_in_unified": true }),
            json!({ "id": "local" }),
        ];
        assert_eq!(in_unified(&accounts), ["a", "c"]);
    }
}
