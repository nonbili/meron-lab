//! The window's actions, the buttons and main menu that offer them, and the About
//! dialog.

use super::i18n::t;
use super::{ICON_NAME, Window, compose, contacts, menus, str_of, updates};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

thread_local!(static TOOLS: RefCell<Vec<(&'static str, glib::WeakRef<gtk::ToggleButton>)>> =
    const { RefCell::new(Vec::new()) });

impl Window {
    /// A window action without a target.
    pub(super) fn action(self: &Rc<Self>, name: &str, run: impl Fn(&Rc<Self>) + 'static) {
        let action = gio::SimpleAction::new(name, None);
        let w = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(w) = w.upgrade() {
                run(&w);
            }
        });
        self.window.add_action(&action);
    }

    /// The window's actions: the side panel, the full calendar, and what the
    /// main menu offers.
    pub(super) fn add_actions(self: &Rc<Self>) {
        let w = self.clone();
        self.panel_action.connect_activate(move |_, target| {
            let Some(wanted) = target.and_then(|target| target.get::<String>()) else {
                return;
            };
            // A button shows its panel, or hides it when it is already shown.
            let next = if w.panel() == wanted {
                String::new()
            } else {
                wanted
            };
            w.set_panel(&next);
        });
        self.window.add_action(&self.panel_action);
        self.keep_panel();
        self.wire_task_lists();
        self.action("add-feed", |w| w.add_feed());
        self.action("new-board", |w| w.new_board());
        self.wire_list_filter();
        self.action("new-view", |w| w.new_view());
        self.action("open-eml", |w| w.pick_eml());

        let w = self.clone();
        let full = gio::SimpleAction::new("calendar-full", None);
        full.connect_activate(move |_, _| w.open_full_calendar());
        self.window.add_action(&full);

        let w = self.clone();
        let back = gio::SimpleAction::new("calendar-panel", None);
        back.connect_activate(move |_, _| w.set_panel("calendar"));
        self.window.add_action(&back);

        let w = self.clone();
        let new_event = gio::SimpleAction::new("new-event", None);
        new_event.connect_activate(move |_, _| w.new_event(None));
        self.window.add_action(&new_event);

        let w = self.clone();
        let new_contact = gio::SimpleAction::new("new-contact", None);
        new_contact.connect_activate(move |_, _| {
            w.edit_contact(None, contacts::Start::default(), Rc::new(|| {}));
        });
        new_contact.set_enabled(self.core.offers("carddav.createContact"));
        self.window.add_action(&new_contact);

        let w = self.clone();
        let books = gio::SimpleAction::new("address-books", None);
        books.connect_activate(move |_, _| w.preferences_on("contacts"));
        self.window.add_action(&books);

        let w = self.clone();
        let add_account = gio::SimpleAction::new("add-account", None);
        add_account.connect_activate(move |_, _| w.clone().add_account());
        self.window.add_action(&add_account);

        // A new message, from the Compose button or Ctrl+N anywhere.
        let w = self.clone();
        let compose = gio::SimpleAction::new("compose", None);
        compose.connect_activate(move |_, _| {
            w.compose(compose::Draft::default());
        });
        self.window.add_action(&compose);

        // The reading pane's tabs from the keyboard: Ctrl+W closes the one
        // shown, Ctrl+Tab and Ctrl+Shift+Tab go round them.
        let w = self.clone();
        let close = gio::SimpleAction::new("close-tab", None);
        close.connect_activate(move |_, _| {
            if let Some(page) = w.tabs.selected_page().filter(|_| w.reader_shown()) {
                w.tabs.close_page(&page);
            }
        });
        self.window.add_action(&close);
        for (name, step) in [("next-tab", 1), ("previous-tab", -1)] {
            let w = self.clone();
            let switch = gio::SimpleAction::new(name, None);
            switch.connect_activate(move |_, _| w.step_tab(step));
            self.window.add_action(&switch);
        }
        if let Some(app) = self.window.application() {
            app.set_accels_for_action("win.next-tab", &["<Control>Tab", "<Control>Page_Down"]);
            app.set_accels_for_action(
                "win.previous-tab",
                &[
                    "<Control><Shift>Tab",
                    "<Control><Shift>ISO_Left_Tab",
                    "<Control>Page_Up",
                ],
            );
        }

        let w = self.clone();
        let sync = gio::SimpleAction::new("sync", None);
        sync.connect_activate(move |_, _| w.sync_now());
        self.window.add_action(&sync);

        // The session is ending: what is written gets a few seconds to be
        // saved, and the window goes either way (see window_state::track).
        let w = self.clone();
        let end = gio::SimpleAction::new("end-session", None);
        end.connect_activate(move |_, _| {
            if w.leaving.replace(true) {
                w.end_beside();
                w.window.destroy();
                return;
            }
            let w = w.clone();
            glib::spawn_future_local(async move {
                let limit = std::time::Duration::from_secs(5);
                let _ = glib::future_with_timeout(limit, w.save_everything()).await;
                w.core.unsent.hold();
                w.end_beside();
                w.window.destroy();
            });
        });
        self.window.add_action(&end);

        let w = self.clone();
        let preferences = gio::SimpleAction::new("preferences", None);
        preferences.connect_activate(move |_, _| w.preferences_on(""));
        self.window.add_action(&preferences);

        self.action("servers", |w| w.preferences_on("servers"));
        self.action("quit", |w| w.quit());
        self.action("whats-new", |w| w.whats_new());
        self.action("shortcuts", |w| w.show_shortcuts());
        self.action("palette", |w| w.open_palette());
        self.wire_hotkeys();

        let w = self.clone();
        let about = gio::SimpleAction::new("about", None);
        about.connect_activate(move |_, _| {
            let about = about_dialog();
            if w.updates.shown() {
                about.add_link(t("updates.checkForUpdates"), updates::UPDATES_LINK);
            }
            let there = w.clone();
            about.connect_activate_link(move |about, uri| {
                let ours = uri == updates::UPDATES_LINK;
                if ours {
                    about.close();
                    there.show_updates();
                }
                ours
            });
            about.present(Some(&w.window));
        });
        self.window.add_action(&about);

        // A panel closed by other means (a click beside it while it slides
        // over the rest) leaves its button unpressed too.
        let w = self.clone();
        self.side.connect_show_sidebar_notify(move |side| {
            if !side.shows_sidebar() && !w.panel().is_empty() {
                w.panel_action.set_state(&"".to_variant());
            }
        });
    }
}

/// Show the header buttons of a side panel, or not.
pub fn offer_tool(panel: &str, offered: bool) {
    TOOLS.with_borrow_mut(|tools| {
        tools.retain(|(_, button)| button.upgrade().is_some());
        for (_, button) in tools.iter().filter(|(of, _)| *of == panel) {
            if let Some(button) = button.upgrade() {
                button.set_visible(offered);
            }
        }
    });
}

/// The side panels, each with its icon and title.
fn panel_names() -> [(&'static str, &'static str, &'static str); 3] {
    [
        ("system-users-symbolic", t("contacts.title"), "contacts"),
        (
            "x-office-calendar-symbolic",
            t("calendar.title"),
            "calendar",
        ),
        ("checkbox-checked-symbolic", t("tasks.title"), "tasks"),
    ]
}

/// Whether a panel's button is offered, but not shown for want of room.
fn lacks_room(panel: &str) -> bool {
    TOOLS.with_borrow(|tools| {
        tools
            .iter()
            .filter(|(of, _)| *of == panel)
            .filter_map(|(_, button)| button.upgrade())
            .any(|button| button.get_visible() && !button.is_visible())
    })
}

/// The buttons at the top right, as in Meron: Contacts, the calendar and
/// Tasks each show or hide the side panel, then the main menu.
pub(super) fn tools() -> gtk::Box {
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.set_valign(gtk::Align::Center);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.append(&buttons);
    for (icon, tooltip, panel) in panel_names() {
        let button = gtk::ToggleButton::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .build();
        button.add_css_class("flat");
        button.set_action_name(Some("win.panel"));
        button.set_action_target_value(Some(&panel.to_variant()));
        TOOLS.with_borrow_mut(|tools| tools.push((panel, button.downgrade())));
        buttons.append(&button);
    }
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text(t("common.more"))
        .primary(true)
        .build();
    menu_button.add_css_class("flat");
    // Made as it opens, with what has room in the header then.
    menu_button.set_create_popup_func(|button| {
        if let Some(window) = button.root().and_downcast::<gtk::ApplicationWindow>() {
            button.set_menu_model(Some(&main_menu(&window)));
        }
    });
    tools.append(&menu_button);
    tools
}

/// What Meron's other apps are packaged as.
fn packaged() -> Value {
    let info: Value = serde_json::from_str(include_str!(concat!(
        env!("MERON_DIR"),
        "/desktop/wails.json"
    )))
    .expect("wails.json is valid JSON");
    info["info"].clone()
}

pub(super) fn app_version() -> String {
    str_of(&packaged(), "productVersion")
}

/// The About dialog, filled from the same metadata as Meron's other apps:
/// the AppStream file the Linux packages ship (name, developer, version,
/// license, links and the release's notes), the tagline in
/// desktop/wails.json, and the source and donation links the core keeps for
/// every app, labeled as in the English translation.
fn about_dialog() -> adw::AboutDialog {
    let info = packaged();
    let about = adw::AboutDialog::from_appdata(
        "/jp/nonbili/meron/metainfo.xml",
        info["productVersion"].as_str(),
    );
    // Not the name in the metadata, which is the desktop app's.
    about.set_application_icon(ICON_NAME);
    // This app's own version, and the Meron it was built with, whose release
    // notes are shown.
    about.set_version(&format!(
        "{} (Meron {})",
        env!("CARGO_PKG_VERSION"),
        app_version()
    ));
    about.set_comments("Messages that spark joy");
    let constants: Value = serde_json::from_str(include_str!(concat!(
        env!("MERON_DIR"),
        "/meron-core/src/app/constants.json"
    )))
    .expect("constants.json is valid JSON");
    about.add_link(t("about.sourceCode"), &str_of(&constants, "source_url"));
    for link in constants["donate"].as_array().into_iter().flatten() {
        let id = str_of(link, "id");
        let label = match id.as_str() {
            "githubSponsors" => t("about.githubSponsors"),
            "liberapay" => t("about.liberapay"),
            "paypal" => t("about.paypal"),
            "stripe" => t("about.stripe"),
            other => other,
        };
        about.add_link(
            &format!("{} ({label})", t("about.donate")),
            &str_of(link, "url"),
        );
    }
    about
}

/// Something the main menu offers: its icon, what it says, and the window's
/// action it does, with what that is given.
type Entry = (
    &'static str,
    &'static str,
    &'static str,
    Option<glib::Variant>,
);

/// What the main menu offers, in groups. Contacts, the calendar and Tasks
/// come first where their buttons have no room; then what Meron's menu
/// offers; then the app's settings, its shortcuts and about it; then Quit.
fn main_entries(window: &gtk::ApplicationWindow) -> Vec<Vec<Entry>> {
    let panels: Vec<Entry> = panel_names()
        .into_iter()
        .filter(|(_, _, panel)| lacks_room(panel))
        .map(|(icon, title, panel)| (icon, title, "win.panel", Some(panel.to_variant())))
        .collect();
    let main = vec![
        (
            "system-search-symbolic",
            t("palette.label"),
            "win.palette",
            None,
        ),
        (
            "document-open-symbolic",
            t("eml.open"),
            "win.open-eml",
            None,
        ),
        (
            "list-add-symbolic",
            t("accounts.actions.addAccount"),
            "win.add-account",
            None,
        ),
        (
            "meron-smart-folder-symbolic",
            t("views.add"),
            "win.new-view",
            None,
        ),
        (
            "meron-board-symbolic",
            t("kanban.actions.addBoard"),
            "win.new-board",
            None,
        ),
        (
            "view-refresh-symbolic",
            t("threads.actions.syncMailbox"),
            "win.sync",
            None,
        ),
    ];
    let mut own = vec![
        (
            "emblem-system-symbolic",
            t("settings.label"),
            "win.preferences",
            None,
        ),
        // Not in Meron's menu.
        (
            "input-keyboard-symbolic",
            t("shortcuts.title"),
            "win.shortcuts",
            None,
        ),
    ];
    // Left out where the app has no say in its updates (see wire_updates).
    if window.lookup_action("updates").is_some() {
        own.push((
            "software-update-available-symbolic",
            t("updates.checkForUpdates"),
            "win.updates",
            None,
        ));
    }
    own.push(("help-about-symbolic", t("about.title"), "win.about", None));
    let quit = vec![(
        "application-exit-symbolic",
        t("store.newer.quit"),
        "win.quit",
        None,
    )];
    let mut groups = vec![main, own, quit];
    if !panels.is_empty() {
        groups.insert(0, panels);
    }
    groups
}

/// The main menu, as GNOME apps have it: GTK's own, with no icons and the
/// keys beside what they do.
fn main_menu(window: &gtk::ApplicationWindow) -> gio::Menu {
    let menu = gio::Menu::new();
    for group in main_entries(window) {
        let section = gio::Menu::new();
        for (_, text, action, target) in group {
            let item = gio::MenuItem::new(Some(text), None);
            item.set_action_and_target_value(Some(action), target.as_ref());
            section.append_item(&item);
        }
        menu.append_section(None, &section);
    }
    menu
}

/// The same for a right click on the window's frame, with icons, as the
/// other right-click menus have.
pub(super) fn frame_menu(window: &gtk::ApplicationWindow) -> menus::Groups {
    main_entries(window)
        .into_iter()
        .map(|group| {
            group
                .into_iter()
                .map(|(icon, text, action, target)| {
                    menus::Item::act(window, icon, text, action, target)
                })
                .collect()
        })
        .collect()
}
