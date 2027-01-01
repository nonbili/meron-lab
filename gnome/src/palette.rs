//! The command palette, as in Meron: type a few letters of what to do or
//! where to go, and press Enter.

use super::here::{COLORS, color_scheme};
use super::i18n::{t, tf};
use super::{Load, RAIL_MAIL, Window, label, str_of};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A box of buttons with this class offers them in the palette too, while its
/// conversation is the one in front.
pub const OFFERED: &str = "in-palette";

type Act = Rc<dyn Fn(&Rc<Window>)>;

struct Command {
    label: String,
    icon: String,
    /// Words that find it too, not shown.
    words: String,
    keys: String,
    /// It is so now.
    active: bool,
    /// Listed only once something is typed, so the palette opens short.
    typed_for: bool,
    run: Rc<dyn Fn()>,
}

impl Command {
    fn new(label: &str, icon: &str, words: &str, run: impl Fn() + 'static) -> Command {
        Command {
            label: label.to_string(),
            icon: icon.to_string(),
            words: words.to_string(),
            keys: String::new(),
            active: false,
            typed_for: false,
            run: Rc::new(run),
        }
    }

    fn keys(mut self, keys: String) -> Command {
        self.keys = keys;
        self
    }

    fn active(mut self, active: bool) -> Command {
        self.active = active;
        self
    }

    fn typed_for(mut self) -> Command {
        self.typed_for = true;
        self
    }
}

fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Whether the letters of `sought` are in `text` in that order.
fn in_order(text: &str, sought: &str) -> bool {
    let mut letters = text.chars();
    sought.chars().all(|c| letters.any(|other| other == c))
}

/// How well a command fits what is typed, best first, as in Meron. None when
/// it doesn't. From `LOOSE` on, only when nothing fits better.
const LOOSE: u8 = 4;

fn fit(label: &str, words: &str, typed: &str) -> Option<u8> {
    let whole = phrase_fit(label, words, typed);
    let direct = |fit: Option<u8>| fit.is_some_and(|fit| fit < LOOSE);
    // Words in another order, or some in the label and some not shown.
    let mut each = typed.split_whitespace();
    if !direct(whole) && each.all(|word| direct(phrase_fit(label, words, word))) {
        return Some(LOOSE - 1);
    }
    whole
}

fn phrase_fit(label: &str, words: &str, typed: &str) -> Option<u8> {
    let typed = typed.trim().to_lowercase();
    let (label, words) = (label.to_lowercase(), words.to_lowercase());
    if typed.is_empty() || label == typed {
        return Some(0);
    }
    if label.contains(&typed) {
        return Some(1);
    }
    let starts_word = |(at, _): (usize, &str)| {
        let before = words[..at].chars().next_back();
        before.is_none_or(|c| !c.is_alphanumeric())
    };
    if words.match_indices(&typed).any(starts_word) {
        return Some(2);
    }
    let (letters, sought) = (plain(&label), plain(&typed));
    if sought.is_empty() {
        return None;
    }
    if letters.contains(&sought) {
        Some(3)
    } else if words.contains(&typed) {
        Some(LOOSE)
    } else if in_order(&letters, &sought) {
        Some(LOOSE + 1)
    } else {
        None
    }
}

/// The commands to list, by their place in `all`.
fn matching(all: &[Command], typed: &str) -> Vec<usize> {
    if typed.trim().is_empty() {
        return (0..all.len()).filter(|at| !all[*at].typed_for).collect();
    }
    let mut found: Vec<(u8, usize)> = all
        .iter()
        .enumerate()
        .filter_map(|(at, command)| Some((fit(&command.label, &command.words, typed)?, at)))
        .collect();
    if found.iter().any(|(fit, _)| *fit < LOOSE) {
        found.retain(|(fit, _)| *fit < LOOSE);
    }
    found.sort();
    found.into_iter().map(|(_, at)| at).collect()
}

/// A button's words and icon, wherever it has them.
pub fn button_look(button: &gtk::Button) -> Option<(String, String)> {
    if let Some(content) = button.child().and_downcast::<adw::ButtonContent>() {
        return Some((content.label().to_string(), content.icon_name().to_string()));
    }
    let icon = button.icon_name()?.to_string();
    Some((button.tooltip_text()?.to_string(), icon))
}

impl Window {
    pub fn open_palette(self: &Rc<Self>) {
        // Over a question or a form it would leave that unanswered.
        if self.window.visible_dialog().is_some() {
            return;
        }
        let commands = Rc::new(self.commands());
        let search = gtk::SearchEntry::builder()
            .placeholder_text(t("palette.placeholder"))
            .hexpand(true)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["navigation-sidebar"])
            .build();
        let empty = label(t("palette.noMatches"), &["dim-label"]);
        empty.set_xalign(0.5);
        empty.set_margin_top(24);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_margin_top(12);
        search.set_margin_start(12);
        search.set_margin_end(12);
        content.append(&search);
        content.append(&scroll);
        let dialog = adw::Dialog::builder()
            .title(t("palette.label"))
            .content_width(520)
            .content_height(440)
            .child(&content)
            .focus_widget(&search)
            .build();

        let listed: Rc<RefCell<Vec<usize>>> = Rc::default();
        let fill = {
            let (all, listed, list) = (commands.clone(), listed.clone(), list.downgrade());
            Rc::new(move |typed: &str| {
                let Some(list) = list.upgrade() else { return };
                let now = matching(&all, typed);
                list.remove_all();
                for at in &now {
                    list.append(&command_row(&all[*at]));
                }
                list.set_placeholder(Some(&empty));
                listed.replace(now);
                list.select_row(list.row_at_index(0).as_ref());
            })
        };
        fill("");
        let (filling, top) = (fill, scroll.vadjustment());
        // At once, not as typing pauses: Enter right after the last letter would
        // run what fitted the letters before it.
        search.connect_changed(move |search| {
            filling(&search.text());
            top.set_value(0.0);
        });

        let run = {
            let (all, listed, closing) = (commands, listed, dialog.downgrade());
            let done = Cell::new(false);
            Rc::new(move |row: Option<gtk::ListBoxRow>| {
                let at = row.and_then(|row| listed.borrow().get(row.index() as usize).copied());
                let (Some(at), Some(dialog)) = (at, closing.upgrade()) else {
                    return;
                };
                if done.replace(true) {
                    return;
                }
                dialog.close();
                // Once the palette let go of the keyboard: what runs may take
                // it, or open a dialog of its own.
                let run = all[at].run.clone();
                glib::idle_add_local_once(move || run());
            })
        };
        let running = run.clone();
        list.connect_row_activated(move |_, row| running(Some(row.clone())));
        let chosen = list.downgrade();
        search.connect_activate(move |_| {
            run(chosen.upgrade().and_then(|list| list.selected_row()));
        });
        // The arrows move through the list while the keyboard stays in the
        // field.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (moving, within) = (list.downgrade(), scroll.downgrade());
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gdk::Key::Down => 1,
                gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            if let (Some(list), Some(scroll)) = (moving.upgrade(), within.upgrade()) {
                let now = list.selected_row().map_or(0, |row| row.index());
                if let Some(row) = list.row_at_index((now + step).max(0)) {
                    list.select_row(Some(&row));
                    if let Some(place) = row.compute_bounds(&list) {
                        let top = place.y() as f64;
                        scroll
                            .vadjustment()
                            .clamp_page(top, top + place.height() as f64);
                    }
                }
            }
            glib::Propagation::Stop
        });
        search.add_controller(keys);
        let closing = dialog.downgrade();
        search.connect_stop_search(move |_| {
            if let Some(dialog) = closing.upgrade() {
                dialog.close();
            }
        });
        dialog.present(Some(&self.window));
    }

    /// Everything the palette offers now.
    fn commands(self: &Rc<Self>) -> Vec<Command> {
        // A window action by name.
        let action = |label: &str, icon: &str, words: &str, name: &'static str| {
            let w = Rc::downgrade(self);
            Command::new(label, icon, words, move || {
                if let Some(w) = w.upgrade() {
                    let _ = WidgetExt::activate_action(&w.window, name, None);
                }
            })
        };
        let doing = |label: &str, icon: &str, words: &str, run: Act| {
            let w = Rc::downgrade(self);
            Command::new(label, icon, words, move || {
                if let Some(w) = w.upgrade() {
                    run(&w);
                }
            })
        };
        let on_board = self.on_board();
        let on_calendar = self.on_calendar();
        let mut all = self.conversation_commands();
        all.extend([
            action(
                t("composer.actions.newMessage"),
                "document-edit-symbolic",
                "write compose email",
                "win.compose",
            )
            .keys(self.accelerator("compose.new")),
            action(
                t("threads.actions.syncMailbox"),
                "view-refresh-symbolic",
                "refresh fetch check mail",
                "win.sync",
            ),
            doing(
                t("kanban.actions.search"),
                "edit-find-symbolic",
                "find messages",
                Rc::new(|w| {
                    if w.on_board() {
                        w.board.search.grab_focus();
                    } else if w.on_chats() {
                        w.chats.view.focus_search();
                    } else {
                        w.search.grab_focus();
                    }
                }),
            )
            .keys(self.accelerator("search.global")),
            action(
                t("eml.open"),
                "document-open-symbolic",
                "eml email file",
                "win.open-eml",
            ),
            action(
                t("settings.label"),
                "emblem-system-symbolic",
                "preferences config",
                "win.preferences",
            )
            .keys(self.accelerator("settings.open")),
            action(
                t("accounts.actions.addAccount"),
                "list-add-symbolic",
                "new mailbox connect",
                "win.add-account",
            ),
            action(
                t("views.add"),
                "list-add-symbolic",
                "new create view saved search merge folders",
                "win.new-view",
            ),
            action(
                t("kanban.actions.addBoard"),
                "list-add-symbolic",
                "new create kanban columns",
                "win.new-board",
            ),
            action(
                t("contacts.newContact"),
                "avatar-default-symbolic",
                "create person address",
                "win.new-contact",
            ),
            action(
                t("shortcuts.title"),
                "input-keyboard-symbolic",
                "keys help bindings",
                "win.shortcuts",
            )
            .keys(self.accelerator("shortcuts.help")),
        ]);
        if on_board && !on_calendar {
            let filters = [
                (
                    format!("{}: {}", t("filters.label"), t("filters.all")),
                    "meron-inbox-symbolic",
                    "show everything",
                ),
                (
                    format!("{}: {}", t("filters.label"), t("filters.unread")),
                    "mail-unread-symbolic",
                    "",
                ),
                (
                    format!("{}: {}", t("filters.label"), t("filters.starred")),
                    "starred-symbolic",
                    "favorite flag",
                ),
            ];
            let bare = self.is_bare(&self.board.shown.borrow());
            // They are its header's, and hold only while it is there.
            let filters = filters.into_iter().filter(|_| !bare);
            for (at, (label, icon, words)) in filters.enumerate() {
                let shown = self.board.filters[at].is_active();
                all.push(
                    doing(&label, icon, words, Rc::new(move |w| w.filter_board(at))).active(shown),
                );
            }
            all.push(action(
                t("kanban.actions.markAllColumnsRead"),
                "meron-mail-read-symbolic",
                "clear unread board",
                "board.mark-all-read",
            ));
            all.push(action(
                t("kanban.actions.addColumn"),
                "list-add-symbolic",
                "board folder",
                "board.add-column",
            ));
            all.push(if bare {
                action(
                    t("gnome.board.showHeader"),
                    "view-reveal-symbolic",
                    "board toolbar",
                    "board.toggle-header",
                )
            } else {
                action(
                    t("gnome.board.hideHeader"),
                    "view-conceal-symbolic",
                    "board toolbar",
                    "board.toggle-header",
                )
            });
            all.push(action(
                t("kanban.board.settings"),
                "meron-board-symbolic",
                "preferences kanban background picture rename delete",
                "board.settings",
            ));
        }

        // What the strip goes to, in its order.
        let names: Vec<(String, &str, &str)> = {
            let named = |item: crate::views::Rail| match item {
                crate::views::Rail::Unified => (
                    t("kanban.columns.unifiedInbox").to_string(),
                    "mail-unread-symbolic",
                    "all mail accounts",
                ),
                crate::views::Rail::View(view) => (
                    str_of(&view, "name"),
                    crate::views::icon_of(&view),
                    "smart folder",
                ),
                crate::views::Rail::Board(board) => (
                    str_of(&board, "name"),
                    "meron-board-symbolic",
                    "kanban board",
                ),
                crate::views::Rail::Account(account) => (
                    crate::account_name(&account),
                    "avatar-default-symbolic",
                    "account mailbox",
                ),
                crate::views::Rail::Chats => (
                    t("chats.title").to_string(),
                    "chat-message-new-symbolic",
                    "messages all chat accounts",
                ),
                crate::views::Rail::Chat(account) => (
                    format!(
                        "{} ({})",
                        str_of(&account, "name"),
                        crate::chats::service_name(&str_of(&account, "service"))
                    ),
                    "chat-message-new-symbolic",
                    "chats account",
                ),
            };
            self.rail().into_iter().map(named).collect()
        };
        let shown = self.mailboxes.selected_row().map(|row| row.index());
        let has_chats = !self.chats.accounts.borrow().is_empty();
        for (at, (name, icon, words)) in names.into_iter().enumerate() {
            // The one for all chats is there without any, unseen.
            if at == 1 && !has_chats {
                continue;
            }
            let at = at as i32 + RAIL_MAIL;
            all.push(
                doing(
                    &tf("palette.goTo", &[("name", &name)]),
                    icon,
                    words,
                    Rc::new(move |w| {
                        if let Some(row) = w.mailboxes.row_at_index(at) {
                            w.mailboxes.select_row(Some(&row));
                            row.emit_activate();
                        }
                    }),
                )
                .active(shown == Some(at)),
            );
        }
        let accounts = self.chats.accounts.borrow();
        if accounts.iter().any(|account| account["can_join"] == true) {
            all.push(doing(
                t("chats.joinChat"),
                "chat-message-new-symbolic",
                "write join group message",
                Rc::new(|w| w.join_chat()),
            ));
        }
        drop(accounts);
        if self.prefs.calendar() {
            all.push(action(
                t("calendar.newEvent"),
                "x-office-calendar-symbolic",
                "create calendar appointment meeting",
                "win.new-event",
            ));
            all.push(
                action(
                    &tf("palette.goTo", &[("name", &t("calendar.title"))]),
                    "x-office-calendar-symbolic",
                    "events month",
                    "win.calendar-full",
                )
                .active(on_calendar),
            );
        }

        // The folders of the mailbox shown.
        if !on_board && !on_calendar {
            let now = self.folder.borrow().clone();
            for row in self.folder_rows.borrow().iter() {
                let Some(shown) = row.shown.clone() else {
                    continue;
                };
                let (label, icon) = (
                    format!("{}: {}", t("rules.field.folder"), shown.label()),
                    shown.icon(),
                );
                let active = shown == now;
                all.push(
                    doing(
                        &label,
                        icon,
                        "open mailbox",
                        Rc::new(move |w| {
                            w.folder.replace(shown.clone());
                            w.clone().load_threads(Load::Show);
                            w.clone().load_threads(Load::Fetch);
                        }),
                    )
                    .active(active),
                );
            }
        }

        let chosen = self.here.get(COLORS);
        for (scheme, name, icon) in [
            ("system", t("settings.language.system"), "computer-symbolic"),
            ("light", t("theme.light"), "weather-clear-symbolic"),
            ("dark", t("theme.dark"), "weather-clear-night-symbolic"),
        ] {
            let active = chosen == scheme || (scheme == "system" && chosen.is_null());
            all.push(
                doing(
                    &format!("{}: {name}", t("settings.pages.appearance")),
                    icon,
                    "theme mode colors",
                    Rc::new(move |w| {
                        let scheme = json!(scheme);
                        adw::StyleManager::default().set_color_scheme(color_scheme(&scheme));
                        w.keep_here(COLORS, scheme);
                    }),
                )
                .active(active),
            );
        }

        for (page, name, words) in [
            ("general", t("settings.sections.general"), ""),
            ("messages", t("settings.sections.messages"), ""),
            ("composer", t("settings.sections.composer"), ""),
            ("rules", t("rules.title"), "filters automatic move tag"),
            (
                "calendars",
                t("settings.calendars.nav"),
                "caldav google events reminders",
            ),
            ("contacts", t("contacts.title"), ""),
            ("encryption", t("crypto.account.title"), ""),
            ("web", t("gnome.web.pages"), "browser"),
            ("sync", t("sync.title"), "devices join code"),
            (
                "servers",
                t("profiles.title"),
                "meron server switch sign in profiles",
            ),
            ("mcp", t("mcp.title"), "mcp assistants claude clients"),
        ] {
            // Left out of the settings as well.
            if page == "mcp" && self.server().is_some() {
                continue;
            }
            if page == "contacts" && !self.has_contacts_settings() {
                continue;
            }
            let needs = match page {
                "encryption" => "pgp.account.state",
                "sync" => "sync.status",
                _ => "app.prefsGet",
            };
            if !self.core.offers(needs) {
                continue;
            }
            all.push(
                doing(
                    &format!("{}: {name}", t("settings.label")),
                    "emblem-system-symbolic",
                    &format!("settings preferences {words}"),
                    Rc::new(move |w| w.preferences_on(page)),
                )
                .typed_for(),
            );
        }
        // Single settings, each opening Settings at its row. The pages of one
        // are above.
        for (page, page_title, title, words) in self.settings_index() {
            if title == page_title {
                continue;
            }
            let label = match page {
                "general" | "messages" | "composer" => format!("{}: {title}", t("settings.label")),
                _ => format!("{}: {page_title} › {title}", t("settings.label")),
            };
            all.push(
                doing(
                    &label,
                    "emblem-system-symbolic",
                    words,
                    Rc::new(move |w| w.preferences_at(page, title)),
                )
                .typed_for(),
            );
        }
        all.push(
            action(
                t("changelog.title"),
                "help-about-symbolic",
                "changes release",
                "win.whats-new",
            )
            .typed_for(),
        );
        if self.updates.shown() {
            all.push(
                action(
                    t("updates.checkForUpdates"),
                    "software-update-available-symbolic",
                    "upgrade new version release",
                    "win.updates",
                )
                .typed_for(),
            );
        }
        all.push(
            action(
                t("about.title"),
                "help-about-symbolic",
                "version",
                "win.about",
            )
            .typed_for(),
        );
        all.push(
            action(
                t("store.newer.quit"),
                "application-exit-symbolic",
                "exit close",
                "win.quit",
            )
            .keys(self.accelerator("app.quit"))
            .typed_for(),
        );
        all
    }

    /// What the conversation in front offers, by the buttons it shows.
    fn conversation_commands(self: &Rc<Self>) -> Vec<Command> {
        let Some(page) = self.tabs.selected_page().filter(|_| self.reader_shown()) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut look = vec![page.child()];
        while let Some(widget) = look.pop() {
            let offers = widget.has_css_class(OFFERED);
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                if offers
                    && let Some(button) = next.downcast_ref::<gtk::Button>()
                    && button.is_sensitive()
                    && let Some((label, icon)) = button_look(button)
                {
                    let button = button.downgrade();
                    let words = "conversation message thread";
                    found.push(Command::new(&label, &icon, words, move || {
                        if let Some(button) = button.upgrade() {
                            button.emit_clicked();
                        }
                    }));
                } else {
                    look.push(next);
                }
            }
        }
        let close = Rc::downgrade(self);
        found.push(
            Command::new(
                t("chat.closeTab"),
                "window-close-symbolic",
                "conversation",
                move || {
                    if let Some(w) = close.upgrade() {
                        let _ = WidgetExt::activate_action(&w.window, "win.close-tab", None);
                    }
                },
            )
            .keys(self.accelerator("tab.close")),
        );
        found
    }
}

fn command_row(command: &Command) -> gtk::ListBoxRow {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    line.append(&gtk::Image::from_icon_name(&command.icon));
    let text = label(&command.label, &[]);
    text.set_hexpand(true);
    line.append(&text);
    if command.active {
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        mark.set_tooltip_text(Some(t("chat.current")));
        line.append(&mark);
    }
    if let Some((key, held)) =
        gtk::accelerator_parse(&command.keys).filter(|_| !command.keys.is_empty())
    {
        let keys = gtk::accelerator_get_label(key, held);
        line.append(&label(&keys, &["dim-label", "caption"]));
    }
    gtk::ListBoxRow::builder().child(&line).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<Command> {
        let command = |label: &str, words: &str| Command::new(label, "", words, || {});
        vec![
            command("New Message", "write compose"),
            command("Go to Alice", "account"),
            command("Settings: Sync", "settings devices").typed_for(),
            command("Sync Mailbox", "refresh"),
        ]
    }

    fn found(typed: &str) -> Vec<usize> {
        matching(&commands(), typed)
    }

    #[test]
    fn opens_short() {
        assert_eq!(found(" "), [0, 1, 3]);
    }

    #[test]
    fn finds_by_label_and_words() {
        assert_eq!(found("sync"), [2, 3]);
        assert_eq!(found("COMPOSE"), [0]);
        assert_eq!(found("goto"), [1]);
        assert_eq!(found("zzz"), [0; 0]);
        assert_eq!(found("…"), [0; 0]);
    }

    #[test]
    fn finds_words_in_any_order() {
        assert_eq!(found("compose new"), [0]);
        assert_eq!(found("compose alice"), [0; 0]);
    }

    #[test]
    fn letters_in_order_find_only_when_nothing_else_does() {
        assert_eq!(found("nmsg"), [0]);
        // "fresh" is within a word of the last one's.
        assert_eq!(found("fresh"), [3]);
    }
}
