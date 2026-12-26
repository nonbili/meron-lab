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
mod app_settings;
mod arrival;
mod ask;
mod assistants;
mod attachments;
mod backup;
mod board;
mod boards;
mod browser_sign_in;
mod calendar_accounts;
mod calendars;
mod chat_bubble;
mod chat_compose;
mod chat_dialogs;
mod chat_list;
mod chat_media;
mod chat_pane;
mod chat_search;
mod chat_sources;
mod chat_text;
mod chats;
mod compose;
mod connection;
mod contact_accounts;
mod contacts;
mod core;
mod dav;
mod details;
mod drafts;
mod events;
mod export;
mod feeds;
mod files;
mod fold;
mod folder_actions;
mod folders;
mod forms;
mod here;
mod hotkeys;
mod invites;
mod keyring;
mod keys;
mod local_folders;
mod lock;
mod logs;
mod mail_actions;
mod mailto;
mod mcp;
mod mcp_uploads;
mod meronpan;
mod message_window;
mod more;
mod outbox;
mod palette;
mod panels;
mod pictures;
mod prefs;
mod rail_order;
mod reactions;
mod readable;
mod reader;
mod recipients;
mod reconnect;
mod recorder;
mod recovery;
mod refresh;
mod reminders;
mod remote;
mod repeat;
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
mod sign_in;
mod signature;
mod stack;
mod startup;
mod style;
mod sync;
mod sync_setup;
mod tabs;
mod task_editor;
mod task_lists;
mod task_notice;
mod thread_search;
mod translation;
mod tray;
mod triage;
mod update_install;
mod updates;
mod views;
mod whats_new;
mod when;
mod window_state;

use adw::prelude::*;
use arrival::Alert;
use core::{Core, Profile};
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webkit::prelude::*;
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

/// The widest a conversation's cards get, for comfortable reading.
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
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| style::load());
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
            let profile = Profile::named(&std::env::var("MERON_PROFILE").unwrap_or(PROFILE.into()));
            // What a start that failed left.
            app.windows().iter().for_each(|window| window.close());
            let bin = core::binary();
            match Core::start(&bin, profile) {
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

/// A line of the folder switcher: how deep it is, its name, icon and unread
/// count, what it shows (none for a heading), and its path.
type FolderLine = (usize, String, &'static str, u64, Option<Shown>, String);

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
    /// The same for the list of servers.
    servers_changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Shows the calendar accounts anew, while Preferences is open.
    calendar_accounts_changed: RefCell<Option<Rc<dyn Fn()>>>,
    contact_accounts_changed: RefCell<Option<Rc<dyn Fn()>>>,
    pictures: pictures::Pictures,
    key_watches: keys::Watches,
    mail_watches: refresh::Watches,
    syncing: sync::Syncing,
    here: here::Here,
    prefs: prefs::Prefs,
    picks: triage::Picks,
    reactions: reactions::Reactions,
    /// Holds the views; menus of the lists in them open over it.
    under_views: gtk::Box,
    /// The messages whose remote content is shown, until the app is closed.
    revealed: RefCell<std::collections::HashSet<String>>,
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
    /// The drafts shown in open conversations, by Message-ID.
    draft_bubbles: RefCell<Vec<(String, glib::WeakRef<gtk::Box>)>>,
    /// The window waits for drafts to be saved before it closes.
    saving: Cell<bool>,
    /// They are saved, or the user let them go: the window may close.
    leaving: Cell<bool>,
    /// How many times a setting was changed (see `set_pref`).
    pref_writes: Cell<u64>,
    mailbox: RefCell<Mailbox>,
    open_thread_id: RefCell<Option<String>>,
    /// Counts the times Esc closed the pane: a conversation still loading
    /// from before stays closed.
    pane_closes: Cell<u64>,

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
    search: gtk::SearchEntry,
    thread_stack: gtk::Stack,
    thread_list: gtk::ListBox,
    /// What reads the list on at its end, and the mail in it so far, without
    /// the chats shown among it.
    pager: Rc<more::Pager>,
    listed: RefCell<Vec<Value>>,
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
    /// The mail view's header bar, over the list and the reading pane.
    mail_header: adw::HeaderBar,
    board: board::Board,
    chats: chats::Chats,
    /// The side panel on the right, and what it shows ("" when closed).
    side: adw::OverlaySplitView,
    panels: panels::Panels,
    panel_action: gio::SimpleAction,
    /// The unread mail the strip shows, by account.
    unreads: RefCell<Value>,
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
    awaiting_sync: RefCell<Option<(String, String)>>,
    /// A redraw for changes in the store is waiting to run.
    redraw_queued: Cell<bool>,
    /// Badge counts asked for, and the latest shown: the list and
    /// `load_badges` both count, and an older count mustn't win.
    badges_started: Cell<u64>,
    badges_shown: Cell<u64>,
}

/// Rows of the icon strip before the account avatars.
const RAIL_MAIL: i32 = 0;

/// More folders than this, and the switcher offers a filter.
const FOLDER_FILTER_FROM: usize = 8;

/// A folder every account can have, found by its role in each account (feeds
/// only have an inbox).
#[derive(PartialEq)]
struct Folder {
    role: &'static str,
    label: &'static str,
    icon: &'static str,
}

const FOLDERS: [Folder; 6] = [
    Folder {
        role: "inbox",
        label: "Inbox",
        icon: "mail-unread-symbolic",
    },
    Folder {
        role: "sent",
        label: "Sent",
        icon: "mail-send-symbolic",
    },
    Folder {
        role: "drafts",
        label: "Drafts",
        icon: "document-edit-symbolic",
    },
    Folder {
        role: "archive",
        label: "Archive",
        icon: "folder-symbolic",
    },
    Folder {
        role: "junk",
        label: "Junk",
        icon: "mail-mark-junk-symbolic",
    },
    Folder {
        role: "trash",
        label: "Trash",
        icon: "user-trash-symbolic",
    },
];

/// What the middle pane shows of the mailbox: a folder every account has,
/// by role, or one of the selected account's own.
#[derive(Clone, PartialEq)]
enum Shown {
    Role(&'static Folder),
    /// Starred conversations and posts, from every folder.
    Starred,
    Own {
        name: String,
        leaf: String,
    },
}

impl Shown {
    fn label(&self) -> &str {
        match self {
            Shown::Role(folder) => folder.label,
            Shown::Starred => "Starred",
            Shown::Own { leaf, .. } => leaf,
        }
    }

    fn icon(&self) -> &'static str {
        match self {
            Shown::Role(folder) => folder.icon,
            Shown::Starred => "starred-symbolic",
            Shown::Own { .. } => "folder-symbolic",
        }
    }

    fn is_inbox(&self) -> bool {
        *self == Shown::Role(&FOLDERS[0])
    }
}

/// A row of the folder switcher: what picking it shows (nothing for a
/// heading), and the text the filter matches.
struct FolderRow {
    shown: Option<Shown>,
    path: String,
    depth: usize,
    /// Left by the filter (see folders::filtered).
    visible: bool,
}

/// Apply the switcher's filter to its rows.
fn filter_folders(rows: &RefCell<Vec<FolderRow>>, needle: &str) {
    let mut rows = rows.borrow_mut();
    let keys: Vec<(usize, &str, bool)> = rows
        .iter()
        .map(|row| (row.depth, row.path.as_str(), row.shown.is_some()))
        .collect();
    let visible = folders::filtered(&keys, needle);
    for (row, visible) in rows.iter_mut().zip(visible) {
        row.visible = visible;
    }
}

/// Where an opened conversation goes: the "Current" tab, or a tab of its own.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Current,
    NewTab,
}

impl Window {
    fn build(app: &adw::Application, core: Rc<Core>) -> Rc<Window> {
        // Left: a slim strip of icons, as in Meron. Compose on top, then one
        // icon per mailbox (names in tooltips), the calendar at the bottom.
        let compose = gtk::Button::from_icon_name("document-edit-symbolic");
        compose.set_tooltip_text(Some("New Message (Ctrl+N)"));
        compose.set_action_name(Some("win.compose"));
        compose.set_halign(gtk::Align::Center);
        // Plain: the strip highlights the open view, not an action.
        compose.add_css_class("flat");
        compose.add_css_class("compose");
        let mailboxes = gtk::ListBox::new();
        mailboxes.add_css_class("navigation-sidebar");
        mailboxes.add_css_class("rail-list");
        // Mail, the board and the full calendar are one choice: the strip's
        // calendar button stays pressed while the calendar is open.
        let calendar = gtk::ToggleButton::builder()
            .icon_name("x-office-calendar-symbolic")
            .build();
        calendar.set_tooltip_text(Some("Calendar"));
        calendar.set_halign(gtk::Align::Center);
        calendar.add_css_class("rail-button");
        calendar.add_css_class("flat");
        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        let rail_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        rail_content.append(&compose);
        rail_content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        rail_content.append(&mailboxes);
        rail_content.append(&spacer);
        rail_content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let outbox = outbox::Outbox::default();
        rail_content.append(&outbox.button);
        rail_content.append(&calendar);
        // The strip's header bar carries Meron's icon, keeps the strip's top in
        // line with the panes' header bars, and holds the window buttons when
        // they sit on the left.
        let logo = gtk::Image::from_icon_name(ICON_NAME);
        // 20 px, as Meron draws it in its title bar on Linux.
        logo.set_pixel_size(20);
        logo.set_tooltip_text(Some("Meron"));
        let rail_header = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .title_widget(&logo)
            .build();
        let rail = adw::ToolbarView::new();
        rail.add_css_class("rail");
        rail.add_top_bar(&rail_header);
        rail.set_content(Some(&rail_content));

        // Middle: the search bar on top of the mailbox name and its threads.
        let mail_search = search::search_field("Search messages");
        let search = mail_search.entry.clone();
        let thread_list = gtk::ListBox::new();
        thread_list.add_css_class("thread-list");
        let thread_empty = adw::StatusPage::builder()
            .icon_name("mail-inbox-symbolic")
            .title("No Messages")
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
        // The heading doubles as the folder switcher, as in Meron: "Unified
        // inbox ▾" opens the folders, unified or of the selected account.
        let mailbox_title = label("Unified inbox", &["title-4"]);
        let folder_list = gtk::ListBox::new();
        folder_list.add_css_class("navigation-sidebar");
        folder_list.add_css_class("folder-list");
        // A long list of folders gets a filter, as in Meron.
        let folder_filter = gtk::SearchEntry::builder()
            .placeholder_text("Filter Folders")
            .visible(false)
            .build();
        folder_filter.add_css_class("folder-filter");
        let folder_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(420)
            .child(&folder_list)
            .build();
        let folder_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        folder_box.append(&folder_filter);
        folder_box.append(&folder_scroll);
        // An account's own folders can be added to.
        let new_folder = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("folder-new-symbolic")
                    .label("New Folder…")
                    .halign(gtk::Align::Start)
                    .build(),
            )
            .css_classes(["flat"])
            .visible(false)
            .build();
        folder_box.append(&new_folder);
        let view_tools = gtk::Box::new(gtk::Orientation::Vertical, 0);
        folder_box.append(&view_tools);
        let folder_popover = gtk::Popover::builder().child(&folder_box).build();
        let folder_rows: Rc<RefCell<Vec<FolderRow>>> = Rc::default();
        let rows = folder_rows.clone();
        folder_list.set_filter_func(move |row| {
            rows.borrow()
                .get(row.index() as usize)
                .is_some_and(|row| row.visible)
        });
        let rows = folder_rows.clone();
        let filtered = folder_list.clone();
        folder_filter.connect_search_changed(move |entry| {
            filter_folders(&rows, &entry.text());
            filtered.invalidate_filter();
        });
        let cleared = folder_filter.clone();
        folder_popover.connect_closed(move |_| cleared.set_text(""));
        let focused = folder_filter.clone();
        folder_popover.connect_show(move |_| {
            if focused.is_visible() {
                focused.grab_focus();
            }
        });
        let title_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        title_content.append(&mailbox_title);
        title_content.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let folder_button = gtk::MenuButton::builder()
            .child(&title_content)
            .popover(&folder_popover)
            .halign(gtk::Align::Start)
            .tooltip_text("Switch Folder")
            .build();
        folder_button.add_css_class("flat");
        folder_button.add_css_class("mailbox-title");
        folder_button.set_hexpand(true);
        let add_feed = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add Feed")
            .action_name("win.add-feed")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .margin_end(6)
            .visible(false)
            .build();
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        heading.append(&folder_button);
        heading.append(&add_feed);
        let filter_button = list_filter_button();
        heading.append(&filter_button);
        let thread_column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        thread_column.add_css_class("thread-pane");
        thread_column.append(&heading);
        thread_column.append(&thread_stack);
        let thread_view = adw::ToolbarView::new();
        thread_view.set_content(Some(&thread_column));
        let thread_page = adw::NavigationPage::builder()
            .title("Inbox")
            .child(&thread_view)
            .build();

        // Right: tabs, as in Meron. "Current" shows the conversation picked in
        // the list; other tabs hold conversations opened on their own, full
        // posts, and messages being written, so the app stays usable while
        // composing. Every tab holds something and can be closed; with none
        // open, the mail view shows a placeholder instead.
        let tabs = adw::TabView::new();
        let reader_stack = gtk::Stack::new();
        reader_stack.add_named(&tabs, Some("tabs"));
        reader_stack.add_named(&placeholder(), Some("empty"));
        reader_stack.set_visible_child_name("empty");
        // As in other GNOME apps, the tabs fill their own row below the
        // header bar. Every open tab shows, even a single one, so tabs never
        // appear out of nowhere; with none open, the row goes.
        let tab_bar = adw::TabBar::builder()
            .view(&tabs)
            .autohide(false)
            .visible(false)
            .build();
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some("Back"));
        // At the top right, as in Meron: Contacts, the calendar and Tasks in
        // the side panel, and the main menu.
        let menu = main_menu();
        let reader_tools = tools(&menu, true);
        // One header bar over the list and the reading pane, as the board
        // has, with the search centered in it as in Meron.
        let search_width = adw::Clamp::builder()
            .maximum_size(SEARCH_WIDTH)
            .tightening_threshold(400)
            .child(&mail_search.root)
            .build();
        let mail_header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .title_widget(&search_width)
            .build();
        mail_header.pack_start(&back);
        mail_header.pack_end(&reader_tools);
        let reader_view = adw::ToolbarView::new();
        reader_view.add_top_bar(&tab_bar);
        reader_view.set_content(Some(&reader_stack));
        let reader_page = adw::NavigationPage::builder()
            .title("Message")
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
        // space beside the strip; each has the buttons at its top right.
        let board = board::Board::new();
        board.header.pack_end(&tools(&menu, false));
        let chats = chats::Chats::new();
        chats.view.header.pack_end(&tools(&menu, false));
        let panels = panels::Panels::new(core.offers("carddav.createContact"));
        panels.full_header.pack_end(&tools(&menu, false));
        panels.full_header.pack_end(&panels.full_actions);
        // Sized by the view on screen only, so a hidden board doesn't keep a
        // narrow window from fitting.
        let views = gtk::Stack::builder()
            .hexpand(true)
            .hhomogeneous(false)
            .build();
        let mail_view = adw::ToolbarView::new();
        mail_view.add_top_bar(&mail_header);
        mail_view.set_content(Some(&resizable(&inner, &thread_page)));
        views.add_named(&mail_view, Some("mail"));
        views.add_named(&board.root, Some("board"));
        views.add_named(&chats.view.root, Some("chats"));
        views.add_named(&panels.full, Some("calendar"));

        let updates =
            updates::Updates::new(&[&mail_view, &board.root, &chats.view.root, &panels.full]);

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

        let panes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        panes.append(&rail);
        panes.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        panes.append(&side);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&panes));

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
            .content(&startup.notices)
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
        window.add_breakpoint(medium);
        // Narrow windows fold the two panes into one navigation stack, as
        // GNOME's own mail and chat apps do; the icon strip stays.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&inner, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&chats.view.split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&side, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);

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
            picks,
            reactions: reactions::Reactions::default(),
            under_views,
            search_everywhere: gtk::ToggleButton::with_label("All Folders"),
            accounts: RefCell::default(),
            threads: RefCell::default(),
            app_signature: RefCell::default(),
            accounts_changed: RefCell::default(),
            settings_dialog: RefCell::default(),
            servers_changed: RefCell::default(),
            calendar_accounts_changed: RefCell::default(),
            contact_accounts_changed: RefCell::default(),
            pictures: pictures::Pictures::default(),
            key_watches: keys::Watches::default(),
            mail_watches: refresh::Watches::default(),
            syncing: sync::Syncing::default(),
            here,
            assistants: mcp::Assistants::default(),
            meronpan: meronpan::Meronpan::new(),
            translations: translation::Translations::default(),
            updates,
            tray: tray::Tray::default(),
            quitting: Cell::new(false),
            blocked: Cell::new(false),
            locks_when_possible: Cell::new(true),
            writings: RefCell::default(),
            draft_bubbles: RefCell::default(),
            saving: Cell::default(),
            leaving: Cell::default(),
            pref_writes: Cell::default(),
            mailbox: RefCell::new(Mailbox::Unified),
            open_thread_id: RefCell::default(),
            pane_closes: Cell::default(),
            mailboxes,
            mailbox_title,
            add_feed,
            list_filter: Cell::new(board::Filter::All),
            list_attachments: Cell::new(false),
            filter_button,
            exporting: Cell::new(false),
            folder: RefCell::new(Shown::Role(&FOLDERS[0])),
            folder_list: folder_list.clone(),
            folder_filter,
            folder_popover: folder_popover.clone(),
            new_folder: new_folder.clone(),
            view_tools,
            folder_rows,
            account_folders: RefCell::default(),
            search,
            thread_stack,
            thread_list,
            pager,
            listed: RefCell::default(),
            thread_empty,
            inner,
            tabs,
            preview: tabs::Preview::default(),
            tab_bar,
            reader_stack,
            views,
            reader_view,
            reader_page,
            mail_header,
            mail_search,
            search_all: Cell::new(false),
            board,
            chats,
            side,
            panels,
            panel_action,
            before_calendar: RefCell::new("mail".into()),
            unreads: RefCell::new(Value::Null),
            calendar_button: calendar.clone(),
            loads_started: Cell::new(0),
            fetch_started: Cell::new(0),
            awaiting_sync: RefCell::default(),
            load_shown: Cell::new(0),
            redraw_queued: Cell::new(false),
            badges_started: Cell::new(0),
            badges_shown: Cell::new(0),
        });
        this.core.profile.clear_draft_files();
        let w = Rc::downgrade(&this);
        window.connect_close_request(move |_| match w.upgrade() {
            Some(w) if w.goes_on() => {
                w.go_to_background();
                glib::Propagation::Stop
            }
            Some(w) if !w.may_quit() => glib::Propagation::Stop,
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

        let events = this.core.events.clone();
        let w = Rc::downgrade(&this);
        glib::spawn_future_local(async move {
            while let Ok((event, detail)) = events.recv().await {
                match event.as_str() {
                    "core.inUse" | "core.newerSchema" | "core.fatal" | core::STOPPED => {
                        match event.as_str() {
                            "core.inUse" => startup.in_use(&detail),
                            "core.newerSchema" => startup.newer(&detail),
                            "core.fatal" => startup.fatal(&detail),
                            _ => {}
                        }
                        if let Some(w) = w.upgrade() {
                            w.blocked.set(true);
                            w.stop_assistants();
                            match event.as_str() {
                                "core.fatal" => w.recovery.gave_up(),
                                core::STOPPED => w.core_stopped(&startup),
                                _ => {}
                            }
                        }
                    }
                    // Another Meron app waits for the accounts, and was told
                    // there to have this one quit.
                    "app.quitRequested" => {
                        if let Some(w) = w.upgrade() {
                            w.quit();
                        }
                    }
                    "ready" => {
                        if let Some(w) = w.upgrade() {
                            // Signed out of the server meanwhile, which the
                            // page in front tells.
                            if w.server().is_some_and(server::Server::is_closed) {
                                continue;
                            }
                            startup.show_app();
                            w.blocked.set(false);
                            w.start_assistants();
                            w.load_chats();
                            if w.recovery.over() {
                                w.core_recovered();
                            }
                        }
                    }
                    "mail.newMessages" => {
                        if let Some(w) = w.upgrade() {
                            w.conversations_changed(&detail);
                            w.new_mail(&detail);
                        }
                    }
                    // Flags changed elsewhere (read on another device, a
                    // rule moved mail), messages an open conversation lacked,
                    // or the server's copy of a sent one: redraw from the store.
                    "mail.synced" | "mail.sentCopyCached" => {
                        if let Some(w) = w.upgrade() {
                            w.conversations_changed(&detail);
                            w.mail_changed();
                        }
                    }
                    "tasks.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.tasks_changed();
                        }
                    }
                    "calendar.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.calendar_changed();
                        }
                    }
                    "caldav.changed" | "googleTasks.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.dav_changed();
                            w.calendar_changed();
                            w.tasks_changed();
                        }
                    }
                    "carddav.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.dav_changed();
                            w.contacts_changed();
                        }
                    }
                    "sync.status" => {
                        if let Some(w) = w.upgrade() {
                            w.sync_status(&detail);
                        }
                    }
                    "sync.applied" => {
                        if let Some(w) = w.upgrade() {
                            w.sync_applied(detail);
                        }
                    }
                    "scheduled.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.outbox_changed();
                        }
                    }
                    "scheduled.sent" => {
                        if let Some(w) = w.upgrade() {
                            w.scheduled_sent(&detail);
                        }
                    }
                    "chat.changed" => {
                        if let Some(w) = w.upgrade() {
                            w.chat_changed(&detail);
                        }
                    }
                    "chat.arrived" => {
                        if let Some(w) = w.upgrade() {
                            w.chat_arrived(&detail);
                        }
                    }
                    "chat.settled" => {
                        if let Some(w) = w.upgrade() {
                            w.chat_settled(&detail);
                        }
                    }
                    "chat.typing" => {
                        if let Some(w) = w.upgrade() {
                            w.chat_typing(&detail);
                        }
                    }
                    "chat.refused" => {
                        if let Some(w) = w.upgrade() {
                            w.chat_refused(&detail);
                        }
                    }
                    "mail.syncError" => {
                        if let Some(w) = w.upgrade() {
                            w.sync_failed(&detail);
                        }
                    }
                    server::CLOSED => {
                        if let Some(w) = w.upgrade() {
                            w.server_closed(&startup, &detail);
                        }
                    }
                    _ => {
                        if let Some(w) = w.upgrade() {
                            w.server_event(&event, &detail);
                        }
                    }
                }
            }
        });

        let w = this.clone();
        this.mailboxes.connect_row_activated(move |_, row| {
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
                    name: str_of(&account, "display_name"),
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
        // What a smart folder offers, from its icon.
        let w = this.clone();
        let click = gtk::GestureClick::builder().button(3).build();
        click.connect_pressed(move |click, _, x, y| {
            let row = w.mailboxes.row_at_y(y as i32);
            let at = row.map(|row| row.index() as usize);
            let Some(views::Rail::View(view)) = at.and_then(|at| w.rail().into_iter().nth(at))
            else {
                return;
            };
            click.set_state(gtk::EventSequenceState::Claimed);
            let menu = ask::popover(w.view_choices(&str_of(&view, "id")));
            // The menu is of the box beside the strip, which can hold one.
            let at = gtk::graphene::Point::new(x as f32, y as f32);
            let at = w.mailboxes.compute_point(&w.under_views, &at);
            let at = at.unwrap_or_else(|| gtk::graphene::Point::new(0.0, y as f32));
            let spot = gtk::gdk::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1);
            triage::show_over(&w.under_views, &spot, &menu);
            menu.popup();
        });
        this.mailboxes.add_controller(click);

        let w = this.clone();
        folder_list.connect_row_activated(move |_, row| {
            let picked = w
                .folder_rows
                .borrow()
                .get(row.index() as usize)
                .and_then(|row| row.shown.clone());
            let Some(picked) = picked else { return };
            *w.folder.borrow_mut() = picked;
            folder_popover.popdown();
            // A folder not opened before has yet to be fetched.
            w.clone().load_threads(Load::Show);
            w.clone().load_threads(Load::Fetch);
        });
        this.render_folders();
        let w = this.clone();
        new_folder.connect_clicked(move |_| {
            w.folder_popover.popdown();
            w.new_folder();
        });

        let w = this.clone();
        this.thread_list.connect_row_activated(move |_, row| {
            let thread = w.threads.borrow().get(row.index() as usize).cloned();
            if let Some(thread) = thread {
                w.clone().open_thread(thread, Target::Current);
            }
        });
        this.wire_picks();
        this.wire_triage(&this.thread_list);
        let w = Rc::downgrade(&this);
        this.pager.connect(move || {
            if let Some(w) = w.upgrade() {
                w.load_threads(Load::More);
            }
        });
        let w = this.clone();
        on_double_click(&this.thread_list, move |index| {
            let thread = w.threads.borrow().get(index).cloned();
            if let Some(thread) = thread {
                w.keep_thread(&str_of(&thread, "thread_id"));
            }
        });
        let w = this.clone();
        this.tabs
            .connect_page_reordered(move |_, _, _| w.mark_preview_tab());
        // Double-clicking the italic tab keeps it, as in VS Code and as a
        // double click in the list does. Elsewhere on the tab row a double
        // click still maximizes the window, as on any GNOME title bar.
        let w = this.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let bar = this.tab_bar.clone();
        click.connect_pressed(move |gesture, presses, x, y| {
            if presses != 2 {
                return;
            }
            let mut hit = bar.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(widget) = hit {
                if widget.css_name() == "tab" {
                    if widget.has_css_class("preview") {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        if w.prefs.tabs() {
                            w.keep_current();
                        }
                    }
                    return;
                }
                hit = widget.parent();
            }
        });
        this.tab_bar.add_controller(click);

        // Closing Current also lets go of the conversation picked in the list.
        let w = this.clone();
        this.tabs.connect_close_page(move |_, page| {
            // What is written there is saved first.
            if !w.may_close(page) {
                return glib::Propagation::Stop;
            }
            if w.preview.closed(page) {
                w.drop_pick();
                w.thread_list.unselect_all();
            }
            glib::Propagation::Proceed
        });
        // With the last tab closed, the pane has nothing to show: the mail
        // view shows its placeholder, and on the board the pane closes.
        let w = this.clone();
        this.tabs.connect_n_pages_notify(move |tabs| {
            let empty = tabs.n_pages() == 0;
            w.reader_stack
                .set_visible_child_name(if empty { "empty" } else { "tabs" });
            w.tab_bar.set_visible(!empty);
            if empty {
                w.inner.set_show_content(false);
                w.board.show_reader(false);
            }
        });

        let w = this.clone();
        this.search
            .connect_search_changed(move |_| w.clone().load_threads(Load::Show));

        // Pressing the calendar again while it is open keeps it open, like
        // picking the mailbox already shown.
        let w = this.clone();
        calendar.connect_clicked(move |button| {
            if button.is_active() {
                w.open_full_calendar();
            } else {
                button.set_active(true);
            }
        });
        let w = this.clone();
        this.views.connect_visible_child_name_notify(move |_| {
            w.clear_picks();
            w.sync_rail();
        });

        // Esc closes the conversation on the board, as in Meron: a kept one
        // in front, else the one in the preview tab, even behind a draft;
        // never a draft, nor one with a reply still to send. The pane goes
        // with the last tab. Not while typing, where Esc belongs to the field,
        // save in an empty quick reply.
        let esc_key = gtk::ShortcutController::new();
        let w = this.clone();
        esc_key.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(gtk::CallbackAction::new(move |_, _| {
                let typing = gtk::prelude::GtkWindowExt::focus(&w.window).is_some_and(|focus| {
                    focus.is::<gtk::Editable>()
                        || (focus.is::<gtk::TextView>() && !reader::in_empty_reply(&focus))
                });
                if !w.on_board() || !w.board.shows_reader() || typing {
                    return glib::Propagation::Proceed;
                }
                let preview = w.preview.page();
                let page = w
                    .tabs
                    .selected_page()
                    .filter(|page| {
                        Some(page) != preview.as_ref()
                            && page.keyword().is_some_and(|thread| !thread.is_empty())
                    })
                    .or(preview);
                match page.filter(|page| !reader::has_unsent_reply(&page.child())) {
                    Some(page) => {
                        w.tabs.close_page(&page);
                        // The pane is gone: nothing still loading reopens it.
                        if w.tabs.n_pages() == 0 {
                            w.drop_pick();
                            w.pane_closes.set(w.pane_closes.get() + 1);
                        }
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            })),
        ));
        window.add_controller(esc_key);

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

    /// Show a mailbox's list, in place of whatever the window shows.
    fn show_mailbox(self: &Rc<Self>, mailbox: Mailbox) {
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

    fn load_accounts(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            self.read_accounts().await;
            self.show_accounts();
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
        self.rename_shown();
        let changed = self.accounts_changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Change one of the app's own settings. Whether it took.
    pub async fn set_pref(self: &Rc<Self>, key: &str, value: Value) -> bool {
        // Numbered, so the core drops one overtaken by a later change.
        let seq = self.pref_writes.get() + 1;
        self.pref_writes.set(seq);
        let params = json!({ "key": key, "value": value, "seq": seq });
        let result = self.core.call("app.prefsSet", params).await;
        if let Err(err) = &result {
            self.say_in_front(&format!("Couldn't change the setting: {err}"));
        }
        result.is_ok()
    }

    /// Choose in the strip what the window shows.
    fn select_shown_mailbox(&self) {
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
                .map(|account| str_of(account, "display_name"));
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

    /// Close the conversations of an account that is gone.
    fn close_tabs_of(&self, account: &str) {
        let of_account = format!("{account}#");
        self.close_tabs(|thread| thread.starts_with(&of_account));
    }

    /// Close the tabs and windows showing a conversation that `gone` says is
    /// no more.
    fn close_tabs(&self, gone: impl Fn(&str) -> bool) {
        self.close_tabs_but(None, gone);
    }

    /// The same, leaving `but` as it is.
    fn close_tabs_but(&self, but: Option<&adw::TabPage>, gone: impl Fn(&str) -> bool) {
        let pages: Vec<adw::TabPage> = (0..self.tabs.n_pages())
            .map(|at| self.tabs.nth_page(at))
            .filter(|page| Some(page) != but)
            .filter(|page| page.keyword().is_some_and(|thread| gone(&thread)))
            .collect();
        for page in pages {
            self.tabs.close_page(&page);
        }
        self.beside.close_gone(gone);
    }

    /// Go back to the unified inbox if `account` is the one shown.
    fn leave_account(self: &Rc<Self>, account: &str) {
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
    fn render_mailboxes(&self, unreads: &Value) {
        self.unreads.replace(unreads.clone());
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
        let unified = mailbox_row(&inbox_icon, "Unified inbox", unread_in(None));
        unified.set_visible(self.prefs.unified());
        self.mailboxes.append(&unified);
        let chat_accounts = self.chats.accounts.borrow();
        let badge = |unread: u64| if self.prefs.badges() { unread } else { 0 };
        let chats_icon = gtk::Image::from_icon_name("chat-message-new-symbolic");
        chats_icon.set_pixel_size(20);
        let chats = mailbox_row(&chats_icon, "Chats", badge(self.chats.unread()));
        // With several accounts, or where one has no icon of its own.
        chats.set_visible(
            chat_accounts.len() > 1
                || chat_accounts
                    .iter()
                    .any(|account| self.prefs.hides(&str_of(account, "id"))),
        );
        self.mailboxes.append(&chats);
        for view in self.prefs.views() {
            let counted = self.board.unreads.borrow();
            let id = str_of(&view, "id");
            let chats = Window::news_among(&self.chats_of(&self.view_chats(&id)));
            let unread = counted.get(&id).copied().unwrap_or(0) + chats;
            let row = mailbox_row(&self.view_tile(&view), &str_of(&view, "name"), unread);
            self.mailboxes.append(&row);
        }
        for board in self.board.boards.borrow().iter() {
            let icon: gtk::Widget = match self.board_picture(board) {
                Some(picture) => {
                    let avatar = adw::Avatar::new(36, None, false);
                    avatar.set_custom_image(Some(&picture));
                    avatar.upcast()
                }
                None => {
                    let icon = gtk::Image::from_icon_name("view-dual-symbolic");
                    icon.set_pixel_size(20);
                    icon.upcast()
                }
            };
            let counted = self.board.unreads.borrow();
            let unread = counted.get(&str_of(board, "id")).copied().unwrap_or(0)
                + self.board_chat_news(board);
            self.mailboxes
                .append(&mailbox_row(&icon, &str_of(board, "name"), unread));
        }
        drop(chat_accounts);
        for item in self.rail_accounts() {
            let (avatar, name, unread, account) = match &item {
                views::Rail::Account(account) => (
                    self.account_avatar(account, 36),
                    str_of(account, "display_name"),
                    unread_in(Some(&str_of(account, "id"))),
                    account,
                ),
                views::Rail::Chat(account) => {
                    let name = str_of(account, "name");
                    let service = str_of(account, "service");
                    (
                        self.chat_avatar(&name, &str_of(account, "avatar"), 36),
                        format!("{name} · {}", chats::service_name(&service)),
                        account["unread"].as_u64().unwrap_or_default(),
                        account,
                    )
                }
                _ => continue,
            };
            let row = mailbox_row(&avatar, &name, badge(unread));
            row.set_visible(!self.prefs.hides(&str_of(account, "id")));
            self.mailboxes.append(&row);
        }
        self.select_shown_mailbox();
        if let Some(row) = focused.and_then(|index| self.mailboxes.row_at_index(index)) {
            row.grab_focus();
        }
    }

    /// Draw the strip again with the counts it has.
    fn redraw_strip(&self) {
        let unreads = self.unreads.borrow().clone();
        self.render_mailboxes(&unreads);
    }

    /// Fill the middle pane.
    /// The mail search's options, plus Meron's "Search in": the folder shown
    /// or every folder.
    fn wire_mail_search(self: &Rc<Self>) {
        self.wire_search_options(&self.mail_search);
        self.wire_saving_searches();
        let label = gtk::Label::builder()
            .label("Search In")
            .hexpand(true)
            .xalign(0.0)
            .build();
        let folder = gtk::ToggleButton::with_label("Current Folder");
        let all = self.search_everywhere.clone();
        all.set_group(Some(&folder));
        folder.set_active(true);
        let choice = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        choice.add_css_class("linked");
        choice.append(&folder);
        choice.append(&all);
        self.mail_search.options.scope.append(&label);
        self.mail_search.options.scope.append(&choice);
        let w = self.clone();
        all.connect_toggled(move |all| {
            w.search_all.set(all.is_active());
            if !w.search.text().is_empty() {
                w.clone().load_threads(Load::Show);
            }
        });
    }

    /// Name the mailbox shown above its list. The folder it shows, and its
    /// account if it is of one.
    fn show_title(&self) -> (Shown, Option<String>) {
        let mailbox = self.mailbox.borrow().clone();
        let feeds = matches!(&mailbox, Mailbox::Account { feeds: true, .. });
        self.add_feed.set_visible(feeds);
        // A folder picked for mail (Sent, say) stays chosen for when the user
        // comes back to it: feeds have their inbox, and folders of their own.
        let shown = match self.folder.borrow().clone() {
            Shown::Role(_) if feeds => Shown::Role(&FOLDERS[0]),
            // A smart folder is a list of its own.
            _ if matches!(&mailbox, Mailbox::View { .. }) => Shown::Role(&FOLDERS[0]),
            // Local folders' own store has no such list.
            Shown::Starred if matches!(&mailbox, Mailbox::Account { id, .. } if id == "local") => {
                Shown::Role(&FOLDERS[0])
            }
            shown => shown,
        };
        let (title, account) = match &mailbox {
            Mailbox::View { name, .. } => (name.clone(), None),
            Mailbox::Unified if shown == Shown::Starred => (shown.label().to_string(), None),
            Mailbox::Unified => (format!("Unified {}", shown.label().to_lowercase()), None),
            Mailbox::Account {
                id,
                name,
                feeds: true,
            } if shown.is_inbox() => (name.clone(), Some(id.clone())),
            Mailbox::Account { id, name, .. } => {
                (format!("{name} · {}", shown.label()), Some(id.clone()))
            }
        };
        self.mailbox_title.set_label(&title);
        (shown, account)
    }

    /// The list's filter, from the menu beside its title.
    fn wire_list_filter(self: &Rc<Self>) {
        let which = gio::SimpleAction::new_stateful(
            "list-filter",
            Some(glib::VariantTy::STRING),
            &"".to_variant(),
        );
        let w = Rc::downgrade(self);
        which.connect_activate(move |action, chosen| {
            let (Some(w), Some(chosen)) = (w.upgrade(), chosen) else {
                return;
            };
            action.set_state(chosen);
            w.list_filter
                .set(board::Filter::named(chosen.str().unwrap_or_default()));
            w.filter_changed();
        });
        self.window.add_action(&which);
        let files = gio::SimpleAction::new_stateful("list-attachments", None, &false.to_variant());
        let w = Rc::downgrade(self);
        files.connect_activate(move |action, _| {
            let Some(w) = w.upgrade() else { return };
            let on = !w.list_attachments.get();
            action.set_state(&on.to_variant());
            w.list_attachments.set(on);
            w.filter_changed();
        });
        self.window.add_action(&files);
    }

    fn filter_changed(self: &Rc<Self>) {
        let on = self.list_filter.get() != board::Filter::All || self.list_attachments.get();
        if on {
            self.filter_button.add_css_class("filter-on");
        } else {
            self.filter_button.remove_css_class("filter-on");
        }
        self.clone().load_threads(Load::Show);
        self.clone().load_threads(Load::Fetch);
    }

    /// An older page came to nothing: what was listed before shows again.
    fn stop_looking_further(&self) {
        // A folder never fetched still waits on its first sync.
        if self.awaiting_sync.borrow().is_some() {
            return;
        }
        let empty = self.threads.borrow().is_empty();
        self.thread_stack
            .set_visible_child_name(if empty { "empty" } else { "list" });
    }

    fn load_threads(self: Rc<Self>, load: Load) {
        let mailbox = self.mailbox.borrow().clone();
        let (shown, account) = self.show_title();
        let query = self.search.text().to_string();
        let all_folders = self.search_all.get();
        let filter = self.list_filter.get();
        let with_files = self.list_attachments.get();
        if load == Load::Show {
            self.thread_stack.set_visible_child_name("loading");
            self.pager.restart();
        }
        let more = match load {
            Load::More => match self.pager.begin() {
                Some(more) => {
                    if self.threads.borrow().is_empty() {
                        self.thread_stack.set_visible_child_name("loading");
                    }
                    Some(more)
                }
                None => return,
            },
            _ => None,
        };
        // Redrawn, the list goes as far as it did.
        let limit = if more.is_some() {
            more::PAGE
        } else {
            self.pager.limit()
        };
        let seq = self.loads_started.get() + 1;
        self.loads_started.set(seq);
        if load == Load::Fetch {
            self.fetch_started.set(seq);
        }
        // A new view waits on no sync until its folder says it needs one; an
        // error for the old one mustn't land in it.
        if load == Load::Show {
            self.awaiting_sync.replace(None);
        }
        let badges = self.badge_seq();
        glib::spawn_future_local(async move {
            let from_there = |mut params: Value| {
                if let Some(more) = &more {
                    params["before_cursor"] = json!(more.cursor);
                }
                params
            };
            let params = from_there(json!({
                "limit": limit,
                "refresh": load == Load::Fetch,
                "query": query,
                "scope": if all_folders { "all" } else { "folder" },
                "filter": filter.name(),
                "attachments": with_files,
            }));
            // An account's folder is read from the account itself, the unified
            // view from every account's at once.
            let result = match account.as_ref() {
                _ if shown == Shown::Starred => {
                    let asked = from_there(json!({
                        "limit": limit,
                        "query": query,
                        "filter": filter.name(),
                        "attachments": with_files,
                    }));
                    self.starred(asked, account.as_deref()).await
                }
                Some(id) => self.clone().load_account(id, &shown, load, params).await,
                None => {
                    let role = match &shown {
                        Shown::Role(folder) => folder.role,
                        _ => FOLDERS[0].role,
                    };
                    let mut params = with_param(params, "folder_role", json!(role));
                    if let Mailbox::View { id, .. } = &mailbox {
                        params["account"] = json!(format!("view:{id}"));
                    }
                    let result = self.core.call("messages.unifiedRecent", params).await;
                    // The strip's badges count unread mail in the inboxes.
                    // They hold even if the user has moved on meanwhile: a
                    // redraw as mail comes in leaves them to this load, and
                    // nothing else would count again.
                    // A later page counts only the accounts it is from.
                    if let Ok(result) = &result
                        && more.is_none()
                        && query.is_empty()
                        && shown.is_inbox()
                        && mailbox == Mailbox::Unified
                    {
                        self.show_badges(badges, &result["folder_unreads"]);
                    }
                    result
                }
            };
            // The user may have moved on meanwhile.
            if *self.mailbox.borrow() != mailbox
                || self.search.text() != query
                || self.search_all.get() != all_folders
                || self.list_filter.get() != filter
                || self.list_attachments.get() != with_files
                || self.show_title().0 != shown
            {
                // Nothing if it is another list by now.
                if let Some(more) = &more {
                    self.pager.end(more);
                }
                return;
            }
            let paused = account.as_ref().is_some_and(|id| {
                self.accounts
                    .borrow()
                    .iter()
                    .any(|account| str_of(account, "id") == *id && account["paused"] == true)
            });
            if let Some(more) = &more
                && !self.pager.follows(more)
            {
                if self.pager.is_of(more) {
                    self.stop_looking_further();
                }
                return;
            }
            // Shown with no fetch after it (as a search is cleared), a folder
            // never fetched would wait on a sync nobody started. Only a Show
            // starts one, so redraws while a sync runs don't start more; and
            // before the check below, so a redraw shown first can't skip it.
            let never_synced = result
                .as_ref()
                .is_ok_and(|page| page["folder_synced"].as_bool() == Some(false));
            if load == Load::Show
                && never_synced
                && query.is_empty()
                && !paused
                && self.fetch_started.get() < seq
            {
                self.clone().load_threads(Load::Fetch);
            }
            // A later load already shown has newer mail, except that a
            // search on the servers finds mail the store doesn't have: that
            // shows over a redraw from the store. Otherwise a fetch brings
            // mail the later load may have read the store too early for.
            let live_search = load == Load::Fetch && !query.is_empty();
            if seq < self.load_shown.get() && !live_search {
                if let Some(more) = &more {
                    self.pager.end(more);
                    self.stop_looking_further();
                }
                if load == Load::Fetch {
                    self.load_threads(Load::Quiet);
                }
                return;
            }
            self.load_shown.set(seq.max(self.load_shown.get()));
            let result = match result {
                Ok(result) => result,
                Err(err) if more.is_some() => {
                    // What was read stays.
                    self.stop_looking_further();
                    self.say(&format!("Couldn't load older messages: {err}"));
                    if let Some(more) = &more {
                        self.pager.failed(more);
                    }
                    return;
                }
                Err(err) => {
                    self.thread_empty.set_title("Could Not Load Messages");
                    self.thread_empty.set_description(Some(&err));
                    self.thread_empty.set_child(None::<&gtk::Widget>);
                    self.thread_stack.set_visible_child_name("empty");
                    return;
                }
            };
            let threads: Vec<Value> = result["threads"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|thread| {
                    account
                        .as_deref()
                        .is_none_or(|id| str_of(thread, "account_id") == id)
                })
                // Not every list the core gives is filtered there.
                .filter(|thread| {
                    filter.passes(thread) && (!with_files || thread["has_attachments"] == true)
                })
                .collect();
            let next = str_of(&result, "next_cursor");
            let threads = match &more {
                Some(more) => {
                    let listed = self.listed.borrow().clone();
                    let before = listed.len();
                    let threads = more::joined(listed, threads);
                    let count = threads.len() - before;
                    let partly = more::is_partial(&result);
                    self.pager.grew(more, next, count, partly);
                    threads
                }
                None => {
                    self.pager.reread(next);
                    threads
                }
            };
            self.listed.replace(threads.clone());
            let threads = match &mailbox {
                Mailbox::View { id, .. } if !with_files => {
                    let chats = self.chats_of(&self.view_chats(id));
                    chat_sources::mixed(threads, self.chats_passing(chats, filter, &query))
                }
                _ => threads,
            };
            let shown_threads = self.threads.borrow().clone();
            let filtered = filter != board::Filter::All || with_files;
            let threads = match self.open_thread_id.borrow().as_deref() {
                // The conversation being read stays, though it isn't unread
                // any more, as in Meron.
                Some(open) if filtered && load != Load::Show => {
                    keeping(&shown_threads, threads, open, filter)
                }
                _ => threads,
            };
            self.clone()
                .fill_list(&self.thread_list, &shown_threads, &threads);
            let missing = result["missing"].as_bool().unwrap_or(false);
            // A folder never fetched isn't empty yet: the spinner stays until
            // its first sync is in, or fails (see sync_failed). A paused
            // account doesn't sync, so it says so instead.
            let unsynced = result["folder_synced"].as_bool() == Some(false) && query.is_empty();
            let waiting = unsynced
                && !paused
                && threads.is_empty()
                && (load != Load::Quiet
                    || self.thread_stack.visible_child_name().as_deref() == Some("loading"));
            let awaited = waiting
                .then(|| {
                    account
                        .clone()
                        .zip(result["folder_name"].as_str().map(str::to_string))
                })
                .flatten();
            self.awaiting_sync.replace(awaited);
            let account_name = match &mailbox {
                Mailbox::Account { name, .. } => name.clone(),
                _ => String::new(),
            };
            let is_view = matches!(&mailbox, Mailbox::View { .. });
            let description = format!(
                "{account_name} has no {} folder",
                shown.label().to_lowercase()
            );
            let feeds = matches!(&mailbox, Mailbox::Account { feeds: true, .. });
            let (title, description) = if missing {
                (
                    format!("No {} Folder", shown.label()),
                    Some(description.as_str()),
                )
            } else if unsynced && paused {
                (
                    "No Messages".to_string(),
                    Some("Syncing is paused for this account"),
                )
            } else if !query.is_empty() {
                ("No Results".to_string(), Some("Try different words"))
            } else if filtered {
                (
                    match (filter, with_files) {
                        (board::Filter::Unread, false) => "No Unread Messages",
                        (board::Filter::Starred, false) => "Nothing Starred",
                        (board::Filter::All, _) => "No Attachments",
                        _ => "No Messages",
                    }
                    .to_string(),
                    Some("The rest is hidden by the filter"),
                )
            } else if shown == Shown::Starred {
                (
                    "Nothing Starred".to_string(),
                    Some("Star what you want to find again"),
                )
            } else if feeds && shown.is_inbox() {
                ("No Feeds".to_string(), Some("Add a feed to start reading"))
            } else if is_view {
                ("No Messages".to_string(), None)
            } else if shown.is_inbox() {
                ("Inbox Zero".to_string(), None)
            } else if feeds {
                (
                    "No Feeds".to_string(),
                    Some("File feeds here from their menu"),
                )
            } else {
                ("No Messages".to_string(), None)
            };
            self.thread_empty.set_icon_name(Some(if query.is_empty() {
                shown.icon()
            } else {
                "edit-find-symbolic"
            }));
            self.thread_empty.set_title(&title);
            self.thread_empty.set_description(description);
            self.thread_empty.set_child(None::<&gtk::Widget>);
            // What the filter lets through may be further down.
            if self.pager.has_more() {
                let further = gtk::Button::builder()
                    .label("Look Further Back")
                    .halign(gtk::Align::Center)
                    .css_classes(["pill"])
                    .build();
                let w = Rc::downgrade(&self);
                further.connect_clicked(move |_| {
                    if let Some(w) = w.upgrade() {
                        w.load_threads(Load::More);
                    }
                });
                self.thread_empty.set_child(Some(&further));
            }
            // Without accounts, the first thing to do is add one.
            if self.accounts.borrow().is_empty() && query.is_empty() {
                self.thread_empty
                    .set_icon_name(Some("mail-unread-symbolic"));
                self.thread_empty.set_title("Welcome to Meron");
                self.thread_empty
                    .set_description(Some("Add a mail account to get started"));
                let add = gtk::Button::builder()
                    .label("Add Account…")
                    .action_name("win.add-account")
                    .halign(gtk::Align::Center)
                    .css_classes(["pill", "suggested-action"])
                    .build();
                let choices = gtk::Box::new(gtk::Orientation::Vertical, 12);
                choices.append(&add);
                if self.server().is_none() {
                    let server = gtk::Button::builder()
                        .label("Sign In to a Meron Server…")
                        .action_name("win.servers")
                        .halign(gtk::Align::Center)
                        .css_classes(["pill"])
                        .build();
                    choices.append(&server);
                }
                self.thread_empty.set_child(Some(&choices));
            }
            self.thread_stack
                .set_visible_child_name(if !threads.is_empty() {
                    "list"
                } else if waiting {
                    "loading"
                } else {
                    "empty"
                });
            *self.threads.borrow_mut() = threads;
        });
    }

    /// One page of a mail account's folder. The account's folders are read
    /// first, for the switcher and to find the folder holding a role; a role
    /// the account has no folder for gives no threads and `missing`.
    async fn load_account(
        self: Rc<Self>,
        account: &str,
        shown: &Shown,
        load: Load,
        params: Value,
    ) -> Result<Value, String> {
        let listed = self
            .core
            .call(
                "folders.list",
                json!({ "account": account, "refresh": load == Load::Fetch }),
            )
            .await?;
        let listed = listed["folders"].as_array().cloned().unwrap_or_default();
        let name = match shown {
            Shown::Own { name, .. } => Some(name.clone()),
            Shown::Role(folder) => folders::for_role(&listed, folder.role),
            Shown::Starred => None,
        };
        self.show_account_folders(account, listed);
        let Some(name) = name else {
            return Ok(json!({ "threads": [], "missing": true }));
        };
        let params = with_param(params, "account", json!(account));
        let params = with_param(params, "folder", json!(name));
        let params = with_param(params, "group", json!(true));
        let page = self.core.call("messages.recent", params).await?;
        Ok(with_param(page, "folder_name", json!(name)))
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
                    w.say(&format!("Couldn't check for messages: {err}"));
                    return;
                }
            }
            w.say("Checking for new messages…");
        });
        // The folder on screen may not be an inbox.
        if self.on_board() {
            self.clone().fetch_board();
        } else {
            self.clone().load_threads(Load::Fetch);
        }
    }

    /// Read the shown account's folders again for the switcher, as stored.
    fn reload_folders(self: Rc<Self>) {
        let Mailbox::Account { id, .. } = self.mailbox.borrow().clone() else {
            return;
        };
        glib::spawn_future_local(async move {
            let params = json!({ "account": id, "refresh": false });
            if let Ok(listed) = self.core.call("folders.list", params).await {
                let listed = listed["folders"].as_array().cloned().unwrap_or_default();
                self.show_account_folders(&id, listed);
            }
        });
    }

    /// Keep an account's folders for the switcher, while it is the one shown.
    fn show_account_folders(self: &Rc<Self>, account: &str, listed: Vec<Value>) {
        let current =
            matches!(&*self.mailbox.borrow(), Mailbox::Account { id, .. } if id == account);
        if !current {
            return;
        }
        let fresh = Some((account.to_string(), listed));
        if *self.account_folders.borrow() == fresh {
            return;
        }
        self.account_folders.replace(fresh);
        self.render_folders();
    }

    /// Fill the folder switcher: the folders every account has in the unified
    /// view, or the selected account's own as a tree, as in Meron. The folder
    /// shown is the selected row.
    fn render_folders(self: &Rc<Self>) {
        let mut rows: Vec<FolderLine> = Vec::new();
        self.new_folder
            .set_visible(matches!(&*self.mailbox.borrow(), Mailbox::Account { .. }));
        let is_view = matches!(&*self.mailbox.borrow(), Mailbox::View { .. });
        if let Some(list) = self
            .folder_list
            .ancestor(gtk::ScrolledWindow::static_type())
        {
            list.set_visible(!is_view);
        }
        while let Some(tool) = self.view_tools.first_child() {
            self.view_tools.remove(&tool);
        }
        match &*self.mailbox.borrow() {
            // It has no folders to switch to: what can be done with it is
            // here instead.
            Mailbox::View { id, .. } => {
                for (text, run) in self.view_choices(id) {
                    let tool = gtk::Button::builder()
                        .child(&label(text, &[]))
                        .css_classes(["flat"])
                        .build();
                    let popover = self.folder_popover.downgrade();
                    tool.connect_clicked(move |_| {
                        if let Some(popover) = popover.upgrade() {
                            popover.popdown();
                        }
                        run();
                    });
                    self.view_tools.append(&tool);
                }
            }
            Mailbox::Unified => {
                for folder in &FOLDERS {
                    rows.push((
                        0,
                        folder.label.to_string(),
                        folder.icon,
                        0,
                        Some(Shown::Role(folder)),
                        folder.label.to_string(),
                    ));
                }
                rows.insert(1, starred_row());
            }
            Mailbox::Account { id, .. } => {
                let account_folders = self.account_folders.borrow();
                let listed = account_folders
                    .as_ref()
                    .filter(|(account, _)| account == id)
                    .map(|(_, listed)| listed.as_slice())
                    .unwrap_or_default();
                for row in folders::tree(listed) {
                    let Some(folder) = &row.folder else {
                        rows.push((
                            row.depth,
                            row.leaf,
                            "folder-symbolic",
                            0,
                            None,
                            String::new(),
                        ));
                        continue;
                    };
                    let name = str_of(folder, "name");
                    let role = str_of(folder, "role");
                    // A role's folder is picked as the role, so it stays
                    // chosen going to another account; any other is the
                    // account's own.
                    let by_role = FOLDERS.iter().find(|known| {
                        known.role == role
                            && (role == "inbox"
                                || folders::for_role(listed, &role).as_deref() == Some(&name))
                    });
                    let shown = match by_role {
                        Some(known) => Shown::Role(known),
                        None => Shown::Own {
                            name,
                            leaf: row.leaf.clone(),
                        },
                    };
                    let path = match str_of(folder, "display_name") {
                        path if path.is_empty() => row.leaf.clone(),
                        path => path,
                    };
                    rows.push((
                        row.depth,
                        row.leaf,
                        by_role.map_or("folder-symbolic", |known| known.icon),
                        folder["unread"].as_u64().unwrap_or(0),
                        Some(shown),
                        path,
                    ));
                }
                if id != "local" {
                    rows.insert(rows.len().min(1), starred_row());
                }
            }
        }
        let current = self.folder.borrow().clone();
        self.folder_list.remove_all();
        let mut kept = Vec::with_capacity(rows.len());
        for (depth, leaf, icon, unread, shown, path) in rows {
            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row_box.set_margin_start(depth as i32 * 16);
            row_box.append(&gtk::Image::from_icon_name(icon));
            let name = label(&leaf, if shown.is_some() { &[] } else { &["dim-label"] });
            name.set_hexpand(true);
            name.set_max_width_chars(28);
            row_box.append(&name);
            if unread > 0 {
                row_box.append(&label(&unread.to_string(), &["caption", "dim-label"]));
            }
            if let Mailbox::Account { feeds, .. } = &*self.mailbox.borrow() {
                let account_folders = self.account_folders.borrow();
                let listed = account_folders
                    .as_ref()
                    .map(|(_, listed)| listed.as_slice())
                    .unwrap_or_default();
                let name = match &shown {
                    Some(Shown::Own { name, .. }) => Some(name.clone()),
                    Some(Shown::Role(known)) => folders::for_role(listed, known.role),
                    _ => None,
                };
                let folder = listed
                    .iter()
                    .find(|folder| Some(str_of(folder, "name")) == name);
                if let Some(folder) = folder {
                    row_box.append(&self.folder_menu(folder, *feeds));
                }
            }
            let row = gtk::ListBoxRow::builder()
                .child(&row_box)
                .activatable(shown.is_some())
                .selectable(shown.is_some())
                .tooltip_text(&path)
                .build();
            self.folder_list.append(&row);
            if shown.as_ref() == Some(&current) {
                self.folder_list.select_row(Some(&row));
            }
            kept.push(FolderRow {
                shown,
                path,
                depth,
                visible: true,
            });
        }
        self.folder_filter
            .set_visible(kept.len() > FOLDER_FILTER_FROM);
        *self.folder_rows.borrow_mut() = kept;
        filter_folders(&self.folder_rows, &self.folder_filter.text());
        self.folder_list.invalidate_filter();
    }

    /// The core couldn't fetch a folder: if the list waits on its first
    /// sync, it says so rather than spin on.
    fn sync_failed(&self, detail: &Value) {
        let failed = Some((str_of(detail, "account"), str_of(detail, "folder")));
        if *self.awaiting_sync.borrow() == failed
            && self.thread_stack.visible_child_name().as_deref() == Some("loading")
        {
            self.awaiting_sync.replace(None);
            self.thread_empty
                .set_icon_name(Some("network-error-symbolic"));
            self.thread_empty.set_title("Could Not Load Messages");
            self.thread_empty
                .set_description(Some(&str_of(detail, "message")));
            self.thread_empty.set_child(None::<&gtk::Widget>);
            self.thread_stack.set_visible_child_name("empty");
        }
    }

    /// A thread: avatar, sender and date, then subject and preview. Hovering
    /// swaps the date for quick actions, as in Meron's own list.
    /// Put `threads` in `list` in place of `shown`, what it held. The open
    /// thread stays selected, and the row the keyboard was on keeps focus, so
    /// a refresh as mail comes in doesn't throw the user off.
    fn fill_list(self: Rc<Self>, list: &gtk::ListBox, shown: &[Value], threads: &[Value]) -> usize {
        let focused = list
            .focus_child()
            .and_downcast::<gtk::ListBoxRow>()
            .and_then(|row| shown.get(row.index() as usize))
            .map(|thread| str_of(thread, "thread_id"));
        // Read on, it keeps the rows it has.
        let kept = if !shown.is_empty() && threads.len() > shown.len() && threads.starts_with(shown)
        {
            shown.len()
        } else {
            list.remove_all();
            0
        };
        let open = self.open_thread_id.borrow().clone();
        for thread in &threads[kept..] {
            let id = str_of(thread, "thread_id");
            let row = self.clone().thread_row(thread);
            list.append(&row);
            if open.as_deref() == Some(id.as_str()) {
                list.select_row(Some(&row));
            }
            if focused.as_deref() == Some(id.as_str()) {
                row.grab_focus();
            }
        }
        self.follow_picks(list, threads);
        kept
    }

    fn thread_row(self: Rc<Self>, thread: &Value) -> gtk::ListBoxRow {
        if chat_sources::is_chat(thread) {
            let row = self.chat_row(thread, false);
            return gtk::ListBoxRow::builder().child(&row).build();
        }
        let sender = thread_name(thread);
        let unread = thread["unread_count"].as_u64().unwrap_or(0);
        // Mail marks a starred thread with "starred"; a feed with
        // "has_starred_items" (any of its posts).
        let starred = thread["starred"].as_bool().unwrap_or(false)
            || thread["has_starred_items"].as_bool().unwrap_or(false);
        let bold: &[&str] = if unread > 0 { &["unread"] } else { &["read"] };

        let avatar = adw::Avatar::new(44, Some(&sender), true);
        if !is_feed_thread(thread) {
            self.picture(&avatar, &str_of(thread, "from_addr"));
        }
        avatar.set_valign(gtk::Align::Start);

        let name = label(&sender, bold);
        name.set_hexpand(true);
        let subject_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        // In a list of several accounts, whose it is.
        if (self.on_board() || !matches!(&*self.mailbox.borrow(), Mailbox::Account { .. }))
            && let Some(mark) = self.account_mark(&str_of(thread, "account_id"))
        {
            subject_line.append(&mark);
        }
        if starred {
            let star = gtk::Image::from_icon_name("starred-symbolic");
            star.add_css_class("star");
            subject_line.append(&star);
        }
        if thread["muted"] == true {
            subject_line.append(&chat_list::small_icon(
                "notifications-disabled-symbolic",
                "Muted",
            ));
        }
        // The second line is the subject, as in Meron. A feed thread's subject
        // is the feed's name, so it shows its latest post's title instead.
        let line = if is_feed_thread(thread) {
            "preview"
        } else {
            "subject"
        };
        let subject = label(&str_of(thread, line), bold);
        subject.set_hexpand(true);
        subject_line.append(&subject);
        for tag in mail_actions::tags_on(std::slice::from_ref(thread))
            .iter()
            .take(2)
        {
            subject_line.append(&mail_actions::tag_pill(tag));
        }
        if unread > 0 {
            let badge = gtk::Label::new(Some(&unread.to_string()));
            badge.add_css_class("count-badge");
            badge.set_valign(gtk::Align::Center);
            subject_line.append(&badge);
        }

        // The date, or on hover, actions for the thread.
        let date = label(
            &short_date(thread["date"].as_i64().unwrap_or(0)),
            &["caption", "dim-label"],
        );
        if unread > 0 {
            date.add_css_class("accent");
        }
        let is_feed = is_feed_thread(thread);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        if is_feed {
            let thread_id = str_of(thread, "thread_id");
            actions.append(&self.clone().action_button(
                if unread > 0 {
                    "mail-read-symbolic"
                } else {
                    "mail-unread-symbolic"
                },
                if unread > 0 {
                    "Mark as Read"
                } else {
                    "Mark as Unread"
                },
                "rss.markRead",
                json!({ "thread_id": thread_id, "seen": unread > 0 }),
            ));
            actions.append(&self.clone().action_button(
                if starred {
                    "starred-symbolic"
                } else {
                    "non-starred-symbolic"
                },
                if starred { "Unstar" } else { "Star" },
                "rss.markStarred",
                json!({ "thread_id": thread_id, "starred": !starred }),
            ));
        }
        let corner = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .hhomogeneous(false)
            .valign(gtk::Align::Start)
            .build();
        corner.add_named(&date, Some("date"));
        corner.add_named(&actions, Some("actions"));

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.append(&name);
        top.append(&corner);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_valign(gtk::Align::Center);
        text.append(&top);
        text.append(&subject_line);
        let preview = str_of(thread, "preview");
        if self.prefs.preview_line() && line != "preview" && !preview.is_empty() {
            text.append(&label(&preview, &["caption", "dim-label"]));
        }

        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        if self.prefs.avatars() {
            row_box.append(&avatar);
        }
        row_box.append(&text);
        let row = gtk::ListBoxRow::builder().child(&row_box).build();
        // A middle click opens the thread in a tab of its own, as in a browser.
        // (A double click keeps the following tab instead; see on_double_click.)
        let click = gtk::GestureClick::builder().button(2).build();
        let opener = self.clone();
        let opened = thread.clone();
        click.connect_pressed(move |_, _, _, _| {
            opener.clone().open_thread(opened.clone(), Target::NewTab);
        });
        row.add_controller(click);
        if is_feed {
            let hover = gtk::EventControllerMotion::new();
            let shown = corner.clone();
            hover.connect_enter(move |_, _, _| shown.set_visible_child_name("actions"));
            let hidden = corner.clone();
            hover.connect_leave(move |_| hidden.set_visible_child_name("date"));
            row.add_controller(hover);
        }
        row
    }

    /// A flat icon button that runs one core call, then refreshes the list.
    fn action_button(
        self: Rc<Self>,
        icon: &str,
        tooltip: &str,
        method: &'static str,
        params: Value,
    ) -> gtk::Button {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(tooltip));
        button.add_css_class("flat");
        button.add_css_class("circular");
        button.connect_clicked(move |_| {
            let this = self.clone();
            let params = params.clone();
            glib::spawn_future_local(async move {
                if let Err(err) = this.core.call(method, params).await {
                    this.toasts.add_toast(adw::Toast::new(&err));
                }
                this.reload_quiet();
            });
        });
        button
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
            let avatar = adw::Avatar::new(40, Some(&title), true);
            let heading = label(&title, &["title-3"]);
            let count = match posts.len() {
                1 => "1 post".to_string(),
                n => format!("{n} posts"),
            };
            let count = label(&count, &["caption", "dim-label"]);
            let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
            names.set_valign(gtk::Align::Center);
            names.append(&heading);
            names.append(&count);
            let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            header.append(&avatar);
            names.set_hexpand(true);
            header.append(&names);
            if thread["all_feeds"] != true {
                header.append(&self.feed_menu(&thread));
            }
            let cards = gtk::Box::new(gtk::Orientation::Vertical, 14);
            cards.append(&header);
            // The same column as a mail conversation's, on the left, and its
            // long posts fold the same way.
            let scroll = scrolled(&reader::readable(&cards, "conversation"));
            let (bodies, view) = fold::Bodies::new(&scroll, false);
            for post in &posts {
                cards.append(&self.clone().post_card(post, &bodies));
            }
            self.show(&thread_id, &view, &title, "mail-read-symbolic", target);

            // Opening a conversation reads it, as in Gmail.
            if thread["unread_count"].as_u64().unwrap_or(0) > 0 {
                let _ = self
                    .core
                    .call(
                        "rss.markRead",
                        json!({ "thread_id": thread_id, "seen": true }),
                    )
                    .await;
                self.reload_quiet();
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

    /// A window action without a target.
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
        self.drop_uploads();
        if self.updates.ends_sign_in() {
            // The server may take a moment.
            self.window.set_visible(false);
            let w = self.clone();
            glib::spawn_future_local(async move {
                w.finish_servers().await;
                w.leave();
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

    fn action(self: &Rc<Self>, name: &str, run: impl Fn(&Rc<Self>) + 'static) {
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
    fn add_actions(self: &Rc<Self>) {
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
                about.add_link("_Updates", updates::UPDATES_LINK);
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
        // over the rest) leaves its button unpressed too. Whether it stands
        // beside the rest decides which header carries the window buttons.
        let w = self.clone();
        self.side.connect_show_sidebar_notify(move |side| {
            if !side.shows_sidebar() && !w.panel().is_empty() {
                w.panel_action.set_state(&"".to_variant());
            }
            w.sync_window_buttons();
        });
        let w = self.clone();
        self.side
            .connect_collapsed_notify(move |_| w.sync_window_buttons());
        let w = self.clone();
        self.views
            .connect_visible_child_name_notify(move |_| w.sync_window_buttons());
        self.sync_window_buttons();
    }

    /// The strip shows which of mail, the board and the calendar is open:
    /// one row, or the calendar button, never both.
    fn sync_rail(&self) {
        let calendar = self.on_calendar();
        self.calendar_button.set_active(calendar);
        if calendar {
            self.mailboxes.unselect_all();
        } else {
            self.select_shown_mailbox();
        }
    }

    /// The close button belongs at the window's top right corner: on the
    /// side panel when it is open beside the rest, else on the view.
    fn sync_window_buttons(&self) {
        let beside = self.side.shows_sidebar() && !self.side.is_collapsed();
        // On the board they stay in its top bar, even with a conversation
        // open beside the columns, so they don't read as closing the pane.
        self.mail_header.set_show_end_title_buttons(!beside);
        self.board.header.set_show_end_title_buttons(!beside);
        self.chats.view.header.set_show_end_title_buttons(!beside);
        self.panels.full_header.set_show_end_title_buttons(!beside);
    }

    /// Redraw what is on screen after a change, without a spinner.
    fn reload_quiet(self: Rc<Self>) {
        if self.on_board() {
            self.load_board();
        } else {
            self.load_threads(Load::Quiet);
        }
    }

    /// Mail the core's watch on a folder brought in: shown at once, and told
    /// as a toast, or as a desktop notification while the window is away.
    fn new_mail(self: Rc<Self>, detail: &Value) {
        match arrival::alert(detail, self.window.is_active()) {
            Alert::None => {}
            Alert::Toast(text) => {
                // Folder names are the user's own, not markup.
                let toast = adw::Toast::new(&text);
                toast.set_use_markup(false);
                self.toasts.add_toast(toast);
            }
            // feature: app.notifications
            Alert::Notify { id, title, body } => {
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
                    app.send_notification(Some(&id), &notification);
                }
            }
        }
        self.mail_changed();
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
                self.load_board();
            } else if !searching {
                // Search results may hold mail found on the servers and not
                // stored; redrawing from the store would drop it.
                self.load_threads(Load::Quiet);
            } else {
                // The switcher still follows folders made or removed.
                self.reload_folders();
            }
        });
    }

    fn badge_seq(&self) -> u64 {
        let seq = self.badges_started.get() + 1;
        self.badges_started.set(seq);
        seq
    }

    /// Show counts asked for as `seq`, unless later ones are already shown.
    fn show_badges(self: &Rc<Self>, seq: u64, unreads: &Value) {
        if seq > self.badges_shown.get() {
            self.badges_shown.set(seq);
            self.render_mailboxes(unreads);
            self.count_boards();
        }
    }

    /// Recount the unread mail in the inboxes for the rail's badges.
    fn load_badges(self: Rc<Self>) {
        let seq = self.badge_seq();
        glib::spawn_future_local(async move {
            let params = json!({
                "limit": 50,
                "refresh": false,
                "query": "",
                "folder_role": FOLDERS[0].role,
                "scope": "folder",
            });
            if let Ok(result) = self.core.call("messages.unifiedRecent", params).await {
                self.show_badges(seq, &result["folder_unreads"]);
            }
        });
    }

    /// Whether the reading pane is on screen: in the mail view, or beside
    /// the board when a conversation is open there.
    fn reader_shown(&self) -> bool {
        match self.views.visible_child_name().as_deref() {
            Some("mail") => true,
            Some("board") => self.board.shows_reader(),
            _ => false,
        }
    }

    /// Show the next tab (or the previous one), going round at the ends.
    fn step_tab(&self, step: i32) {
        let count = self.tabs.n_pages();
        if !self.reader_shown() || count < 2 {
            return;
        }
        let at = self
            .tabs
            .selected_page()
            .map_or(0, |page| self.tabs.page_position(&page));
        let next = (at + step).rem_euclid(count);
        self.tabs.set_selected_page(&self.tabs.nth_page(next));
        self.inner.set_show_content(true);
    }

    /// Put a conversation in the preview tab, or in a new tab of its own.
    fn show(
        self: &Rc<Self>,
        thread_id: &str,
        content: &impl IsA<gtk::Widget>,
        title: &str,
        icon: &str,
        target: Target,
    ) {
        // Kept in a tab while it loaded, by an earlier open of it: shown
        // there, never twice.
        if let Some(page) = self.preview.kept(&self.tabs, thread_id) {
            self.settle(thread_id);
            self.preview.drop_pending(thread_id);
            self.tabs.set_selected_page(&page);
            self.reveal_reader();
            return;
        }
        let content = content.clone().upcast::<gtk::Widget>();
        let page = match target {
            Target::Current => {
                // A reply begun in the conversation it takes the place of.
                if let Some(page) = self.preview.page() {
                    self.leave_writing(&page.child());
                }
                let (page, kept) = self.preview.show(&self.tabs, thread_id, content);
                if kept {
                    self.settle(thread_id);
                }
                page
            }
            Target::NewTab => {
                // Kept in a tab now: a pick of it still loading, or a double
                // click on it, has nothing left to do.
                self.settle(thread_id);
                self.preview.drop_pending(thread_id);
                self.preview.open(&self.tabs, thread_id, content)
            }
        };
        page.set_title(title);
        page.set_icon(Some(&gtk::gio::ThemedIcon::new(icon)));
        self.set_tab_tooltip(&page);
        self.reveal_reader();
        self.mark_preview_tab();
    }

    /// A tab's title, and for the preview tab the hint that it follows the
    /// list, which mark_preview_tab goes by.
    fn set_tab_tooltip(&self, page: &adw::TabPage) {
        let title = glib::markup_escape_text(&page.title());
        if self.preview.page().as_ref() == Some(page) {
            page.set_tooltip(&format!("{title}\n{PREVIEW_HINT}"));
        } else {
            page.set_tooltip(&title);
        }
    }

    /// Keep the conversation a double click picked: its following tab becomes
    /// a kept one, now or as soon as the conversation has loaded.
    fn keep_thread(&self, thread_id: &str) {
        if !self.prefs.tabs() {
            return;
        }
        if let Some(page) = self.preview.keep_thread(&self.tabs, thread_id) {
            self.kept(&page);
        }
    }

    /// Turn the following tab into a kept one: it stays as it is, and the next
    /// pick in a list opens a new following tab.
    pub fn keep_current(&self) {
        match self.preview.keep() {
            Some(page) => self.kept(&page),
            None => *self.open_thread_id.borrow_mut() = None,
        }
    }

    fn kept(&self, page: &adw::TabPage) {
        self.settle(&page.keyword().unwrap_or_default());
        self.set_tab_tooltip(page);
        self.mark_preview_tab();
    }

    /// Whether a conversation that has just loaded is still to be shown: the
    /// pane was not closed with Esc meanwhile, and a pick for the preview tab
    /// was not overtaken by another.
    pub fn still_wanted(&self, thread_id: &str, target: Target, opened: u64) -> bool {
        self.pane_closes.get() == opened
            && (target == Target::NewTab
                || self.open_thread_id.borrow().as_deref() == Some(thread_id))
    }

    /// Going elsewhere, nothing still loading brings its view back.
    pub fn drop_loading(&self) {
        self.pane_closes.set(self.pane_closes.get() + 1);
        let shown = self.preview.page().and_then(|page| page.keyword());
        if self.open_thread_id.borrow().as_deref() != shown.as_deref() {
            self.drop_pick();
        }
    }

    /// Forget the pick being loaded, and a double click on it.
    fn drop_pick(&self) {
        if let Some(thread_id) = self.open_thread_id.take() {
            self.preview.drop_pending(&thread_id);
        }
    }

    /// Forget the pick being loaded once `thread_id` is shown for good, but
    /// not a later pick still on its way.
    fn settle(&self, thread_id: &str) {
        let mut open = self.open_thread_id.borrow_mut();
        if open.as_deref() == Some(thread_id) {
            *open = None;
        }
    }

    /// Whether `widget` is shown in the following tab.
    pub fn in_current_tab(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        self.preview
            .page()
            .is_some_and(|page| widget.is_ancestor(&page.child()))
    }

    /// Set the following tab's title in italics. The tab bar offers no style
    /// per tab, so its tab is found by the hint in its tooltip.
    fn mark_preview_tab(&self) {
        let bar = self.tab_bar.clone();
        glib::idle_add_local_once(move || {
            let mut stack = vec![bar.upcast::<gtk::Widget>()];
            while let Some(widget) = stack.pop() {
                if widget.css_name() == "tab" {
                    let preview = widget
                        .tooltip_markup()
                        .is_some_and(|tip| tip.ends_with(PREVIEW_HINT));
                    if preview {
                        widget.add_css_class("preview");
                    } else {
                        widget.remove_css_class("preview");
                    }
                    continue;
                }
                let mut child = widget.first_child();
                while let Some(next) = child {
                    child = next.next_sibling();
                    stack.push(next);
                }
            }
        });
    }

    fn open_tab(
        self: &Rc<Self>,
        content: &impl IsA<gtk::Widget>,
        title: &str,
        icon: &str,
    ) -> adw::TabPage {
        let page = self.tabs.append(content);
        page.set_title(title);
        page.set_tooltip(&glib::markup_escape_text(title));
        page.set_icon(Some(&gtk::gio::ThemedIcon::new(icon)));
        self.tabs.set_selected_page(&page);
        self.reveal_reader();
        page
    }

    /// A tab that gets content is always seen: the calendar makes way for the
    /// view it replaced, the chats for the mail, and on the board the reading
    /// pane opens.
    fn reveal_reader(self: &Rc<Self>) {
        if self.on_calendar() {
            self.leave_full_calendar();
        }
        if self.on_chats() {
            self.show_board(false);
        }
        self.inner.set_show_content(true);
        self.board.show_reader(true);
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

        let avatar = adw::Avatar::new(36, Some(&author), true);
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
        read.set_tooltip_text(Some("Open in New Tab"));
        read.add_css_class("flat");
        read.add_css_class("circular");
        read.set_valign(gtk::Align::Center);
        let this = self.clone();
        let full = post.clone();
        let tab_title = title.clone();
        read.connect_clicked(move |_| {
            this.open_tab(&post_view(&full), &tab_title, "text-x-generic-symbolic");
        });
        head.append(&read);
        let link = str_of(post, "link");
        if !link.is_empty() {
            let browser = gtk::Button::from_icon_name("web-browser-symbolic");
            browser.set_tooltip_text(Some("Open in Browser"));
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

#[derive(Clone, Copy, PartialEq)]
enum Load {
    /// Show what is stored, with a spinner meanwhile.
    Show,
    /// Ask the core to fetch from the servers first; the list stays up.
    Fetch,
    /// Redraw from what is stored, without a spinner.
    Quiet,
    /// Read on at the end of the list.
    More,
}

fn placeholder() -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name("mail-read-symbolic")
        .title("No Conversation Selected")
        .build()
}

/// One post in full, rendered by WebKitGTK. Links open in the default browser.
fn post_view(post: &Value) -> webkit::WebView {
    let web = webkit::WebView::new();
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
    web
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

thread_local!(static TOOLS: RefCell<Vec<(&'static str, glib::WeakRef<gtk::ToggleButton>)>> =
    const { RefCell::new(Vec::new()) });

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

/// The buttons at the top right, as in Meron: Contacts, the calendar and
/// Tasks each show or hide the side panel, then the main menu. Each view has
/// its own set; the panel's state keeps them in step.
fn tools(menu: &gio::Menu, primary: bool) -> gtk::Box {
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tools.set_valign(gtk::Align::Center);
    for (icon, tooltip, panel) in [
        ("system-users-symbolic", "Contacts", "contacts"),
        ("x-office-calendar-symbolic", "Calendar", "calendar"),
        ("checkbox-checked-symbolic", "Tasks", "tasks"),
    ] {
        let button = gtk::ToggleButton::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .build();
        button.add_css_class("flat");
        button.set_action_name(Some("win.panel"));
        button.set_action_target_value(Some(&panel.to_variant()));
        TOOLS.with_borrow_mut(|tools| tools.push((panel, button.downgrade())));
        tools.append(&button);
    }
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Main Menu")
        .menu_model(menu)
        .primary(primary)
        .build();
    menu_button.add_css_class("flat");
    tools.append(&menu_button);
    tools
}

/// Meron's quick menu, the GNOME way: what to add or open, then the app's
/// own entries at the bottom.
/// The mail list and the reading pane share a divider that can be dragged to
/// give either more room, as in Meron. libadwaita's split view has no such
/// handle, so a thin one sits over the edge between them; it fixes the list's
/// width where it is let go. Folded into one pane, there is nothing to drag.
fn resizable(split: &adw::NavigationSplitView, list: &adw::NavigationPage) -> gtk::Overlay {
    const GRIP: i32 = 8;
    const LIST_RANGE: (f64, f64) = (260.0, 720.0);
    const READER_MIN: f64 = 360.0;
    let handle = gtk::Box::builder().width_request(GRIP).build();
    handle.set_cursor_from_name(Some("col-resize"));
    split
        .bind_property("collapsed", &handle, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    let overlay = gtk::Overlay::builder().child(split).build();
    overlay.add_overlay(&handle);
    let edge = list.clone();
    overlay.connect_get_child_position(move |overlay, _| {
        let x = edge.width() - GRIP / 2;
        Some(gtk::gdk::Rectangle::new(x, 0, GRIP, overlay.height()))
    });

    // On the overlay, which stays put while the edge moves with the drag.
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let start = std::rc::Rc::new(std::cell::Cell::new(0.0));
    let (from, grip, list) = (start.clone(), handle.clone(), list.clone());
    drag.connect_drag_begin(move |gesture, x, _| {
        let edge = list.width() as f64;
        if !grip.is_visible() || (x - edge).abs() > GRIP as f64 {
            gesture.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        gesture.set_state(gtk::EventSequenceState::Claimed);
        from.set(edge);
    });
    let split = split.clone();
    drag.connect_drag_update(move |_, dx, _| {
        let room = split.width() as f64 - READER_MIN;
        let width =
            (start.get() + dx).clamp(LIST_RANGE.0, LIST_RANGE.1.min(room).max(LIST_RANGE.0));
        split.set_min_sidebar_width(width);
        split.set_max_sidebar_width(width);
    });
    overlay.add_controller(drag);
    overlay
}

/// The last line of the following tab's tooltip.
const PREVIEW_HINT: &str = "Follows the selection in the list";

/// Call `then` with the index of a row double-clicked in `list`.
pub fn on_double_click(list: &gtk::ListBox, then: impl Fn(usize) + 'static) {
    let click = gtk::GestureClick::new();
    let rows = list.downgrade();
    click.connect_pressed(move |_, presses, _, y| {
        if presses == 2
            && let Some(rows) = rows.upgrade()
            && let Some(row) = rows.row_at_y(y as i32)
        {
            then(row.index() as usize);
        }
    });
    list.add_controller(click);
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

fn app_version() -> String {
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
    if let Some(comments) = info["comments"].as_str() {
        about.set_comments(comments);
    }
    let constants: Value = serde_json::from_str(include_str!(concat!(
        env!("MERON_DIR"),
        "/meron-core/src/app/constants.json"
    )))
    .expect("constants.json is valid JSON");
    let labels: Value =
        serde_json::from_str(include_str!(concat!(env!("MERON_DIR"), "/locales/en.json")))
            .expect("en.json is valid JSON");
    about.add_link("_Source Code", &str_of(&constants, "source_url"));
    for link in constants["donate"].as_array().into_iter().flatten() {
        let id = str_of(link, "id");
        let label = labels[format!("about.{id}")]
            .as_str()
            .unwrap_or(&id)
            .to_string();
        about.add_link(
            &format!(
                "{} ({label})",
                labels["about.donate"].as_str().unwrap_or("Donate")
            ),
            &str_of(link, "url"),
        );
    }
    about
}

fn main_menu() -> gio::Menu {
    let add = gio::Menu::new();
    add.append(Some("Add Account…"), Some("win.add-account"));
    add.append(Some("New Smart Folder…"), Some("win.new-view"));
    add.append(Some("New Board…"), Some("win.new-board"));
    add.append(Some("Open Message File…"), Some("win.open-eml"));
    add.append(Some("Sync Mailboxes"), Some("win.sync"));
    let app = gio::Menu::new();
    app.append(Some("Command Palette"), Some("win.palette"));
    app.append(Some("Preferences"), Some("win.preferences"));
    app.append(Some("Meron Servers"), Some("win.servers"));
    app.append(Some("Keyboard Shortcuts"), Some("win.shortcuts"));
    app.append(Some("What's New"), Some("win.whats-new"));
    // Left out where the app has no say in its updates (see wire_updates).
    let updates = gio::MenuItem::new(Some("Check for Updates"), Some("win.updates"));
    updates.set_attribute_value("hidden-when", Some(&"action-missing".to_variant()));
    app.append_item(&updates);
    app.append(Some("About Meron"), Some("win.about"));
    app.append(Some("Quit"), Some("win.quit"));
    let menu = gio::Menu::new();
    menu.append_section(None, &add);
    menu.append_section(None, &app);
    menu
}

/// A mailbox in the icon strip: just its icon, the name as tooltip, and the
/// unread count as a badge on the corner.
fn mailbox_row(icon: &impl IsA<gtk::Widget>, title: &str, unread: u64) -> gtk::ListBoxRow {
    let overlay = gtk::Overlay::new();
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    slot.set_size_request(40, 40);
    slot.set_halign(gtk::Align::Center);
    slot.append(icon);
    icon.set_hexpand(true);
    overlay.set_child(Some(&slot));
    if unread > 0 {
        let badge = gtk::Label::new(Some(&if unread > 99 {
            "99+".to_string()
        } else {
            unread.to_string()
        }));
        badge.add_css_class("rail-badge");
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);
        overlay.add_overlay(&badge);
    }
    let tooltip = if unread > 0 {
        format!("{title} ({unread} unread)")
    } else {
        title.to_string()
    };
    gtk::ListBoxRow::builder()
        .child(&overlay)
        .tooltip_text(tooltip)
        .build()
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

/// The list as `now` has it, with the conversation `open` where `before` had
/// it, should it be gone: it no longer is what `filter` lets through.
fn keeping(before: &[Value], mut now: Vec<Value>, open: &str, filter: board::Filter) -> Vec<Value> {
    let is_open = |thread: &Value| str_of(thread, "thread_id") == open;
    if !now.iter().any(is_open)
        && let Some(at) = before.iter().position(is_open)
    {
        let mut thread = before[at].clone();
        match filter {
            board::Filter::Unread => thread["unread_count"] = json!(0),
            board::Filter::Starred => {
                thread["starred"] = json!(false);
                thread["has_starred_items"] = json!(false);
            }
            board::Filter::All => {}
        }
        now.insert(at.min(now.len()), thread);
    }
    now
}

/// The menu beside the list's title: which conversations it shows.
fn list_filter_button() -> gtk::MenuButton {
    let which = gio::Menu::new();
    for (text, name) in [("All", ""), ("Unread", "unread"), ("Starred", "starred")] {
        let item = gio::MenuItem::new(Some(text), None);
        item.set_action_and_target_value(Some("win.list-filter"), Some(&name.to_variant()));
        which.append_item(&item);
    }
    let files = gio::Menu::new();
    files.append(Some("Has Attachment"), Some("win.list-attachments"));
    let menu = gio::Menu::new();
    menu.append_section(None, &which);
    menu.append_section(None, &files);
    gtk::MenuButton::builder()
        .icon_name("view-more-horizontal-symbolic")
        .tooltip_text("Filter")
        .menu_model(&menu)
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .margin_end(6)
        .build()
}

fn starred_row() -> FolderLine {
    (
        0,
        Shown::Starred.label().to_string(),
        Shown::Starred.icon(),
        0,
        Some(Shown::Starred),
        Shown::Starred.label().to_string(),
    )
}

/// Whether a thread is a feed, or all of an account's feeds as one.
fn is_feed_thread(thread: &Value) -> bool {
    // Mail has no such field; all feeds as one have it empty.
    thread["feed_url"].is_string()
}

/// Whom a thread is with, or the feed it is.
fn thread_name(thread: &Value) -> String {
    if thread["all_feeds"] == true {
        return "All Articles".to_string();
    }
    let name = str_of(thread, "from_name");
    if name.is_empty() {
        str_of(thread, "from_addr")
    } else {
        name
    }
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

/// "14:05" today, "Mon" this week, "3 Dec" this year, else "3 Dec 2025".
fn short_date(unix: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(when) = Local.timestamp_opt(unix, 0).single() else {
        return String::new();
    };
    let now = Local::now();
    let days = (now.date_naive() - when.date_naive()).num_days();
    if days == 0 {
        when.format("%H:%M").to_string()
    } else if (1..7).contains(&days) {
        when.format("%a").to_string()
    } else if when.year() == now.year() {
        when.format("%-d %b").to_string()
    } else {
        when.format("%-d %b %Y").to_string()
    }
}

/// "Sat, 5 Dec, 14:05".
fn long_date(unix: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| when.format("%a, %-d %b, %H:%M").to_string())
        .unwrap_or_default()
}
