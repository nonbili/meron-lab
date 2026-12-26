//! The Settings dialog: a sidebar of sections, boards and accounts beside the
//! chosen page, matching Meron's Settings dialog in native libadwaita widgets.

use super::chats::service_name;
use super::{Window, ask, is_feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Handle to the open Settings dialog, passed to pages and subpage openers.
#[derive(Clone)]
pub struct SettingsDialog {
    inner: Rc<SettingsInner>,
}

#[derive(Clone)]
pub struct WeakSettingsDialog {
    inner: Weak<SettingsInner>,
}

type SelectFn = Rc<dyn Fn(&str, bool, bool)>;
type AddFn = Rc<dyn Fn(&gtk::Button)>;
type LeaveFn = Box<dyn FnOnce()>;
type NavButtons = Rc<RefCell<Vec<(String, glib::WeakRef<gtk::Button>)>>>;

struct SettingsInner {
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,
    nav: adw::NavigationView,
    active_id: RefCell<String>,
    select: RefCell<Option<SelectFn>>,
    rebuild_sidebar: RefCell<Option<Rc<dyn Fn()>>>,
    on_leave: RefCell<Vec<LeaveFn>>,
    on_accounts_refresh: RefCell<Option<Rc<dyn Fn()>>>,
}

impl SettingsDialog {
    pub fn as_dialog(&self) -> &adw::Dialog {
        &self.inner.dialog
    }

    pub fn toasts(&self) -> &adw::ToastOverlay {
        &self.inner.toasts
    }

    pub fn push_subpage(&self, page: &adw::NavigationPage) {
        self.inner.nav.push(page);
    }

    pub fn pop_subpage_if(&self, page: &adw::NavigationPage) {
        if self.inner.nav.visible_page().as_ref() == Some(page) {
            self.inner.nav.pop();
        }
    }

    pub fn close(&self) {
        self.inner.dialog.close();
    }

    /// Run `f` when the user leaves the current page or closes Settings.
    pub fn on_page_leave(&self, f: impl FnOnce() + 'static) {
        self.inner.on_leave.borrow_mut().push(Box::new(f));
    }

    /// Run `f` when `sub` is popped from the navigation stack or when Settings
    /// leaves the page / closes. Avoids relying on `hidden`, which can fire
    /// when `NavigationSplitView` collapses or expands.
    pub fn on_subpage_popped(&self, sub: &adw::NavigationPage, f: impl FnOnce() + 'static) {
        let cb = Rc::new(RefCell::new(Some(Box::new(f) as LeaveFn)));
        let popped_cb = cb.clone();
        let target = sub.downgrade();
        let handler_id = Rc::new(RefCell::new(None::<glib::SignalHandlerId>));
        let nav_weak = self.inner.nav.downgrade();
        let id_ref = handler_id.clone();
        let sig = self.inner.nav.connect_popped(move |_, page| {
            if target.upgrade().as_ref() == Some(page) {
                if let Some(f) = popped_cb.take() {
                    f();
                }
                if let (Some(nav), Some(sig)) = (nav_weak.upgrade(), id_ref.take()) {
                    nav.disconnect(sig);
                }
            }
        });
        handler_id.replace(Some(sig));
        let nav_weak = self.inner.nav.downgrade();
        self.on_page_leave(move || {
            if let (Some(nav), Some(sig)) = (nav_weak.upgrade(), handler_id.take()) {
                nav.disconnect(sig);
            }
            if let Some(f) = cb.take() {
                f();
            }
        });
    }

    /// Run `f` whenever accounts are reloaded while this page is open.
    pub fn on_accounts_refresh(&self, f: Rc<dyn Fn()>) {
        self.inner.on_accounts_refresh.replace(Some(f));
    }

    pub fn select(&self, id: &str) {
        let cb = self.inner.select.borrow().clone();
        if let Some(cb) = cb {
            cb(id, false, true);
        }
    }

    /// Rebuild `id` only if it is currently the active page (without pulling
    /// narrow windows away from the sidebar).
    pub fn refresh_if_showing(&self, id: &str) {
        if *self.inner.active_id.borrow() == id {
            let cb = self.inner.select.borrow().clone();
            if let Some(cb) = cb {
                cb(id, true, false);
            }
        }
    }

    /// Return to General only if `id` is still the active page (without pulling
    /// narrow windows away from the sidebar).
    pub fn leave_if_showing(&self, id: &str) {
        if *self.inner.active_id.borrow() == id {
            let cb = self.inner.select.borrow().clone();
            if let Some(cb) = cb {
                cb("general", false, false);
            }
        }
    }

    /// Update the title of the current root navigation page (e.g. after rename).
    pub fn set_current_title(&self, title: &str) {
        let stack = self.inner.nav.navigation_stack();
        if let Some(root) = stack
            .item(0)
            .and_then(|obj| obj.downcast::<adw::NavigationPage>().ok())
        {
            root.set_title(title);
        }
    }

    pub fn rebuild_sidebar(&self) {
        let cb = self.inner.rebuild_sidebar.borrow().clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    pub fn downgrade(&self) -> WeakSettingsDialog {
        WeakSettingsDialog {
            inner: Rc::downgrade(&self.inner),
        }
    }

    fn drain_on_leave(&self) {
        self.inner.on_accounts_refresh.take();
        let callbacks: Vec<LeaveFn> = self.inner.on_leave.borrow_mut().drain(..).collect();
        for cb in callbacks {
            cb();
        }
    }
}

impl WeakSettingsDialog {
    pub fn upgrade(&self) -> Option<SettingsDialog> {
        self.inner.upgrade().map(|inner| SettingsDialog { inner })
    }
}

const ADVANCED_PAGES: [&str; 3] = ["sync", "servers", "mcp"];

/// Static search index of settings across all pages, matching Meron desktop's
/// settings search.
const SETTINGS_INDEX: &[(&str, &str, &str, &str)] = &[
    // (page_id, page_title, setting_title, keywords)
    (
        "general",
        "General",
        "Theme",
        "appearance dark light system color",
    ),
    (
        "general",
        "General",
        "Show Sender Avatars",
        "gravatar duckduckgo pictures images photos",
    ),
    (
        "general",
        "General",
        "Show Avatars in Message Lists",
        "compact density rows thread avatars",
    ),
    ("general", "General", "Preview Line", "snippet thread list"),
    (
        "general",
        "General",
        "Monochrome Tray Icon",
        "tray icon monochrome dark light",
    ),
    (
        "general",
        "General",
        "Quiet Hours",
        "notifications do not disturb mute schedule",
    ),
    (
        "general",
        "General",
        "Sidebar",
        "unified inbox calendar unread counts badges accounts",
    ),
    ("general", "General", "Proxy", "network socks http"),
    (
        "general",
        "General",
        "Keyboard Shortcuts",
        "hotkeys keys bindings",
    ),
    (
        "general",
        "General",
        "Run in the Background",
        "tray close quit",
    ),
    (
        "general",
        "General",
        "Check for Updates",
        "auto update release",
    ),
    (
        "general",
        "General",
        "Backup & Restore",
        "export import accounts",
    ),
    ("general", "General", "Cache & Storage", "clear disk space"),
    ("general", "General", "Log", "troubleshooting debug sync"),
    (
        "messages",
        "Messages",
        "Conversation Layout",
        "chat traditional bubbles stack",
    ),
    (
        "messages",
        "Messages",
        "Mark as Read After",
        "delay seconds immediately never",
    ),
    (
        "messages",
        "Messages",
        "Several Conversation Tabs",
        "tabs open",
    ),
    (
        "messages",
        "Messages",
        "Long Messages",
        "fold scroll full collapse",
    ),
    (
        "messages",
        "Messages",
        "Dark Message Bodies",
        "dark mode html email",
    ),
    (
        "messages",
        "Messages",
        "Fit Wide Messages",
        "shrink zoom width",
    ),
    (
        "messages",
        "Messages",
        "Bottom of Conversation",
        "footer reply box actions",
    ),
    (
        "messages",
        "Messages",
        "Conversation Toolbar",
        "top buttons archive delete star",
    ),
    (
        "messages",
        "Messages",
        "Message Text Size",
        "font scale typography zoom",
    ),
    (
        "messages",
        "Messages",
        "Message Font",
        "typography family serif monospace",
    ),
    (
        "messages",
        "Messages",
        "Translation",
        "meronpan language translate",
    ),
    (
        "messages",
        "Messages",
        "Detect One-Time Codes",
        "otp 2fa verification privacy",
    ),
    (
        "messages",
        "Messages",
        "Remote Content",
        "remote images trusted senders privacy",
    ),
    (
        "composer",
        "Composer",
        "Quote Original in Replies",
        "reply writing",
    ),
    (
        "composer",
        "Composer",
        "Send Quick Replies With",
        "enter ctrl shortcut",
    ),
    (
        "composer",
        "Composer",
        "Suggest Recipients From",
        "autocomplete contacts writing",
    ),
    (
        "rules",
        "Rules",
        "Mail Rules",
        "filters automatic move tag archive",
    ),
    (
        "calendars",
        "Calendars & Tasks",
        "Calendar & Tasks",
        "caldav google events reminders week numbers invites",
    ),
    (
        "contacts",
        "Contacts",
        "Address Books",
        "carddav google import export contacts",
    ),
    (
        "encryption",
        "Encryption",
        "OpenPGP Keys",
        "pgp encrypt sign keyserver",
    ),
    (
        "sync",
        "Sync",
        "Device Sync",
        "devices join code webdav folder",
    ),
    (
        "servers",
        "Meron Servers",
        "Meron Servers",
        "server profile switch sign in",
    ),
    (
        "mcp",
        "AI Assistants",
        "AI Assistants (MCP)",
        "mcp clients claude port",
    ),
];

#[derive(PartialEq)]
struct SidebarSnapshot {
    has_contacts: bool,
    has_pgp: bool,
    has_sync: bool,
    has_mcp: bool,
    offers_feeds: bool,
    can_add_local: bool,
    boards: Vec<(String, String, String, bool)>,
    accounts: Vec<(String, String, bool, String, bool, String)>,
    chats: Vec<(String, String, bool, String)>,
    chat_services: Vec<String>,
}

/// Fields of a chat account that affect its settings page header/actions.
#[derive(PartialEq)]
struct ChatPageState {
    name: String,
    avatar: String,
    signed_out: bool,
    problem: String,
    trust: String,
    locked: bool,
}

fn chat_page_state(account: &Value) -> ChatPageState {
    ChatPageState {
        name: str_of(account, "name"),
        avatar: str_of(account, "avatar"),
        signed_out: account["signed_out"] == true,
        problem: str_of(account, "problem"),
        trust: str_of(account, "trust"),
        locked: account["locked"] == true,
    }
}

fn sidebar_snapshot(w: &Window) -> SidebarSnapshot {
    let boards = w
        .board
        .boards
        .borrow()
        .iter()
        .map(|b| {
            let url = str_of(b, "avatarUrl");
            let ready = !url.is_empty() && w.has_kept_picture(&url);
            (str_of(b, "id"), str_of(b, "name"), url, ready)
        })
        .collect();
    let accounts = w
        .accounts
        .borrow()
        .iter()
        .map(|a| {
            let url = str_of(a, "avatar_url");
            let ready = !url.is_empty() && w.has_kept_picture(&url);
            (
                str_of(a, "id"),
                account_label(a),
                a["needs_reconnect"] == true,
                url,
                ready,
                str_of(a, "color"),
            )
        })
        .collect();
    let mut chat_list = w.chats.accounts.borrow().clone();
    let saved_order = w.prefs.list(crate::rail_order::ORDER);
    chat_list.sort_by_key(|a| {
        let id = str_of(a, "id");
        saved_order
            .iter()
            .position(|x| x == &id)
            .unwrap_or(usize::MAX)
    });
    let chats = chat_list
        .iter()
        .map(|a| {
            (
                str_of(a, "id"),
                chat_account_label(a),
                a["signed_out"] == true,
                str_of(a, "avatar"),
            )
        })
        .collect();
    SidebarSnapshot {
        has_contacts: w.has_contacts_settings(),
        has_pgp: w.core.offers("pgp.account.state"),
        has_sync: w.core.offers("sync.status"),
        has_mcp: w.server().is_none(),
        offers_feeds: w.core.offers("account.addRss"),
        can_add_local: !w.has_local_folders() && w.core.offers("account.addLocal"),
        boards,
        accounts,
        chats,
        chat_services: w.chats.services.borrow().clone(),
    }
}

fn normalize_page(page: &str) -> &str {
    match page {
        "" => "general",
        "writing" => "composer",
        "assistants" => "mcp",
        other => other,
    }
}

fn account_label(account: &Value) -> String {
    for key in ["display_name", "email", "id"] {
        let val = str_of(account, key);
        if !val.trim().is_empty() {
            return val;
        }
    }
    String::new()
}

fn chat_account_label(account: &Value) -> String {
    for key in ["name", "handle"] {
        let val = str_of(account, key);
        if !val.trim().is_empty() {
            return val;
        }
    }
    let service = str_of(account, "service");
    if !service.is_empty() {
        return service_name(&service).to_string();
    }
    str_of(account, "id")
}

/// A sidebar navigation button with an icon (or widget) and label.
fn nav_button(prefix: &impl IsA<gtk::Widget>, title: &str, warning: bool) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.append(prefix);
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    row.append(&label);
    if warning {
        let icon = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .pixel_size(14)
            .css_classes(["warning"])
            .build();
        row.append(&icon);
    }
    gtk::Button::builder()
        .child(&row)
        .css_classes(["flat", "settings-nav-item"])
        .build()
}

fn icon_nav_button(icon_name: &str, title: &str) -> gtk::Button {
    let icon = gtk::Image::builder()
        .icon_name(icon_name)
        .pixel_size(16)
        .build();
    nav_button(&icon, title, false)
}

/// A group header in the sidebar, with an optional "+" button on the right.
fn group_header(title: &str, add_tooltip: Option<&str>, on_add: Option<AddFn>) -> gtk::Box {
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    header.add_css_class("settings-group-header");
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["caption-heading", "dim-label"])
        .build();
    header.append(&label);
    if let Some(on_add) = on_add {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(add_tooltip.unwrap_or("Add"))
            .css_classes(["flat", "circular", "settings-group-add"])
            .build();
        add.connect_clicked(move |btn| on_add(btn));
        header.append(&add);
    }
    header
}

fn empty_hint(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(["caption", "dim-label", "settings-empty-hint"])
        .build()
}

fn wrap_page(title: &str, page: &adw::PreferencesPage) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(page));
    adw::NavigationPage::builder()
        .title(title)
        .child(&view)
        .build()
}

impl Window {
    /// Whether the Contacts settings page has anything to show.
    pub fn has_contacts_settings(&self) -> bool {
        self.core.offers("carddav.contacts") || self.core.offers("carddav.add")
    }

    /// Whether the Settings dialog is currently open.
    pub fn settings_open(&self) -> bool {
        self.settings_dialog
            .borrow()
            .as_ref()
            .and_then(|d| d.upgrade())
            .is_some()
    }

    /// Open the Settings dialog on `shown_page` (or "general" when empty).
    /// If Settings is already open, reuse it instead of stacking a second one.
    pub fn preferences_on(self: &Rc<Self>, shown_page: &str) {
        if let Some(open) = self
            .settings_dialog
            .borrow()
            .as_ref()
            .and_then(|d| d.upgrade())
        {
            if !shown_page.is_empty() {
                open.select(shown_page);
            }
            return;
        }
        let dialog = adw::Dialog::builder()
            .title("Settings")
            .content_width(920)
            .content_height(740)
            .width_request(360)
            .height_request(240)
            .build();
        let toasts = adw::ToastOverlay::new();
        let nav = adw::NavigationView::new();
        let split = adw::NavigationSplitView::builder()
            .min_sidebar_width(210.0)
            .max_sidebar_width(260.0)
            .sidebar_width_fraction(0.26)
            .build();

        // Collapse to single-pane navigation on narrow windows.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            640.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        dialog.add_breakpoint(narrow);

        let settings = SettingsDialog {
            inner: Rc::new(SettingsInner {
                dialog: dialog.clone(),
                toasts: toasts.clone(),
                nav: nav.clone(),
                active_id: RefCell::new(String::new()),
                select: RefCell::default(),
                rebuild_sidebar: RefCell::default(),
                on_leave: RefCell::default(),
                on_accounts_refresh: RefCell::default(),
            }),
        };

        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search settings…")
            .css_classes(["settings-search"])
            .build();
        let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        sidebar_box.add_css_class("settings-sidebar");
        let results_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        results_box.add_css_class("settings-sidebar");
        results_box.set_visible(false);

        let sidebar_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_content.append(&search);
        sidebar_content.append(&sidebar_box);
        sidebar_content.append(&results_box);

        // Keep the sidebar insensitive while a subpage (e.g. rule editor or
        // shortcuts) is pushed, so clicking another section can't silently drop it.
        {
            let sidebar = sidebar_content.downgrade();
            nav.connect_pushed(move |nav| {
                if let Some(sidebar) = sidebar.upgrade() {
                    sidebar.set_sensitive(nav.navigation_stack().n_items() <= 1);
                }
            });
            let sidebar = sidebar_content.downgrade();
            nav.connect_popped(move |nav, _| {
                if let Some(sidebar) = sidebar.upgrade() {
                    sidebar.set_sensitive(nav.navigation_stack().n_items() <= 1);
                }
            });
        }

        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&sidebar_content)
            .build();
        let sidebar_toolbar = adw::ToolbarView::new();
        sidebar_toolbar.add_top_bar(&adw::HeaderBar::new());
        sidebar_toolbar.set_content(Some(&sidebar_scroll));
        let sidebar_page = adw::NavigationPage::builder()
            .title("Settings")
            .child(&sidebar_toolbar)
            .build();

        let content_page = adw::NavigationPage::builder()
            .title("Settings")
            .child(&nav)
            .build();
        split.set_sidebar(Some(&sidebar_page));
        split.set_content(Some(&content_page));
        toasts.set_child(Some(&split));
        dialog.set_child(Some(&toasts));

        // Hold nav buttons weakly to avoid a reference cycle through click closures.
        let nav_buttons: NavButtons = Rc::default();
        let advanced_open = Rc::new(Cell::new(false));
        let advanced_revealer: Rc<RefCell<Option<glib::WeakRef<gtk::Revealer>>>> = Rc::default();
        let advanced_chevron: Rc<RefCell<Option<glib::WeakRef<gtk::Image>>>> = Rc::default();
        let last_snapshot: Rc<RefCell<Option<SidebarSnapshot>>> = Rc::default();
        let last_chat_state: Rc<RefCell<Option<(String, ChatPageState)>>> = Rc::default();

        let update_active_styles: Rc<dyn Fn(&str)> = {
            let nav_buttons = nav_buttons.clone();
            let advanced_open = advanced_open.clone();
            let advanced_revealer = advanced_revealer.clone();
            let advanced_chevron = advanced_chevron.clone();
            Rc::new(move |id: &str| {
                if ADVANCED_PAGES.contains(&id) {
                    advanced_open.set(true);
                    if let Some(rev) = advanced_revealer
                        .borrow()
                        .as_ref()
                        .and_then(|r| r.upgrade())
                    {
                        rev.set_reveal_child(true);
                    }
                    if let Some(chev) = advanced_chevron.borrow().as_ref().and_then(|c| c.upgrade())
                    {
                        chev.set_icon_name(Some("pan-down-symbolic"));
                    }
                }
                for (item_id, weak_btn) in nav_buttons.borrow().iter() {
                    if let Some(btn) = weak_btn.upgrade() {
                        if item_id == id {
                            btn.add_css_class("active");
                        } else {
                            btn.remove_css_class("active");
                        }
                    }
                }
            })
        };

        let select_fn: SelectFn = {
            let w = Rc::downgrade(self);
            let settings = settings.downgrade();
            let update_active_styles = update_active_styles.clone();
            let split = split.downgrade();
            let last_chat_state = last_chat_state.clone();
            Rc::new(move |raw_id: &str, force: bool, reveal_content: bool| {
                let (Some(w), Some(settings)) = (w.upgrade(), settings.upgrade()) else {
                    return;
                };
                let id = normalize_page(raw_id).to_string();
                let same_page = *settings.inner.active_id.borrow() == id;
                if !force && same_page && settings.inner.nav.navigation_stack().n_items() <= 1 {
                    if reveal_content && let Some(split) = split.upgrade() {
                        split.set_show_content(true);
                    }
                    return;
                }

                // Tear down the previous page's hooks/timers before building the new one.
                settings.drain_on_leave();
                w.servers_changed.take();
                w.calendar_accounts_changed.take();
                w.contact_accounts_changed.take();
                w.assistants.changed.take();
                last_chat_state.take();

                let resolved = w.build_settings_page(&settings, &id);
                let (final_id, nav_page) = match resolved {
                    Some(page) => (id, page),
                    None => (
                        "general".to_string(),
                        wrap_page("General", &w.general_page(&settings)),
                    ),
                };
                if let Some(chat_id) = final_id.strip_prefix("chat:")
                    && let Some(account) = w
                        .chats
                        .accounts
                        .borrow()
                        .iter()
                        .find(|a| str_of(a, "id") == chat_id)
                {
                    last_chat_state.replace(Some((chat_id.to_string(), chat_page_state(account))));
                }
                settings.inner.active_id.replace(final_id.clone());
                settings.inner.nav.replace(&[nav_page]);
                update_active_styles(&final_id);
                if reveal_content && let Some(split) = split.upgrade() {
                    split.set_show_content(true);
                }
            })
        };
        settings.inner.select.replace(Some(select_fn.clone()));

        // Esc in the search entry clears the query, or closes Settings if empty.
        {
            let dialog = dialog.downgrade();
            search.connect_stop_search(move |entry| {
                if !entry.text().is_empty() {
                    entry.set_text("");
                } else if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            });
        }

        // Live search over SETTINGS_INDEX.
        {
            let w = Rc::downgrade(self);
            let sidebar_box = sidebar_box.downgrade();
            let results_box = results_box.downgrade();
            let select_fn = select_fn.clone();
            search.connect_search_changed(move |entry| {
                let (Some(w), Some(sidebar_box), Some(results_box)) =
                    (w.upgrade(), sidebar_box.upgrade(), results_box.upgrade())
                else {
                    return;
                };
                let query = entry.text().trim().to_lowercase();
                if query.is_empty() {
                    results_box.set_visible(false);
                    sidebar_box.set_visible(true);
                    return;
                }
                sidebar_box.set_visible(false);
                results_box.set_visible(true);
                while let Some(child) = results_box.first_child() {
                    results_box.remove(&child);
                }
                let terms: Vec<&str> = query.split_whitespace().collect();
                let mut found = 0;
                for &(page_id, page_title, title, keywords) in SETTINGS_INDEX {
                    if page_id == "contacts" && !w.has_contacts_settings() {
                        continue;
                    }
                    if page_id == "encryption" && !w.core.offers("pgp.account.state") {
                        continue;
                    }
                    if page_id == "sync" && !w.core.offers("sync.status") {
                        continue;
                    }
                    if page_id == "mcp" && w.server().is_some() {
                        continue;
                    }
                    if matches!(title, "Backup & Restore" | "Proxy") && w.server().is_some() {
                        continue;
                    }
                    if title == "Check for Updates" && !w.updates.supported() {
                        continue;
                    }
                    if title == "Monochrome Tray Icon" && !w.tray.is_hosted() {
                        continue;
                    }
                    let haystack = format!(
                        "{} {} {}",
                        title.to_lowercase(),
                        page_title.to_lowercase(),
                        keywords
                    );
                    if terms.iter().all(|term| haystack.contains(term)) {
                        found += 1;
                        let lines = gtk::Box::new(gtk::Orientation::Vertical, 1);
                        lines.append(
                            &gtk::Label::builder()
                                .label(title)
                                .xalign(0.0)
                                .ellipsize(gtk::pango::EllipsizeMode::End)
                                .build(),
                        );
                        lines.append(
                            &gtk::Label::builder()
                                .label(page_title)
                                .xalign(0.0)
                                .css_classes(["caption", "dim-label"])
                                .build(),
                        );
                        let btn = gtk::Button::builder()
                            .child(&lines)
                            .css_classes(["flat", "settings-nav-item"])
                            .build();
                        let (select_fn, entry) = (select_fn.clone(), entry.downgrade());
                        btn.connect_clicked(move |_| {
                            if let Some(entry) = entry.upgrade() {
                                entry.set_text("");
                            }
                            select_fn(page_id, false, true);
                        });
                        results_box.append(&btn);
                    }
                }
                if found == 0 {
                    results_box.append(&empty_hint("No matching settings"));
                }
            });
        }

        let rebuild_sidebar: Rc<dyn Fn()> = {
            let w = Rc::downgrade(self);
            let settings = settings.downgrade();
            let sidebar_box = sidebar_box.downgrade();
            let nav_buttons = nav_buttons.clone();
            let advanced_open = advanced_open.clone();
            let advanced_revealer = advanced_revealer.clone();
            let advanced_chevron = advanced_chevron.clone();
            let select_fn = select_fn.clone();
            let update_active_styles = update_active_styles.clone();
            let last_snapshot = last_snapshot.clone();
            Rc::new(move || {
                let (Some(w), Some(settings), Some(sidebar_box)) =
                    (w.upgrade(), settings.upgrade(), sidebar_box.upgrade())
                else {
                    return;
                };
                let snap = sidebar_snapshot(&w);
                if last_snapshot.borrow().as_ref() == Some(&snap) {
                    return;
                }
                last_snapshot.replace(Some(snap));

                while let Some(child) = sidebar_box.first_child() {
                    sidebar_box.remove(&child);
                }
                nav_buttons.borrow_mut().clear();

                let add_nav = |container: &gtk::Box, id: &str, btn: gtk::Button| {
                    let select_fn = select_fn.clone();
                    let target = id.to_string();
                    btn.connect_clicked(move |_| select_fn(&target, false, true));
                    container.append(&btn);
                    nav_buttons
                        .borrow_mut()
                        .push((id.to_string(), btn.downgrade()));
                };

                // Top-level sections matching Meron desktop.
                for (id, icon, title) in [
                    ("general", "preferences-system-symbolic", "General"),
                    ("messages", "mail-unread-symbolic", "Messages"),
                    ("composer", "document-edit-symbolic", "Composer"),
                    ("rules", "meron-rules-symbolic", "Rules"),
                    (
                        "calendars",
                        "x-office-calendar-symbolic",
                        "Calendars & Tasks",
                    ),
                ] {
                    add_nav(&sidebar_box, id, icon_nav_button(icon, title));
                }

                if w.has_contacts_settings() {
                    add_nav(
                        &sidebar_box,
                        "contacts",
                        icon_nav_button("avatar-default-symbolic", "Contacts"),
                    );
                }

                if w.core.offers("pgp.account.state") {
                    add_nav(
                        &sidebar_box,
                        "encryption",
                        icon_nav_button("channel-secure-symbolic", "Encryption"),
                    );
                }

                // Collapsible Advanced group (Sync, Servers, AI Assistants).
                let has_sync = w.core.offers("sync.status");
                let has_mcp = w.server().is_none();
                let adv_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                adv_row.append(
                    &gtk::Image::builder()
                        .icon_name("emblem-system-symbolic")
                        .pixel_size(16)
                        .build(),
                );
                adv_row.append(
                    &gtk::Label::builder()
                        .label("Advanced")
                        .xalign(0.0)
                        .hexpand(true)
                        .build(),
                );
                let is_open = advanced_open.get()
                    || ADVANCED_PAGES.contains(&settings.inner.active_id.borrow().as_str());
                let chevron = gtk::Image::builder()
                    .icon_name(if is_open {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    })
                    .pixel_size(14)
                    .build();
                adv_row.append(&chevron);
                let adv_btn = gtk::Button::builder()
                    .child(&adv_row)
                    .css_classes(["flat", "settings-nav-item"])
                    .build();
                sidebar_box.append(&adv_btn);

                let adv_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
                adv_box.set_margin_start(14);
                if has_sync {
                    add_nav(
                        &adv_box,
                        "sync",
                        icon_nav_button("view-refresh-symbolic", "Sync"),
                    );
                }
                add_nav(
                    &adv_box,
                    "servers",
                    icon_nav_button("network-server-symbolic", "Meron Servers"),
                );
                if has_mcp {
                    add_nav(
                        &adv_box,
                        "mcp",
                        icon_nav_button("computer-symbolic", "AI Assistants"),
                    );
                }
                let revealer = gtk::Revealer::builder()
                    .transition_type(gtk::RevealerTransitionType::SlideDown)
                    .reveal_child(is_open)
                    .child(&adv_box)
                    .build();
                sidebar_box.append(&revealer);
                advanced_revealer.replace(Some(revealer.downgrade()));
                advanced_chevron.replace(Some(chevron.downgrade()));

                {
                    let advanced_open = advanced_open.clone();
                    let settings = settings.downgrade();
                    let revealer = revealer.downgrade();
                    let chevron = chevron.downgrade();
                    adv_btn.connect_clicked(move |_| {
                        // Stay expanded while one of its pages is active.
                        if settings.upgrade().is_some_and(|s| {
                            ADVANCED_PAGES.contains(&s.inner.active_id.borrow().as_str())
                        }) {
                            return;
                        }
                        let next = !advanced_open.get();
                        advanced_open.set(next);
                        if let Some(rev) = revealer.upgrade() {
                            rev.set_reveal_child(next);
                        }
                        if let Some(chev) = chevron.upgrade() {
                            chev.set_icon_name(Some(if next {
                                "pan-down-symbolic"
                            } else {
                                "pan-end-symbolic"
                            }));
                        }
                    });
                }

                // Boards group.
                let boards = w.board.boards.borrow().clone();
                let add_board = {
                    let (w, settings) = (Rc::downgrade(&w), settings.downgrade());
                    Rc::new(move |_: &gtk::Button| {
                        if let Some(settings) = settings.upgrade() {
                            settings.close();
                        }
                        if let Some(w) = w.upgrade() {
                            w.new_board();
                        }
                    }) as Rc<dyn Fn(&gtk::Button)>
                };
                sidebar_box.append(&group_header("Boards", Some("New Board"), Some(add_board)));
                if boards.is_empty() {
                    sidebar_box.append(&empty_hint("No boards"));
                } else {
                    for board in &boards {
                        let id = str_of(board, "id");
                        let name = str_of(board, "name");
                        let avatar = adw::Avatar::new(22, None, false);
                        avatar.set_icon_name(Some("view-dual-symbolic"));
                        avatar.set_custom_image(w.board_picture(board).as_ref());
                        add_nav(
                            &sidebar_box,
                            &format!("board:{id}"),
                            nav_button(&avatar, &name, false),
                        );
                    }
                }

                // Partition accounts into Mail, Feeds, and Local Folders.
                let accounts = w.accounts.borrow().clone();
                let (mut mail_accounts, mut feed_accounts, mut local_accounts): (
                    Vec<Value>,
                    Vec<Value>,
                    Vec<Value>,
                ) = (Vec::new(), Vec::new(), Vec::new());
                for account in accounts {
                    let id = str_of(&account, "id");
                    if id == "local" {
                        local_accounts.push(account);
                    } else if is_feeds(&account) {
                        feed_accounts.push(account);
                    } else {
                        mail_accounts.push(account);
                    }
                }

                // Mail Accounts group.
                let add_mail = {
                    let w = Rc::downgrade(&w);
                    Rc::new(move |_: &gtk::Button| {
                        if let Some(w) = w.upgrade() {
                            w.add_account();
                        }
                    }) as Rc<dyn Fn(&gtk::Button)>
                };
                sidebar_box.append(&group_header(
                    "Mail Accounts",
                    Some("Add Account"),
                    Some(add_mail),
                ));
                if mail_accounts.is_empty() {
                    sidebar_box.append(&empty_hint("No mail accounts"));
                } else {
                    for account in &mail_accounts {
                        let id = str_of(account, "id");
                        let name = account_label(account);
                        let lost = account["needs_reconnect"] == true;
                        let avatar = w.account_avatar(account, 22);
                        add_nav(
                            &sidebar_box,
                            &format!("account:{id}"),
                            nav_button(&avatar, &name, lost),
                        );
                    }
                }

                // Chat Accounts group (ordered by rail order preference).
                let mut chat_accounts = w.chats.accounts.borrow().clone();
                let saved_order = w.prefs.list(crate::rail_order::ORDER);
                chat_accounts.sort_by_key(|a| {
                    let id = str_of(a, "id");
                    saved_order
                        .iter()
                        .position(|x| x == &id)
                        .unwrap_or(usize::MAX)
                });
                let chat_services = w.chats.services.borrow().clone();
                if !chat_services.is_empty() || !chat_accounts.is_empty() {
                    let add_chat = (!chat_services.is_empty()).then(|| {
                        let (w, services) = (Rc::downgrade(&w), chat_services.clone());
                        Rc::new(move |btn: &gtk::Button| {
                            if services.len() == 1 {
                                if let Some(w) = w.upgrade() {
                                    w.add_chat_account(&services[0]);
                                }
                                return;
                            }
                            let choices: Vec<ask::Choice> = services
                                .iter()
                                .map(|service| {
                                    let label = service_name(service);
                                    let (w, owned) = (w.clone(), service.clone());
                                    (
                                        label,
                                        Rc::new(move || {
                                            if let Some(w) = w.upgrade() {
                                                w.add_chat_account(&owned);
                                            }
                                        }) as Rc<dyn Fn()>,
                                    )
                                })
                                .collect();
                            let pop = ask::popover(choices);
                            pop.set_parent(btn);
                            pop.connect_closed(|pop| {
                                if pop.parent().is_some() {
                                    pop.unparent();
                                }
                            });
                            let weak_pop = pop.downgrade();
                            btn.connect_destroy(move |_| {
                                if let Some(pop) = weak_pop.upgrade()
                                    && pop.parent().is_some()
                                {
                                    pop.unparent();
                                }
                            });
                            pop.popup();
                        }) as Rc<dyn Fn(&gtk::Button)>
                    });
                    sidebar_box.append(&group_header(
                        "Chat Accounts",
                        Some("Add Chat Account"),
                        add_chat,
                    ));
                    if chat_accounts.is_empty() {
                        sidebar_box.append(&empty_hint("No chat accounts"));
                    } else {
                        for account in &chat_accounts {
                            let id = str_of(account, "id");
                            let name = chat_account_label(account);
                            let lost = account["signed_out"] == true;
                            let avatar = w.chat_avatar(&name, &str_of(account, "avatar"), 22);
                            add_nav(
                                &sidebar_box,
                                &format!("chat:{id}"),
                                nav_button(&avatar, &name, lost),
                            );
                        }
                    }
                }

                // Feed Accounts group.
                let offers_feeds = w.core.offers("account.addRss");
                if offers_feeds || !feed_accounts.is_empty() {
                    let add_feed = offers_feeds.then(|| {
                        let w = Rc::downgrade(&w);
                        Rc::new(move |_: &gtk::Button| {
                            if let Some(w) = w.upgrade() {
                                w.add_feed_account();
                            }
                        }) as Rc<dyn Fn(&gtk::Button)>
                    });
                    sidebar_box.append(&group_header(
                        "Feed Accounts",
                        Some("Add Feed Account"),
                        add_feed,
                    ));
                    if feed_accounts.is_empty() {
                        sidebar_box.append(&empty_hint("No feed accounts"));
                    } else {
                        for account in &feed_accounts {
                            let id = str_of(account, "id");
                            let name = account_label(account);
                            let avatar = w.account_avatar(account, 22);
                            add_nav(
                                &sidebar_box,
                                &format!("account:{id}"),
                                nav_button(&avatar, &name, false),
                            );
                        }
                    }
                }

                // Local Folders group.
                let can_add_local = !w.has_local_folders() && w.core.offers("account.addLocal");
                if can_add_local || !local_accounts.is_empty() {
                    let add_local = can_add_local.then(|| {
                        let w = Rc::downgrade(&w);
                        Rc::new(move |_: &gtk::Button| {
                            if let Some(w) = w.upgrade() {
                                w.add_local_folders();
                            }
                        }) as Rc<dyn Fn(&gtk::Button)>
                    });
                    sidebar_box.append(&group_header(
                        "Local Folders",
                        Some("Add Local Folders"),
                        add_local,
                    ));
                    if local_accounts.is_empty() {
                        sidebar_box.append(&empty_hint("No local folders"));
                    } else {
                        for account in &local_accounts {
                            let id = str_of(account, "id");
                            let name = account_label(account);
                            let avatar = w.account_avatar(account, 22);
                            add_nav(
                                &sidebar_box,
                                &format!("account:{id}"),
                                nav_button(&avatar, &name, false),
                            );
                        }
                    }
                }

                let current = settings.inner.active_id.borrow().clone();
                if !current.is_empty() {
                    update_active_styles(&current);
                }
            })
        };
        settings
            .inner
            .rebuild_sidebar
            .replace(Some(rebuild_sidebar.clone()));

        rebuild_sidebar();
        let explicit = !shown_page.is_empty();
        select_fn(shown_page, true, explicit);
        if !explicit {
            // Has no effect when side by side; on narrow windows starts on the sidebar.
            split.set_show_content(false);
        }

        // Keep sidebar, account/board header titles, and active chat page in sync.
        let on_accounts_changed: Rc<dyn Fn()> = {
            let w = Rc::downgrade(self);
            let settings = settings.downgrade();
            let rebuild_sidebar = rebuild_sidebar.clone();
            Rc::new(move || {
                rebuild_sidebar();
                let (Some(w), Some(settings)) = (w.upgrade(), settings.upgrade()) else {
                    return;
                };
                let active = settings.inner.active_id.borrow().clone();
                if let Some(account_id) = active.strip_prefix("account:") {
                    match w.account(account_id) {
                        Some(account) => {
                            settings.set_current_title(&account_label(&account));
                            if let Some(refresh) =
                                settings.inner.on_accounts_refresh.borrow().clone()
                            {
                                refresh();
                            }
                        }
                        None => settings.leave_if_showing(&active),
                    }
                } else if let Some(board_id) = active.strip_prefix("board:") {
                    match w.board_of(board_id) {
                        Some(board) => settings.set_current_title(&str_of(&board, "name")),
                        None => settings.leave_if_showing(&active),
                    }
                }
            })
        };
        self.accounts_changed.replace(Some(on_accounts_changed));
        let on_chats_changed: Rc<dyn Fn()> = {
            let w = Rc::downgrade(self);
            let settings = settings.downgrade();
            let rebuild_sidebar = rebuild_sidebar.clone();
            let last_chat_state = last_chat_state.clone();
            Rc::new(move || {
                rebuild_sidebar();
                let (Some(w), Some(settings)) = (w.upgrade(), settings.upgrade()) else {
                    return;
                };
                let showing = last_chat_state.borrow().as_ref().map(|(id, _)| id.clone());
                let Some(chat_id) = showing else { return };
                let current = w
                    .chats
                    .accounts
                    .borrow()
                    .iter()
                    .find(|a| str_of(a, "id") == chat_id)
                    .map(chat_page_state);
                let page_id = format!("chat:{chat_id}");
                match current {
                    None => settings.leave_if_showing(&page_id),
                    Some(now) => {
                        let changed = last_chat_state
                            .borrow()
                            .as_ref()
                            .is_some_and(|(_, prev)| *prev != now);
                        if changed {
                            settings.refresh_if_showing(&page_id);
                        }
                    }
                }
            })
        };
        self.chats.settings.replace(Some(on_chats_changed));
        self.settings_dialog.replace(Some(settings.downgrade()));

        let kept = RefCell::new(Some(settings));
        let w = Rc::downgrade(self);
        let nav_buttons = nav_buttons.clone();
        dialog.connect_closed(move |_| {
            if let Some(settings) = kept.take() {
                settings.drain_on_leave();
                settings.inner.select.take();
                settings.inner.rebuild_sidebar.take();
            }
            nav_buttons.borrow_mut().clear();
            if let Some(w) = w.upgrade() {
                w.accounts_changed.take();
                w.chats.settings.take();
                w.servers_changed.take();
                w.calendar_accounts_changed.take();
                w.contact_accounts_changed.take();
                w.assistants.changed.take();
                w.settings_dialog.take();
            }
        });
        dialog.present(Some(&self.window));
    }

    fn build_settings_page(
        self: &Rc<Self>,
        settings: &SettingsDialog,
        id: &str,
    ) -> Option<adw::NavigationPage> {
        if let Some(account_id) = id.strip_prefix("account:") {
            let account = self.account(account_id)?;
            let page = self.account_settings_page(settings, account_id)?;
            return Some(wrap_page(&account_label(&account), &page));
        }
        if let Some(chat_id) = id.strip_prefix("chat:") {
            let account = self
                .chats
                .accounts
                .borrow()
                .iter()
                .find(|a| str_of(a, "id") == chat_id)
                .cloned()?;
            let page = self.chat_account_page(chat_id)?;
            return Some(wrap_page(&chat_account_label(&account), &page));
        }
        if let Some(board_id) = id.strip_prefix("board:") {
            let board = self.board_of(board_id)?;
            let page = self.board_settings_page(settings, board_id)?;
            return Some(wrap_page(&str_of(&board, "name"), &page));
        }
        match id {
            "general" => Some(wrap_page("General", &self.general_page(settings))),
            "messages" => Some(wrap_page("Messages", &self.messages_page())),
            "composer" => Some(wrap_page("Composer", &self.composer_page())),
            "rules" => Some(wrap_page("Rules", &self.rules_page(settings))),
            "calendars" => Some(wrap_page(
                "Calendars & Tasks",
                &self.calendars_page(settings),
            )),
            "contacts" if self.has_contacts_settings() => {
                Some(wrap_page("Contacts", &self.contacts_page(settings)))
            }
            "encryption" if self.core.offers("pgp.account.state") => {
                Some(wrap_page("Encryption", &self.encryption_page(settings)))
            }
            "sync" if self.core.offers("sync.status") => {
                Some(wrap_page("Sync", &self.sync_page(settings)))
            }
            "servers" => Some(wrap_page("Meron Servers", &self.servers_page(settings))),
            "mcp" if self.server().is_none() => {
                Some(wrap_page("AI Assistants", &self.assistants_prefs_page()))
            }
            _ => None,
        }
    }
}
