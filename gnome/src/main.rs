//! Meron as a native GNOME app: GTK 4 and libadwaita,
//! driving the same meron-core the desktop app uses.
//!
//! Laid out like Meron: a strip of mailbox icons, the threads, and the reading
//! pane with tabs (the current conversation, others opened on their own, and
//! messages being written). Dressed the way Meron makes mail feel easy: a big
//! search bar, a Compose button you can't miss, lively rows with colorful
//! avatars, and the conversation as cards you read in place. Every widget is a
//! stock GTK or libadwaita one; a little CSS only adjusts spacing and tints.

mod account_look;
mod account_settings;
mod accounts;
mod add_account;
mod add_account_forms;
mod addressed;
mod app_settings;
mod arrival;
mod ask;
mod assistants;
mod at_start;
mod attachments;
mod avatar;
mod backup;
mod board;
mod board_column;
mod board_drag;
mod board_search;
mod boards;
mod browser_sign_in;
mod bulk_tags;
mod calendar_accounts;
mod calendar_connection;
mod calendar_subscribe;
mod calendars;
mod chat_bubble;
mod chat_compose;
mod chat_dialogs;
mod chat_files;
mod chat_list;
mod chat_media;
mod chat_pane;
mod chat_search;
mod chat_sources;
mod chat_text;
mod chats;
mod chips;
mod column_fold;
mod compose;
mod compose_defaults;
mod connection;
mod contact_accounts;
mod contacts;
mod conversation_header;
mod core;
mod core_events;
mod dav;
mod details;
mod drafts;
mod event_details;
mod events;
mod export;
mod feeds;
mod files;
mod fill;
mod floating;
mod fold;
mod folder_actions;
mod folder_lists;
mod folder_switcher;
mod folders;
mod forms;
mod frame;
mod gallery;
mod guests;
mod here;
mod hotkeys;
mod i18n;
mod invites;
mod keyring;
mod keys;
mod launcher;
mod local_folders;
mod lock;
mod logs;
mod mail_actions;
mod mail_web;
mod mailto;
mod marks;
mod mcp;
mod mcp_uploads;
mod menus;
mod meronpan;
mod message_window;
mod month;
mod more;
mod online_accounts;
mod outbox;
mod outgoing;
mod palette;
mod panels;
mod people;
mod person_pane;
mod pictures;
mod place;
mod prefs;
mod quick_reply;
mod rail;
mod rail_drag;
mod rail_menus;
mod rail_order;
mod reactions;
mod readable;
mod reader;
mod reader_tabs;
mod recipients;
mod reconnect;
mod recorder;
mod recovery;
mod refresh;
mod region;
mod reminders;
mod remote;
mod repeat;
mod reschedule;
mod rich;
mod rules;
mod seals;
mod search;
mod server;
mod server_calls;
mod server_profiles;
mod server_settings;
mod settings;
mod shortcuts;
mod side;
mod sideways;
mod sign_in;
mod signature;
mod stack;
mod startup;
mod stickers;
mod style;
mod switch_folder;
mod sync;
mod sync_setup;
mod tabs;
mod task_button;
mod task_editor;
mod task_lists;
mod task_notice;
mod thread_list;
mod thread_search;
mod translation;
mod tray;
mod triage;
mod trouble;
mod unsent;
mod update_install;
mod updates;
mod views;
mod wake;
mod web_columns;
mod web_fullscreen;
mod web_page;
mod web_profiles;
mod web_settings;
mod web_window;
mod week;
mod whats_new;
mod when;
mod window_actions;
mod window_state;

use adw::prelude::*;
use arrival::Alert;
use core::{Core, Profile};
use folder_switcher::{FOLDER_FILTER_FROM, FOLDERS, Folder, FolderRow, Shown, unified_title};
use gtk::{gio, glib};
use i18n::{because, date, t, tf};
use rail::RAIL_MAIL;
use reader_tabs::Target;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use thread_list::{Card, Load, is_feed_thread, list_filter_button, on_double_click, thread_name};
use webkit::prelude::*;
use window_actions::{app_version, frame_menu, offer_tool, tools};
use window_state::WindowState;

/// Development builds get an ID and a profile of their own, as in the desktop
/// app, so they run next to the installed app without touching real mail.
const APP_ID: &str = if cfg!(debug_assertions) {
    "jp.nonbili.meron.gnome.Devel"
} else {
    "jp.nonbili.meron.gnome"
};
const PROFILE: &str = if cfg!(debug_assertions) {
    "meron-dev"
} else {
    "meron"
};
/// The app's name where people see it: in notifications, and to the other
/// Meron apps waiting for the accounts.
pub const APP_NAME: &str = "Meron GNOME";
/// Meron's app icon, bundled, and installed into the icon theme with the app:
/// under the app's ID, the only names Flatpak lets the shell see.
const ICON_NAME: &str = "jp.nonbili.meron.gnome";

/// The widest a feed's cards get, for comfortable reading.
const READABLE_WIDTH: i32 = 820;
/// The search field's width at most, centered in the header bar: 36rem, as in
/// Meron.
const SEARCH_WIDTH: i32 = 576;

fn main() -> glib::ExitCode {
    gio::resources_register_include!("meron.gresource").expect("bundled resources register");
    gio::resources_register_include!("wallpapers.gresource").expect("bundled resources register");
    // GNOME Shell takes GTK's own notifications only from apps it finds a
    // desktop entry for; run from a build, there is none, so go through the
    // freedesktop service, which needs no entry.
    if std::env::var_os("GNOTIFICATION_BACKEND").is_none() && !has_desktop_entry() {
        // SAFETY: still single-threaded; nothing else reads the environment yet.
        unsafe { std::env::set_var("GNOTIFICATION_BACKEND", "freedesktop") };
    }
    glib::set_application_name(APP_NAME);
    let profile = || Profile::named(&std::env::var("MERON_PROFILE").unwrap_or(PROFILE.into()));
    i18n::start(&profile().language);
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| {
        i18n::lay_out();
        style::load();
        launcher::install();
    });
    // The app's one window, and what it was asked to open before it could.
    let main: Rc<RefCell<std::rc::Weak<Window>>> = Rc::default();
    let start = {
        let main = main.clone();
        move |app: &adw::Application| -> Option<Rc<Window>> {
            // Started again: the open window comes forward instead of a
            // second one.
            if let Some(w) = main.borrow().upgrade() {
                w.window.present();
                return Some(w);
            }
            // What a start that failed left.
            app.windows().iter().for_each(|window| window.close());
            let bin = core::binary();
            match Core::start(&bin, profile()) {
                Ok(core) => {
                    let w = Window::build(app, core);
                    main.replace(Rc::downgrade(&w));
                    Some(w)
                }
                Err(err) => {
                    eprintln!("meron-gnome: cannot start {}: {err}", bin.display());
                    startup::cannot_start(app, &bin, &err);
                    None
                }
            }
        }
    };
    let reminded = gio::SimpleAction::new("show-reminder", Some(glib::VariantTy::STRING));
    let (showing, weak) = (start.clone(), app.downgrade());
    reminded.connect_activate(move |_, kind| {
        let kind = kind.and_then(|kind| kind.get::<String>());
        if let (Some(app), Some(kind)) = (weak.upgrade(), kind)
            && let Some(w) = showing(&app)
        {
            w.show_reminder(&kind);
        }
    });
    app.add_action(&reminded);
    let mail = gio::SimpleAction::new(arrival::SHOW_MAIL, Some(glib::VariantTy::STRING));
    let (showing, weak) = (start.clone(), app.downgrade());
    mail.connect_activate(move |_, target| {
        let target = target.and_then(|target| target.get::<String>());
        if let (Some(app), Some(target)) = (weak.upgrade(), target)
            && let Some(w) = showing(&app)
        {
            w.show_notified_mail(&target);
        }
    });
    app.add_action(&mail);
    let chat = gio::SimpleAction::new(chats::SHOW_CHAT, Some(glib::VariantTy::STRING));
    let (showing, weak) = (start.clone(), app.downgrade());
    chat.connect_activate(move |_, target| {
        let target = target.and_then(|target| target.get::<String>());
        if let (Some(app), Some(target)) = (weak.upgrade(), target)
            && let Some(w) = showing(&app)
        {
            w.show_notified_chat(&target);
        }
    });
    app.add_action(&chat);
    let page = gio::SimpleAction::new(web_page::SHOW_WEB_COLUMN, Some(glib::VariantTy::STRING));
    let (showing, weak) = (start.clone(), app.downgrade());
    page.connect_activate(move |_, target| {
        let target = target.and_then(|target| target.get::<String>());
        if let (Some(app), Some(target)) = (weak.upgrade(), target)
            && let Some(w) = showing(&app)
        {
            w.show_notified_page(&target);
        }
    });
    app.add_action(&page);
    let opening = start.clone();
    app.connect_activate(move |app| {
        start(app);
    });
    // An .eml file, or a mailto: address, given to the app.
    app.connect_open(move |app, files, _| {
        let Some(w) = opening(app) else { return };
        for file in files {
            w.open_given(file);
        }
    });
    app.run()
}

/// Which threads the middle pane shows.
#[derive(Clone, PartialEq)]
enum Mailbox {
    Unified,
    /// A smart folder, by its id.
    View {
        id: String,
        name: String,
    },
    /// `feeds` for an RSS account, which has no folders.
    Account {
        id: String,
        name: String,
        feeds: bool,
    },
}

struct Window {
    core: Rc<Core>,
    recovery: recovery::Recovery,
    /// The windows open beside this one.
    beside: message_window::Beside,
    outbox: outbox::Outbox,
    /// "All Folders" among the search's options.
    search_everywhere: gtk::ToggleButton,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    accounts: RefCell<Vec<Value>>,
    threads: RefCell<Vec<Value>>,
    /// The signature accounts follow unless they have their own, as HTML.
    app_signature: RefCell<String>,
    /// Told as the accounts are read again, while Preferences shows them.
    accounts_changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Open Settings dialog, if any (for reusing it and routing toasts).
    settings_dialog: RefCell<Option<settings::WeakSettingsDialog>>,
    /// The page Settings was closed on, which it opens on again.
    settings_page: RefCell<String>,
    /// The same for the list of servers.
    servers_changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Shows the calendar accounts anew, while Preferences is open.
    calendar_accounts_changed: RefCell<Option<Rc<dyn Fn()>>>,
    contact_accounts_changed: RefCell<Option<Rc<dyn Fn()>>>,
    pictures: pictures::Pictures,
    key_watches: keys::Watches,
    /// The conversations open, to draw anew as how they are laid out changes.
    layout_watches: keys::Watches,
    /// Their quick replies, to look again at whom one goes to as settings and
    /// accounts change.
    reply_watches: keys::Watches,
    /// The conversations' Tasks buttons, to look again as tasks change.
    task_watches: keys::Watches,
    filing: Rc<task_button::Filing>,
    mail_watches: refresh::Watches,
    syncing: sync::Syncing,
    here: here::Here,
    place: place::Place,
    prefs: prefs::Prefs,
    picks: triage::Picks,
    trouble: trouble::Trouble,
    looks: fill::Looks,
    folder_lists: folder_lists::FolderLists,
    wake: wake::Wake,
    told: arrival::Told,
    reactions: reactions::Reactions,
    stickers: Rc<stickers::Stickers>,
    /// Holds the views; menus of the lists in them open over it.
    under_views: gtk::Box,
    /// The messages whose remote content is shown, until the app is closed.
    revealed: RefCell<std::collections::HashSet<String>>,
    /// The app's proxy, once read, and what mail loads through, by account.
    mail_proxy: RefCell<Option<Value>>,
    /// Whether passwords are kept in a file with its key beside it, for want
    /// of a system keyring.
    key_file: Cell<bool>,
    mail_sessions: RefCell<std::collections::BTreeMap<String, webkit::NetworkSession>>,
    assistants: mcp::Assistants,
    meronpan: meronpan::Meronpan,
    translations: translation::Translations,
    updates: updates::Updates,
    tray: tray::Tray,
    /// Quitting for good, not only closing the window.
    quitting: Cell<bool>,
    /// The core can't work (see startup.rs), so there is nothing to go on with.
    blocked: Cell<bool>,
    /// New mail is encrypted once everyone it goes to has a key.
    locks_when_possible: Cell<bool>,
    /// What is being written, in the editor and in quick replies.
    writings: RefCell<Vec<drafts::Writing>>,
    /// Quick replies that left their box and aren't sent yet.
    replies: outgoing::Replies,
    /// The drafts shown in open conversations, by Message-ID.
    draft_bubbles: RefCell<Vec<(String, glib::WeakRef<gtk::Box>)>>,
    /// The window waits for drafts to be saved before it closes.
    saving: Cell<bool>,
    /// How many messages are on their way out of an editor.
    sends: Cell<u32>,
    /// How many of those didn't go out after all, and are still open.
    sends_kept: Cell<u32>,
    /// They are saved, or the user let them go: the window may close.
    leaving: Cell<bool>,
    /// Whether it goes once what is being moved has left its folder.
    moving_out: Cell<bool>,
    /// How many times a setting was changed (see `set_pref`).
    pref_writes: Cell<u64>,
    mailbox: RefCell<Mailbox>,
    open_thread_id: RefCell<Option<String>>,
    /// Counts the times Esc closed the pane: a conversation still loading
    /// from before stays closed.
    pane_closes: Cell<u64>,
    /// Counts the steps through a list with the arrow keys.
    row_steps: Cell<u64>,
    /// While one of them is held.
    row_stepping: Cell<bool>,

    mailboxes: gtk::ListBox,
    mailbox_title: gtk::Label,
    /// Subscribes to one more feed, in a feed account.
    add_feed: gtk::Button,
    /// Which conversations the list shows, and whether only those with
    /// files; its button shows that something is left out.
    list_filter: Cell<board::Filter>,
    list_attachments: Cell<bool>,
    filter_button: gtk::MenuButton,
    /// Whether a folder is being exported.
    exporting: Cell<bool>,
    /// What of the mailbox is shown, and the switcher's rows: a folder or,
    /// for a path step no folder stands at, a heading.
    folder: RefCell<Shown>,
    folder_list: gtk::ListBox,
    folder_filter: gtk::SearchEntry,
    folder_popover: gtk::Popover,
    /// Only for an account with folders of its own.
    new_folder: gtk::Button,
    /// What can be done with the smart folder shown.
    view_tools: gtk::Box,
    folder_rows: Rc<RefCell<Vec<FolderRow>>>,
    /// The account whose own folders the switcher lists, and them as the
    /// core last gave them: unchanged, the rows aren't drawn again.
    account_folders: RefCell<Option<(String, Vec<Value>)>>,
    /// When they were asked for, as the board's `marks` have the time.
    folders_at: Cell<u64>,
    search: gtk::SearchEntry,
    thread_stack: gtk::Stack,
    thread_list: gtk::ListBox,
    /// What reads the list on at its end, and the mail in it so far, without
    /// the chats shown among it.
    pager: Rc<more::Pager>,
    listed: RefCell<Vec<Value>>,
    /// `listed` without what is being marked.
    stored: RefCell<marks::Stored>,
    thread_empty: adw::StatusPage,
    inner: adw::NavigationSplitView,
    tabs: adw::TabView,
    /// The tab following the selection in a list, while there is one (see
    /// tabs.rs). Its title is in italics (see mark_preview_tab).
    preview: tabs::Preview<adw::TabPage>,
    tab_bar: adw::TabBar,
    /// The tabs, or a placeholder in the mail view when none is open.
    reader_stack: gtk::Stack,
    views: gtk::Stack,
    reader_view: adw::ToolbarView,
    reader_page: adw::NavigationPage,

    /// The mail search with its options, and whether it looks in every
    /// folder rather than the one shown.
    mail_search: search::SearchField,
    search_all: Cell<bool>,
    board: board::Board,
    chats: chats::Chats,
    people: people::People,
    /// The side panel on the right, and what it shows ("" when closed).
    side: adw::OverlaySplitView,
    panels: panels::Panels,
    panel_action: gio::SimpleAction,
    /// The unread mail the strip shows, by account.
    unreads: RefCell<Value>,
    /// When it was asked for, as the board's `marks` have the time.
    unreads_at: Cell<u64>,
    /// The view the full calendar took the place of.
    before_calendar: RefCell<String>,
    calendar_button: gtk::ToggleButton,
    /// Thread list loads started, and the latest one shown: a load that
    /// comes back after a later one was shown has older mail.
    loads_started: Cell<u64>,
    load_shown: Cell<u64>,
    /// The latest load that asked the servers, and the account and folder
    /// whose first sync the list's spinner waits on.
    fetch_started: Cell<u64>,
    /// The user said to quit without what is typed in forms and notes. Until
    /// that is done, or something else keeps the app open (see `stay`).
    may_lose_typed: Cell<bool>,
    awaiting_sync: RefCell<Option<(String, String)>>,
    /// A redraw for changes in the store is waiting to run.
    redraw_queued: Cell<bool>,
    /// Badge counts asked for, and the latest shown: the list and
    /// `load_badges` both count, and an older count mustn't win.
    badges_started: Cell<u64>,
    badges_shown: Cell<u64>,
}

impl Window {
    fn build(app: &adw::Application, core: Rc<Core>) -> Rc<Window> {
        // Left: the strip of mailboxes.
        let outbox = outbox::Outbox::default();
        let rail::Strip {
            root: rail,
            compose,
            mailboxes,
            calendar,
        } = rail::Strip::new(&outbox.button);

        // Middle: the mailbox name on top of its threads.
        let mail_search = search::search_field(t("threads.searchMessages"));
        let search = mail_search.entry.clone();
        let thread_list = gtk::ListBox::new();
        thread_list.add_css_class("thread-list");
        thread_list.add_css_class("mailbox-list");
        let thread_empty = adw::StatusPage::builder()
            .icon_name("meron-inbox-symbolic")
            .title(t("empty.nothingHereYet"))
            .build();
        thread_empty.add_css_class("compact");
        let loading = adw::Spinner::new();
        loading.set_size_request(32, 32);
        loading.set_halign(gtk::Align::Center);
        loading.set_valign(gtk::Align::Center);
        let thread_stack = gtk::Stack::new();
        thread_stack.add_css_class("thread-pane");
        thread_stack.add_named(&loading, Some("loading"));
        let pager = more::Pager::new(scrolled(&thread_list));
        thread_stack.add_named(&pager.widget, Some("list"));
        thread_stack.add_named(&thread_empty, Some("empty"));
        let folder_switcher::Switcher {
            button: folder_button,
            title: mailbox_title,
            list: folder_list,
            filter: folder_filter,
            popover: folder_popover,
            rows: folder_rows,
            new_folder,
            view_tools,
        } = folder_switcher::Switcher::new();
        let add_feed = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(t("feeds.actions.addFeed"))
            .action_name("win.add-feed")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .margin_end(6)
            .visible(false)
            .build();
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        heading.add_css_class("pane-head");
        heading.append(&folder_button);
        heading.append(&add_feed);
        let filter_button = list_filter_button();
        heading.append(&filter_button);
        let thread_column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        thread_column.add_css_class("thread-pane");
        thread_column.append(&heading);
        let trouble = trouble::Trouble::default();
        thread_column.append(&trouble.banner);
        thread_column.append(&thread_stack);
        let thread_page = adw::NavigationPage::builder()
            .title(t("folders.roles.inbox"))
            .child(&thread_column)
            .build();

        // Right: tabs, as in Meron. "Current" shows the conversation picked in
        // the list; other tabs hold conversations opened on their own, full
        // posts, and messages being written, so the app stays usable while
        // composing. Every tab holds something and can be closed; with none
        // open, the mail view shows a placeholder instead.
        let tabs = adw::TabView::new();
        // These go to the start or the end of what is being written.
        tabs.remove_shortcuts(
            adw::TabViewShortcuts::CONTROL_HOME
                | adw::TabViewShortcuts::CONTROL_END
                | adw::TabViewShortcuts::CONTROL_SHIFT_HOME
                | adw::TabViewShortcuts::CONTROL_SHIFT_END,
        );
        let reader_stack = gtk::Stack::new();
        reader_stack.add_named(&tabs, Some("tabs"));
        reader_stack.add_named(&placeholder(), Some("empty"));
        reader_stack.set_visible_child_name("empty");
        // As in other GNOME apps, the tabs fill their own row. Every open tab
        // shows, even a single one, so tabs never appear out of nowhere; with
        // none open, the row goes (see `follow_tabs`).
        let tab_bar = adw::TabBar::builder()
            .view(&tabs)
            .autohide(false)
            .visible(false)
            .build();
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some(t("buttons.back")));
        let reader_view = adw::ToolbarView::new();
        reader_view.add_top_bar(&tab_bar);
        reader_view.set_content(Some(&reader_stack));
        let reader_page = adw::NavigationPage::builder()
            .title(t("chats.placeholder"))
            .child(&reader_view)
            .build();

        let inner = adw::NavigationSplitView::builder()
            .sidebar(&thread_page)
            .content(&reader_page)
            .min_sidebar_width(320.0)
            .max_sidebar_width(440.0)
            .sidebar_width_fraction(0.4)
            .build();
        // The back button only shows when the panes are folded into one and
        // the conversation is the one shown.
        let sync_back = {
            let back = back.clone();
            move |split: &adw::NavigationSplitView| {
                back.set_visible(split.is_collapsed() && split.shows_content())
            }
        };
        sync_back(&inner);
        let sync = sync_back.clone();
        inner.connect_collapsed_notify(move |split| sync(split));
        inner.connect_show_content_notify(move |split| sync_back(split));
        let folding = inner.clone();
        back.connect_clicked(move |_| folding.set_show_content(false));

        // The mail view, the kanban board and the full calendar share the
        // space beside the strip, under the one title bar.
        let board = board::Board::new();
        let chats = chats::Chats::new();
        let panels = panels::Panels::new(core.offers("carddav.createContact"));
        // At the top right, as in Meron: Contacts, the calendar and Tasks in
        // the side panel, and the main menu.
        let tools = tools();
        let title_bar = frame::TitleBar::new(
            &[
                ("mail", mail_search.root.upcast_ref(), Some(&back)),
                (
                    "board",
                    board.search_field.root.upcast_ref(),
                    Some(&board.back),
                ),
                (
                    "chats",
                    chats.view.search.upcast_ref(),
                    Some(&chats.view.back),
                ),
            ],
            &tools,
        );
        // Sized by the view on screen only, so a hidden board doesn't keep a
        // narrow window from fitting.
        let views = gtk::Stack::builder()
            .hexpand(true)
            .hhomogeneous(false)
            .build();
        views.add_named(&resizable(&inner, &thread_page), Some("mail"));
        views.add_named(&board.root, Some("board"));
        views.add_named(&chats.view.root, Some("chats"));
        views.add_named(&panels.full, Some("calendar"));

        // The bar for conversations picked together goes below the views.
        let picks = triage::Picks::default();
        let under_views = gtk::Box::new(gtk::Orientation::Vertical, 0);
        views.set_vexpand(true);
        under_views.append(&views);
        under_views.append(&picks.bar);

        // The side panel opens to the right of whatever is shown, as in Meron.
        let side = adw::OverlaySplitView::builder()
            .content(&under_views)
            .sidebar(&panels.stack)
            .sidebar_position(gtk::PackType::End)
            .show_sidebar(false)
            // Open or closed stays as the user left it when the window
            // narrows or widens.
            .pin_sidebar(true)
            .min_sidebar_width(panels::PANEL_WIDTH)
            .max_sidebar_width(panels::PANEL_WIDTH)
            .build();

        // All of it lies on the frame as one surface with round corners.
        let surface = adw::Bin::builder()
            .child(&side)
            .hexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["surface"])
            .build();
        let panes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        panes.append(&rail);
        panes.append(&surface);
        frame::offer_menu(&title_bar.root, &panes);
        frame::offer_menu(&rail, &panes);
        let framed = adw::ToolbarView::new();
        framed.add_css_class("window-frame");
        framed.add_top_bar(&title_bar.root);
        framed.set_content(Some(&panes));
        let updates = updates::Updates::new(&framed);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&framed));

        let startup = startup::Startup::new(&toasts, core.clone());

        // Before the window is there, so it never shows in the other colors.
        let here = here::Here::load(core.profile.here());
        let prefs = prefs::Prefs::default();
        adw::StyleManager::default().set_color_scheme(here::color_scheme(&here.get(here::COLORS)));
        let state_path = core.profile.window_state.clone();
        let state = WindowState::load(&state_path);
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Meron")
            .default_width(state.width)
            .default_height(state.height)
            .maximized(state.maximised)
            .width_request(window_state::MIN_WIDTH)
            .height_request(window_state::MIN_HEIGHT)
            // What a web page fills the screen over.
            .content(&gtk::Overlay::builder().child(&startup.notices).build())
            .build();
        window_state::track(&window, state, state_path);
        // Below Meron's width for it, the side panel slides over the rest
        // instead of standing beside it.
        let medium = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            1100.0,
            adw::LengthUnit::Sp,
        ));
        medium.add_setter(&side, "collapsed", Some(&true.to_value()));
        medium.add_setter(&panels.full_side, "visible", Some(&false.to_value()));
        window.add_breakpoint(medium);
        // The full calendar's header has no room there for all its buttons.
        let mid = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            960.0,
            adw::LengthUnit::Sp,
        ));
        mid.add_setter(&side, "collapsed", Some(&true.to_value()));
        mid.add_setter(&panels.full_side, "visible", Some(&false.to_value()));
        // Narrow windows fold the two panes into one navigation stack, as
        // GNOME's own mail and chat apps do; the icon strip stays.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Sp,
        ));
        // Where that leaves too little beside the strip, it goes behind a
        // button, and the panels' buttons into the menu (see main_entries).
        let slim = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            480.0,
            adw::LengthUnit::Sp,
        ));
        for narrow in [&narrow, &slim] {
            narrow.add_setter(&inner, "collapsed", Some(&true.to_value()));
            narrow.add_setter(&chats.view.split, "collapsed", Some(&true.to_value()));
            narrow.add_setter(&side, "collapsed", Some(&true.to_value()));
            narrow.add_setter(&panels.full_side, "visible", Some(&false.to_value()));
        }
        slim.add_setter(&title_bar.logo, "visible", Some(&false.to_value()));
        slim.add_setter(&title_bar.navigation, "visible", Some(&true.to_value()));
        if let Some(buttons) = tools.first_child() {
            slim.add_setter(&buttons, "visible", Some(&false.to_value()));
        }
        slim.add_setter(&surface, "margin-start", Some(&4.to_value()));
        let navigation = title_bar.navigation.clone();
        slim.connect_apply({
            let (rail, navigation) = (rail.clone(), navigation.clone());
            move |_| {
                navigation.set_active(false);
                rail.set_visible(false);
            }
        });
        slim.connect_unapply({
            let rail = rail.clone();
            move |_| rail.set_visible(true)
        });
        navigation.connect_toggled({
            let rail = rail.clone();
            move |button| rail.set_visible(button.is_active() || !button.get_visible())
        });
        // Something was chosen in it: that is what there is to see now.
        let chosen = navigation.clone();
        mailboxes.connect_row_activated(move |_, _| chosen.set_active(false));
        for button in [
            &compose,
            outbox.button.upcast_ref::<gtk::Button>(),
            calendar.upcast_ref(),
        ] {
            let chosen = navigation.clone();
            button.connect_clicked(move |_| chosen.set_active(false));
        }
        panels.follow_width([&mid, &narrow, &slim]);
        // Of those that fit, the last one added applies.
        window.add_breakpoint(mid);
        window.add_breakpoint(narrow);
        window.add_breakpoint(slim.clone());
        let slim = slim.downgrade();

        let panel_action = gio::SimpleAction::new_stateful(
            "panel",
            Some(glib::VariantTy::STRING),
            &"".to_variant(),
        );
        let this = Rc::new(Window {
            core,
            recovery: recovery::Recovery::default(),
            window: window.clone(),
            toasts,
            beside: Default::default(),
            outbox,
            prefs,
            revealed: RefCell::default(),
            mail_proxy: RefCell::default(),
            key_file: Cell::new(false),
            mail_sessions: RefCell::default(),
            stickers: Rc::default(),
            picks,
            trouble,
            looks: fill::Looks::default(),
            folder_lists: folder_lists::FolderLists::default(),
            wake: wake::Wake::default(),
            told: arrival::Told::default(),
            reactions: reactions::Reactions::default(),
            under_views,
            search_everywhere: gtk::ToggleButton::with_label(t("search.scope.all")),
            accounts: RefCell::default(),
            threads: RefCell::default(),
            app_signature: RefCell::default(),
            accounts_changed: RefCell::default(),
            settings_dialog: RefCell::default(),
            settings_page: RefCell::default(),
            servers_changed: RefCell::default(),
            calendar_accounts_changed: RefCell::default(),
            contact_accounts_changed: RefCell::default(),
            pictures: pictures::Pictures::default(),
            key_watches: keys::Watches::default(),
            layout_watches: keys::Watches::default(),
            reply_watches: keys::Watches::default(),
            task_watches: keys::Watches::default(),
            filing: Rc::default(),
            mail_watches: refresh::Watches::default(),
            syncing: sync::Syncing::default(),
            here,
            place: place::Place::default(),
            assistants: mcp::Assistants::default(),
            meronpan: meronpan::Meronpan::new(),
            translations: translation::Translations::default(),
            updates,
            tray: tray::Tray::default(),
            quitting: Cell::new(false),
            blocked: Cell::new(false),
            locks_when_possible: Cell::new(true),
            writings: RefCell::default(),
            replies: outgoing::Replies::default(),
            draft_bubbles: RefCell::default(),
            saving: Cell::default(),
            sends: Cell::default(),
            sends_kept: Cell::default(),
            leaving: Cell::default(),
            moving_out: Cell::default(),
            pref_writes: Cell::default(),
            mailbox: RefCell::new(Mailbox::Unified),
            open_thread_id: RefCell::default(),
            pane_closes: Cell::default(),
            row_steps: Cell::default(),
            row_stepping: Cell::default(),
            mailboxes,
            mailbox_title,
            add_feed,
            list_filter: Cell::new(board::Filter::All),
            list_attachments: Cell::new(false),
            filter_button,
            exporting: Cell::new(false),
            folder: RefCell::new(Shown::Role(&FOLDERS[0])),
            folder_list,
            folder_filter,
            folder_popover,
            new_folder,
            view_tools,
            folder_rows,
            account_folders: RefCell::default(),
            folders_at: Cell::new(0),
            search,
            thread_stack,
            thread_list,
            pager,
            listed: RefCell::default(),
            stored: RefCell::default(),
            thread_empty,
            inner,
            tabs,
            preview: tabs::Preview::default(),
            tab_bar,
            reader_stack,
            views,
            reader_view,
            reader_page,
            mail_search,
            search_all: Cell::new(false),
            board,
            chats,
            people: people::People::default(),
            side,
            panels,
            panel_action,
            before_calendar: RefCell::new("mail".into()),
            unreads: RefCell::new(Value::Null),
            unreads_at: Cell::new(0),
            calendar_button: calendar,
            loads_started: Cell::new(0),
            fetch_started: Cell::new(0),
            may_lose_typed: Cell::new(false),
            awaiting_sync: RefCell::default(),
            load_shown: Cell::new(0),
            redraw_queued: Cell::new(false),
            badges_started: Cell::new(0),
            badges_shown: Cell::new(0),
        });
        if let Some(slim) = slim.upgrade() {
            for single in [true, false] {
                let w = Rc::downgrade(&this);
                let follow = move |_: &adw::Breakpoint| {
                    if let Some(w) = w.upgrade() {
                        w.board.set_single(single);
                    }
                };
                if single {
                    slim.connect_apply(follow);
                } else {
                    slim.connect_unapply(follow);
                }
            }
        }
        let w = Rc::downgrade(&this);
        this.board.back.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.board.show_reader(false);
            }
        });
        this.chats.files.set_place(unsent::place(&this.core));
        this.chats.files.read(&this.core.profile.chat_files());
        let w = Rc::downgrade(&this);
        window.connect_close_request(move |_| match w.upgrade() {
            Some(w) if w.goes_on() => {
                w.go_to_background();
                glib::Propagation::Stop
            }
            Some(w) if !w.may_quit() => glib::Propagation::Stop,
            Some(w) if w.board.marks.any_leaving() => {
                w.leave();
                glib::Propagation::Stop
            }
            Some(w) => {
                w.end_beside();
                glib::Propagation::Proceed
            }
            _ => glib::Propagation::Proceed,
        });
        this.wire_board();
        this.wire_chats();
        this.wire_mail_search();
        this.wire_panels();
        this.wire_outbox();
        this.add_actions();
        this.wire_updates();
        this.wire_tray();
        this.wire_wake();
        let w = Rc::downgrade(&this);
        this.window.connect_is_active_notify(move |window| {
            if window.is_active()
                && let Some(w) = w.upgrade()
            {
                w.withdraw(w.told.take_all());
            }
        });

        this.follow_core(startup);
        this.wire_rail();
        this.wire_rail_menus();
        this.wire_rail_drags();

        this.wire_folder_switcher();
        this.wire_thread_list();
        this.wire_tabs();

        let w = this.clone();
        this.search.connect_search_changed(move |entry| {
            // Searched for from the full calendar, which gives way to it.
            if w.on_calendar() && !entry.text().is_empty() {
                w.show_board(false);
            }
            w.clone().load_threads(Load::Show);
        });

        let w = this.clone();
        this.views.connect_visible_child_name_notify(move |_| {
            w.clear_picks();
            w.sync_rail();
            title_bar.follow(&w.views.visible_child_name().unwrap_or_default());
        });

        this.wire_escape();

        // Mail and the board are there from the first frame, mail chosen; the
        // accounts join once the core has listed them.
        this.render_mailboxes(&Value::Null);
        window.present();
        this.clone().load_accounts();
        if this.server().is_some() {
            // It says which are due.
            this.follow_server();
        } else {
            this.start_reminders();
        }
        this
    }

    fn load_accounts(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            self.read_accounts().await;
            self.show_accounts();
        });
    }

    /// An account's sign-in was refused: the strip marks it. Said again at
    /// every try, so only news is read.
    fn account_signed_out(self: &Rc<Self>, detail: &Value) {
        let known = self.account(&str_of(detail, "account"));
        if known.is_none_or(|account| account["needs_reconnect"] == true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_accounts().await;
            w.redraw_strip();
        });
    }

    /// Show the accounts just read, and their mail.
    fn show_accounts(self: Rc<Self>) {
        self.outbox_changed();
        self.render_mailboxes(&Value::Null);
        self.select_shown_mailbox();
        self.clone().load_badges();
        // An account it had columns of may be gone, or a board come.
        if self.on_board() {
            if self.board.boards.borrow().is_empty() {
                self.show_board(false);
            } else {
                self.open_board();
            }
        } else {
            self.board.stale.set(true);
        }
        // Show what is stored right away, then fetch what is new.
        self.clone().load_threads(Load::Show);
        self.load_threads(Load::Fetch);
    }

    /// Read the accounts and the signature they share, as the core has them.
    async fn read_accounts(self: &Rc<Self>) {
        match self.core.call("account.list", json!({})).await {
            Ok(result) => {
                let accounts = result["accounts"].as_array().cloned().unwrap_or_default();
                *self.accounts.borrow_mut() = accounts;
                self.mail_proxies_changed();
            }
            Err(err) => eprintln!("meron-gnome: account.list: {err}"),
        }
        let wanted = json!({ "keys": ["signature"] });
        if let Ok(prefs) = self.core.call("app.prefsGet", wanted).await {
            self.app_signature
                .replace(str_of(&prefs["prefs"], "signature"));
        }
        self.read_prefs().await;
        self.read_pictures_pref().await;
        self.read_lock_pref().await;
        self.read_boards().await;
        self.read_folder_lists();
        self.open_unsent().await;
        self.rename_shown();
        let changed = self.accounts_changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
        self.reply_watches.tell();
    }

    /// Change one of the app's own settings. Whether it took.
    pub async fn set_pref(self: &Rc<Self>, key: &str, value: Value) -> bool {
        // Numbered, so the core drops one overtaken by a later change.
        let seq = self.pref_writes.get() + 1;
        self.pref_writes.set(seq);
        let params = json!({ "key": key, "value": value, "seq": seq });
        let result = self.core.call("app.prefsSet", params).await;
        if let Err(err) = &result {
            self.say_in_front(&because(t("accounts.toast.failedToUpdateSetting"), &err));
        }
        result.is_ok()
    }

    /// Follow a new name of the account shown.
    fn rename_shown(&self) {
        let renamed = {
            let mut mailbox = self.mailbox.borrow_mut();
            let Mailbox::Account { id, name, .. } = &mut *mailbox else {
                return;
            };
            let accounts = self.accounts.borrow();
            let now = accounts
                .iter()
                .find(|account| str_of(account, "id") == *id)
                .map(account_name);
            match now {
                Some(now) if now != *name => {
                    *name = now;
                    true
                }
                _ => false,
            }
        };
        if renamed {
            self.show_title();
        }
    }

    /// Says how passwords are kept, where that isn't in the system's keyring.
    fn key_file_notice(&self) -> Option<gtk::Label> {
        // A server keeps its accounts' passwords itself.
        (self.key_file.get() && self.server().is_none()).then(|| {
            let notice = label(
                t("settings.sections.keyFileNotice"),
                &["caption", "dim-label"],
            );
            notice.set_ellipsize(gtk::pango::EllipsizeMode::None);
            notice.set_wrap(true);
            notice
        })
    }

    /// Check every account's inbox and feeds now.
    fn sync_now(self: &Rc<Self>) {
        let ids: Vec<String> = self
            .accounts
            .borrow()
            .iter()
            .filter(|account| account["paused"] != true)
            .map(|account| str_of(account, "id"))
            .collect();
        let w = self.clone();
        glib::spawn_future_local(async move {
            // Each answers at once; what arrives is told as it does.
            for id in ids {
                let params = json!({ "account_id": id });
                if let Err(err) = w.core.call("mail.sync", params).await {
                    w.say(&because(t("mail.toast.syncFailed"), &err));
                    return;
                }
            }
            w.say(t("threads.actions.syncing"));
        });
        // The folder on screen may not be an inbox.
        if self.on_board() {
            self.clone().fetch_board();
        } else {
            self.clone().load_threads(Load::Fetch);
        }
    }

    fn open_thread(self: Rc<Self>, thread: Value, target: Target) {
        // One conversation at a time, for who would rather: all of them show
        // in the tab that follows the list.
        let target = if self.prefs.tabs() {
            target
        } else {
            Target::Current
        };
        self.come_forward();
        if chat_sources::is_chat(&thread) {
            self.show_chat_beside(&chats::key_of(&thread), "", 0, target);
            return;
        }
        let thread_id = str_of(&thread, "thread_id");
        // A conversation already kept in a tab is shown there, never twice.
        // An earlier pick still loading is overtaken.
        if let Some(page) = self.preview.kept(&self.tabs, &thread_id) {
            // A double click on it goes with it.
            if target == Target::Current
                && let Some(overtaken) = self.open_thread_id.take()
            {
                self.preview.drop_pending(&overtaken);
            }
            self.tabs.set_selected_page(&page);
            self.reveal_reader();
            return;
        }
        // The preview tab's own conversation is kept as it is, not loaded
        // again.
        if target == Target::NewTab
            && let Some(page) = self.preview.keep_shown(&thread_id)
        {
            self.tabs.set_selected_page(&page);
            self.kept(&page);
            self.reveal_reader();
            return;
        }
        // A double click on an earlier pick still loading is overtaken.
        if target == Target::Current
            && let Some(overtaken) = self.open_thread_id.replace(Some(thread_id.clone()))
            && overtaken != thread_id
        {
            self.preview.drop_pending(&overtaken);
        }
        if people::is_person(&thread) {
            self.open_person(&thread, target);
            return;
        }
        let opened = self.pane_closes.get();
        let title = thread_name(&thread);
        // One opened by its id alone has only that to tell by.
        let account = thread_id.split('#').next().unwrap_or_default();
        if !is_feed_thread(&thread) && !mcp::is_feeds(account) {
            self.open_mail(thread, target, opened);
            return;
        }
        glib::spawn_future_local(async move {
            let params = json!({ "thread_id": thread_id, "limit": 30 });
            let mut posts = match self.core.call("rss.thread", params).await {
                Ok(result) => result["messages"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    self.toasts.add_toast(adw::Toast::new(&err));
                    return;
                }
            };
            if !self.still_wanted(&thread_id, target, opened) {
                return;
            }
            // Newest on top, like the list.
            posts.sort_by_key(|post| std::cmp::Reverse(post["date"].as_i64().unwrap_or(0)));

            // The conversation's own header, then its messages as cards.
            let avatar = crate::avatar::new(40, Some(&title), true);
            self.feed_picture(&avatar, &thread);
            let heading = label(&title, &["title-3"]);
            let count = tf("chat.messagesCount", &[("count", &posts.len())]);
            let count = label(&count, &["caption", "dim-label"]);
            let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
            names.set_valign(gtk::Align::Center);
            names.append(&heading);
            names.append(&count);
            let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            header.append(&self.close_button());
            header.append(&avatar);
            names.set_hexpand(true);
            header.append(&names);
            if thread["all_feeds"] != true {
                header.append(&self.feed_menu(&thread));
            }
            let cards = gtk::Box::new(gtk::Orientation::Vertical, 14);
            cards.append(&header);
            // On the left, like a mail conversation, but no wider than reads
            // well, as the cards fill their column. Long posts fold the same
            // way.
            let column = readable::Readable::new(&cards, READABLE_WIDTH);
            column.add_css_class("conversation");
            let scroll = scrolled(&column);
            let (bodies, view) = fold::Bodies::new(&scroll, false);
            for post in &posts {
                cards.append(&self.clone().post_card(post, &bodies));
            }
            self.show(
                &thread_id,
                &view,
                &title,
                "meron-mail-read-symbolic",
                target,
            );

            // Opening a conversation reads it, as in Gmail.
            if thread["unread_count"].as_u64().unwrap_or(0) > 0 {
                self.mark(&thread, marks::Mark::Read(true)).await;
            }
        });
    }

    fn on_board(&self) -> bool {
        self.views.visible_child_name().as_deref() == Some("board")
    }

    /// Whether the board is there, also with the full calendar over it: it
    /// shows again as that closes.
    fn board_open(&self) -> bool {
        self.on_board() || (self.on_calendar() && *self.before_calendar.borrow() == "board")
    }

    /// Switch between the mail view and the board. The tabbed reading pane
    /// moves along, so open tabs and drafts follow.
    fn show_board(self: &Rc<Self>, board: bool) {
        // The user may have deleted every board.
        let board = board && !self.board.boards.borrow().is_empty();
        let in_board = self.board.reader_slot.child().is_some();
        if board && !in_board {
            self.reader_page.set_child(None::<&gtk::Widget>);
            self.board.reader_slot.set_child(Some(&self.reader_view));
            self.board.show_reader(self.tabs.n_pages() > 0);
        } else if !board && in_board {
            self.board.reader_slot.set_child(None::<&gtk::Widget>);
            self.reader_page.set_child(Some(&self.reader_view));
        }
        if board && !self.on_board() {
            self.views.set_visible_child_name("board");
            self.open_board();
        } else if !board {
            self.views.set_visible_child_name("mail");
            // Left from the full calendar too, over it.
            self.watch_columns();
        }
    }

    /// Whether the app stays when its window is closed.
    fn goes_on(&self) -> bool {
        self.keeps_running() && !self.quitting.get() && !self.leaving.get() && !self.blocked.get()
    }

    fn go_to_background(&self) {
        self.window.set_visible(false);
    }

    /// Quit for good, once what is being written is saved. Not by closing the
    /// window: with a dialog open, that only closes the dialog.
    fn quit(self: &Rc<Self>) {
        self.quitting.set(true);
        if self.may_quit() {
            self.leave();
        }
    }

    /// Everything is saved, or given up: go.
    fn leave(self: &Rc<Self>) {
        self.leaving.set(true);
        if !self.board.marks.any_leaving() {
            return self.go();
        }
        // Mail that left its list has yet to leave its folder.
        self.window.set_visible(false);
        if self.moving_out.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            // As long as it goes on: a server may take seconds for each.
            let limit = std::time::Duration::from_secs(30);
            loop {
                let left = w.board.marks.leaving_count();
                if left == 0 {
                    break;
                }
                let fewer = async {
                    while w.board.marks.leaving_count() >= left {
                        glib::timeout_future(std::time::Duration::from_millis(50)).await;
                    }
                };
                if glib::future_with_timeout(limit, fewer).await.is_err() {
                    break;
                }
            }
            w.go();
        });
    }

    /// Wait for the mail being archived, moved or deleted.
    async fn all_left(&self) {
        while self.board.marks.any_leaving() {
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
    }

    fn go(self: &Rc<Self>) {
        self.drop_uploads();
        if self.updates.ends_sign_in() {
            // The server may take a moment.
            self.window.set_visible(false);
            let w = self.clone();
            glib::spawn_future_local(async move {
                w.finish_servers().await;
                w.go();
            });
            return;
        }
        if let Some(server) = self.updates.next_server() {
            self.choose_server(&server);
        }
        self.updates.leave();
        self.end_beside();
        self.window.destroy();
    }

    /// Redraw what is on screen after a change, without a spinner.
    fn reload_quiet(self: Rc<Self>) {
        if self.on_board() {
            self.load_board();
        } else {
            self.load_threads(Load::Quiet);
        }
    }

    fn withdraw(&self, notifications: Vec<String>) {
        if let Some(app) = self.window.application() {
            for id in notifications {
                app.withdraw_notification(&id);
            }
        }
    }

    /// Mail the core's watch on a folder brought in: shown at once, and told
    /// as a toast, or as a desktop notification while the window is away.
    fn new_mail(self: Rc<Self>, detail: &Value) {
        let detail = &self.told.with_earlier(detail);
        match arrival::alert(detail, self.window.is_active()) {
            Alert::None => {}
            Alert::Toast(text) => {
                // Folder names are the user's own, not markup.
                let toast = adw::Toast::new(&text);
                toast.set_use_markup(false);
                self.toasts.add_toast(toast);
            }
            // feature: app.notifications
            Alert::Notify {
                id,
                title,
                body,
                thread,
            } => {
                if let Some(app) = self.window.application() {
                    let notification = gio::Notification::new(&title);
                    // The freedesktop service may read the body as markup;
                    // mail text is not.
                    let body = if notifies_by_freedesktop() {
                        glib::markup_escape_text(&body).to_string()
                    } else {
                        body
                    };
                    notification.set_body(Some(&body));
                    notification.set_icon(&gio::ThemedIcon::new(ICON_NAME));
                    if let Some(thread) = thread {
                        notification.set_default_action_and_target_value(
                            &format!("app.{}", arrival::SHOW_MAIL),
                            Some(&thread.to_string().to_variant()),
                        );
                    }
                    app.send_notification(Some(&id), &notification);
                    self.told.shown(detail);
                }
            }
        }
        self.mail_changed();
    }

    /// Open the conversation, or the feed, a notification was of.
    fn show_notified_mail(self: Rc<Self>, target: &str) {
        self.window.present();
        let Ok(thread) = serde_json::from_str::<Value>(target) else {
            return;
        };
        let account = str_of(&thread, "account_id");
        if !mcp::is_feeds(&account) {
            self.open_thread(thread, Target::NewTab);
            return;
        }
        // A feed's menu, and reading it, go by its row in the list. Until that
        // is read it is the pick being loaded, which a later one overtakes.
        let opened = self.pane_closes.get();
        let thread_id = str_of(&thread, "thread_id");
        let target = if self.prefs.tabs() {
            Target::NewTab
        } else {
            self.drop_pick();
            self.open_thread_id.replace(Some(thread_id.clone()));
            Target::Current
        };
        glib::spawn_future_local(async move {
            let params = json!({ "account": account, "folder": "INBOX", "limit": 1000 });
            let listed = self.core.call("messages.recent", params).await;
            if !self.still_wanted(&thread_id, target, opened) {
                return;
            }
            let row = listed.ok().and_then(|listed| {
                let mut rows = listed["threads"].as_array()?.iter();
                rows.find(|row| row["thread_id"] == thread_id).cloned()
            });
            self.open_thread(row.unwrap_or(thread), target);
        });
    }

    /// The store changed under what is shown: arrivals, or flags changed
    /// elsewhere. Events come in bursts as accounts sync, so they are
    /// gathered into one redraw.
    fn mail_changed(self: Rc<Self>) {
        if self.redraw_queued.replace(true) {
            return;
        }
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
            self.redraw_queued.set(false);
            let searching = !self.search.text().is_empty();
            let board = self.board_open();
            // The list draws the badges itself when it shows the inboxes.
            let list_counts = !board
                && !searching
                && *self.mailbox.borrow() == Mailbox::Unified
                && self.folder.borrow().is_inbox();
            if !list_counts {
                self.clone().load_badges();
            }
            if board {
                self.follow_board();
            } else if !searching || self.people_shown().is_some() {
                // Search results may hold mail found on the servers and not
                // stored; redrawing from the store would drop it.
                self.load_threads(Load::Quiet);
            } else {
                // The switcher still follows folders made or removed.
                self.reload_folders();
            }
        });
    }

    /// Show the main window as something is asked for, in a window beside it,
    /// that opens here: it may be behind that one, or hidden. Not once it has
    /// loaded: the user may have gone elsewhere, or closed it.
    pub fn come_forward(&self) {
        if !self.window.is_visible() || self.beside.front().is_some() {
            self.window.present();
        }
    }

    /// One post as a card: who wrote it and when, its title, and its text,
    /// a long one folded as in a mail conversation. As in Meron, the post
    /// opens by itself in a tab, and its page in the browser.
    fn post_card(self: Rc<Self>, post: &Value, bodies: &Rc<fold::Bodies>) -> gtk::Box {
        let (author, title) = split_author(&str_of(post, "subject"));
        let author = if author.is_empty() {
            str_of(post, "from_addr")
        } else {
            author
        };

        let avatar = crate::avatar::new(36, Some(&author), true);
        let sender = label(&author, &["sender"]);
        let date = label(
            &long_date(post["date"].as_i64().unwrap_or(0)),
            &["caption", "dim-label"],
        );
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        head.append(&avatar);
        let who = gtk::Box::new(gtk::Orientation::Vertical, 0);
        who.set_valign(gtk::Align::Center);
        who.set_hexpand(true);
        who.append(&sender);
        who.append(&label(
            &str_of(post, "from_addr"),
            &["caption", "dim-label"],
        ));
        head.append(&who);
        head.append(&date);

        let read = gtk::Button::from_icon_name("tab-new-symbolic");
        read.set_tooltip_text(Some(t("threads.actions.openInNewTab")));
        read.add_css_class("flat");
        read.add_css_class("circular");
        read.set_valign(gtk::Align::Center);
        let this = self.clone();
        let full = post.clone();
        let tab_title = title.clone();
        read.connect_clicked(move |_| {
            let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
            view.append(&this.tab_head(&tab_title));
            let session = this.mail_session(&str_of(&full, "account_id"));
            view.append(&post_view(&full, &session));
            this.open_tab(&view, &tab_title, "text-x-generic-symbolic");
        });
        head.append(&read);
        let link = str_of(post, "link");
        if !link.is_empty() {
            let browser = gtk::Button::from_icon_name("web-browser-symbolic");
            browser.set_tooltip_text(Some(t("chats.openBrowser")));
            browser.add_css_class("flat");
            browser.add_css_class("circular");
            browser.set_valign(gtk::Align::Center);
            let window = self.window.clone();
            browser.connect_clicked(move |_| open_uri(&window, &link));
            head.append(&browser);
        }

        let heading = gtk::Label::builder()
            .label(&title)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["title-3"])
            .build();
        let (fold, body) = fold::FoldBox::new(&str_of(post, "id"), bodies);
        fold.fill_width();
        reader::plain_body(post, &fold, None);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.add_css_class("card");
        card.add_css_class("message-card");
        card.append(&head);
        card.append(&heading);
        card.append(&body);
        card
    }
}

fn placeholder() -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name("meron-mail-read-symbolic")
        .title(t("empty.noConversationSelected"))
        .build()
}

/// One post in full, rendered by WebKitGTK. Links open in the default browser.
fn post_view(post: &Value, session: &webkit::NetworkSession) -> gtk::Overlay {
    let web = webkit::WebView::builder().network_session(session).build();
    web.set_vexpand(true);
    if let Some(settings) = WebViewExt::settings(&web) {
        settings.set_enable_javascript(false);
    }
    let link = str_of(post, "link");
    web.load_html(
        &str_of(post, "body_html"),
        (!link.is_empty()).then_some(link.as_str()),
    );
    open_links_outside(&web);
    let (shown, address) = web_page::with_address(&web);
    web_page::say_where_links_go(&web, &address);
    shown
}

/// Links clicked in a web view open in the default browser, never inside it.
fn open_links_outside(web: &webkit::WebView) {
    web.connect_decide_policy(|web, decision, kind| {
        if kind != webkit::PolicyDecisionType::NavigationAction {
            return false;
        }
        let Some(navigation) = decision.downcast_ref::<webkit::NavigationPolicyDecision>() else {
            return false;
        };
        let Some(action) = navigation.navigation_action() else {
            return false;
        };
        if action.navigation_type() != webkit::NavigationType::LinkClicked {
            return false;
        }
        if let Some(uri) = action.request().and_then(|request| request.uri())
            && let Some(window) = web.root().and_downcast::<gtk::Window>()
        {
            open_uri(&window, &uri);
        }
        decision.ignore();
        true
    });
}

fn open_uri(window: &impl IsA<gtk::Window>, uri: &str) {
    gtk::UriLauncher::new(uri).launch(Some(window), None::<&gtk::gio::Cancellable>, |_| {});
}

/// The mail list and the reading pane share a divider that can be dragged to
/// give either more room, as in Meron. libadwaita's split view has no such
/// handle, so a thin one sits over the edge between them; it fixes the list's
/// width where it is let go. Folded into one pane, there is nothing to drag.
fn resizable(split: &adw::NavigationSplitView, list: &adw::NavigationPage) -> gtk::Overlay {
    const GRIP: i32 = 8;
    const SHADOW: i32 = 6;
    const LIST_RANGE: (f64, f64) = (260.0, 720.0);
    const READER_MIN: f64 = 360.0;
    let handle = gtk::Box::builder().width_request(GRIP).build();
    handle.set_cursor_from_name(Some("col-resize"));
    split
        .bind_property("collapsed", &handle, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    // The shadow the conversation casts onto the list, as in Meron.
    let shadow = gtk::Box::builder().can_target(false).build();
    shadow.add_css_class("list-shadow");
    handle
        .bind_property("visible", &shadow, "visible")
        .sync_create()
        .build();
    let overlay = gtk::Overlay::builder().child(split).build();
    overlay.add_overlay(&shadow);
    overlay.add_overlay(&handle);
    // The list is on the right where the language runs that way.
    let edge_at = |over: &gtk::Overlay, list: &adw::NavigationPage| match over.direction() {
        gtk::TextDirection::Rtl => over.width() - list.width(),
        _ => list.width(),
    };
    let edge = list.clone();
    overlay.connect_get_child_position(move |overlay, widget| {
        let at = edge_at(overlay, &edge);
        let (x, width) = if widget != shadow.upcast_ref::<gtk::Widget>() {
            (at - GRIP / 2, GRIP)
        } else if overlay.direction() == gtk::TextDirection::Rtl {
            (at, SHADOW)
        } else {
            (at - SHADOW, SHADOW)
        };
        Some(gtk::gdk::Rectangle::new(x, 0, width, overlay.height()))
    });

    // On the overlay, which stays put while the edge moves with the drag.
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let start = std::rc::Rc::new(std::cell::Cell::new(0.0));
    let (from, grip, list) = (start.clone(), handle.clone(), list.clone());
    let over = overlay.downgrade();
    drag.connect_drag_begin(move |gesture, x, _| {
        let Some(over) = over.upgrade() else { return };
        let edge = edge_at(&over, &list) as f64;
        if !grip.is_visible() || (x - edge).abs() > GRIP as f64 {
            gesture.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        from.set(list.width() as f64);
    });
    let split = split.clone();
    drag.connect_drag_update(move |_, dx, _| {
        let room = split.width() as f64 - READER_MIN;
        let dx = match split.direction() {
            gtk::TextDirection::Rtl => -dx,
            _ => dx,
        };
        let width =
            (start.get() + dx).clamp(LIST_RANGE.0, LIST_RANGE.1.min(room).max(LIST_RANGE.0));
        split.set_min_sidebar_width(width);
        split.set_max_sidebar_width(width);
    });
    overlay.add_controller(drag);
    overlay
}

/// `params` with one more field.
fn with_param(mut params: Value, key: &str, value: Value) -> Value {
    params[key] = value;
    params
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(child)
        .build()
}

/// Whether an account is an RSS account, which has feeds instead of folders.
fn is_feeds(account: &Value) -> bool {
    str_of(account, "provider") == "rss"
}

fn notifies_by_freedesktop() -> bool {
    std::env::var("GNOTIFICATION_BACKEND").as_deref() == Ok("freedesktop")
}

/// Whether a desktop entry for this app is installed where the shell looks.
fn has_desktop_entry() -> bool {
    let file = format!("applications/{APP_ID}.desktop");
    let mut dirs = vec![glib::user_data_dir()];
    dirs.extend(glib::system_data_dirs());
    dirs.iter().any(|dir| dir.join(&file).is_file())
}

/// What to call an account: Meron lets one go without a name, and its address
/// tells it then. Only to show: what is stored stays without.
fn account_name(account: &Value) -> String {
    let names = ["display_name", "email", "id"].map(|key| str_of(account, key));
    let told = names.into_iter().find(|name| !name.trim().is_empty());
    told.unwrap_or_default()
}

fn str_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Planet-style titles name the author first: "Matthew Garrett: What do we do
/// with keys?" gives ("Matthew Garrett", "What do we do with keys?").
fn split_author(subject: &str) -> (String, String) {
    match subject.split_once(": ") {
        Some((author, title)) if author.split_whitespace().count() <= 4 => {
            (author.to_string(), title.to_string())
        }
        _ => (String::new(), subject.to_string()),
    }
}

/// "14:05" today, "3 Dec" this year, else "3 Dec 2025".
fn short_date(unix: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(when) = Local.timestamp_opt(unix, 0).single() else {
        return String::new();
    };
    let now = Local::now();
    if when.date_naive() == now.date_naive() {
        region::time(when.time())
    } else if when.year() == now.year() {
        date(when, "%-d %b")
    } else {
        date(when, "%-d %b %Y")
    }
}

/// "Sat, 5 Dec, 14:05".
fn long_date(unix: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| date(when, "%a, %-d %b, %H:%M"))
        .unwrap_or_default()
}
