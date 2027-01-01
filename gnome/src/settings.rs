//! The Settings dialog: a sidebar of sections, boards and accounts beside the
//! chosen page, matching Meron's Settings dialog in native libadwaita widgets.

use super::add_account::AddAccountTab;
use super::chats::service_name;
use super::i18n::{Msg, msg, t};
use super::{Window, account_name, is_feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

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
    /// Counts what was asked to be revealed: only the last is still sought.
    reveals: Cell<u64>,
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

    /// Scroll to the row or group titled `title` on the page shown, and put the
    /// keyboard there. Parts of a page come only once the core answers, so it
    /// is waited for, and followed as what comes later moves it.
    fn reveal(&self, title: &'static str) {
        const WAIT: Duration = Duration::from_secs(15);
        const FOLLOW: Duration = Duration::from_secs(1);
        let (weak, page) = (self.downgrade(), self.inner.active_id.borrow().clone());
        let turn = self.inner.reveals.get() + 1;
        self.inner.reveals.set(turn);
        let since = Instant::now();
        // When it was found, and how far down the page was scrolled for it.
        let found_at = Cell::new(None::<Instant>);
        let scrolled = Cell::new(f64::NAN);
        self.inner.nav.add_tick_callback(move |nav, _| {
            let here = weak.upgrade().is_some_and(|dialog| {
                dialog.inner.reveals.get() == turn && *dialog.inner.active_id.borrow() == page
            });
            let over = match found_at.get() {
                Some(at) => at.elapsed() > FOLLOW,
                None => since.elapsed() > WAIT,
            };
            if !here || over {
                return glib::ControlFlow::Break;
            }
            let Some(found) = nav
                .visible_page()
                .and_then(|page| titled(page.upcast_ref(), title))
                .filter(|found| found.is_mapped() && found.height() > 0)
            else {
                return glib::ControlFlow::Continue;
            };
            if found_at.get().is_none() {
                found_at.set(Some(Instant::now()));
                if found.child_focus(gtk::DirectionType::TabForward)
                    && let Some(window) = found.root().and_downcast::<gtk::Window>()
                {
                    window.set_focus_visible(true);
                }
            }
            // Near the top, after the focus has scrolled: that shows no more
            // than the first row of a group.
            if let Some(view) = found
                .ancestor(gtk::Viewport::static_type())
                .and_downcast::<gtk::Viewport>()
                && let Some(place) = view.child().and_then(|all| found.compute_bounds(&all))
                && let Some(down) = view.vadjustment()
            {
                let most = (down.upper() - down.page_size()).max(0.0);
                let wanted = (f64::from(place.y()) - 24.0).clamp(0.0, most);
                // Only when it moved, so the user can scroll away.
                if scrolled.replace(wanted) != wanted {
                    down.set_value(wanted);
                }
            }
            glib::ControlFlow::Continue
        });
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
const SETTINGS_INDEX: &[(&str, Msg, Msg, &str)] = &[
    // (page_id, page_title, setting_title, keywords)
    (
        "general",
        msg("settings.sections.general"),
        msg("common.theme"),
        "appearance dark light system color theme",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.language.label"),
        "translation locale",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.timeFormat.label"),
        "clock 12 24 hour am pm",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.dateFormat.label"),
        "day month year order iso",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.firstDayOfWeek.label"),
        "calendar start monday sunday saturday",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.appearance.showSenderImages"),
        "avatars gravatar duckduckgo pictures images photos sender",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.appearance.showThreadAvatars"),
        "compact density rows thread avatars",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.appearance.threadPreviewLine"),
        "snippet thread list preview",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.appearance.monochromeTrayIcon"),
        "tray icon monochrome dark light",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.quietHours.title"),
        "notifications do not disturb mute schedule quiet hours",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.sections.sideNav"),
        "sidebar unified inbox calendar unread counts badges accounts",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.network.proxy"),
        "network socks http proxy",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("shortcuts.title"),
        "hotkeys keys bindings shortcuts",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.window.closeToTray"),
        "tray close quit background",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.updates.autoCheck"),
        "automatic updates upgrade release version",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.backup.fileTitle"),
        "export import restore accounts backup",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.storage.cacheLabel"),
        "storage clear disk space cache",
    ),
    (
        "general",
        msg("settings.sections.general"),
        msg("settings.sections.logs"),
        "troubleshooting debug sync logs",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.conversationLayout"),
        "reading chat traditional bubbles stack layout",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.messages.markAsReadAfter"),
        "delay seconds immediately never mark as read",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.messages.conversationTabs"),
        "tabs open conversation",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.chatLongMessages"),
        "fold scroll full collapse",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.darkMessageBodies"),
        "dark mode html email",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.autoFitMessages"),
        "shrink zoom width",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.conversationFooter"),
        "footer reply box actions",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.conversationToolbar"),
        "top buttons archive delete star",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.conversationFooterButtons"),
        "footer bottom actions reply archive delete move",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.messageTextSize"),
        "font scale typography zoom size",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.appearance.messageFont"),
        "typography family serif monospace",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.messages.translation"),
        "meronpan language translate translation",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.privacy.detectCodes"),
        "otp 2fa verification privacy codes",
    ),
    (
        "messages",
        msg("settings.sections.messages"),
        msg("settings.privacy.remoteSenders"),
        "remote images trusted senders privacy",
    ),
    (
        "composer",
        msg("settings.sections.composer"),
        msg("settings.composer.defaultReply"),
        "reply all everyone recipients quick compose",
    ),
    (
        "composer",
        msg("settings.sections.composer"),
        msg("settings.composer.quoteReplies"),
        "reply writing quote compose",
    ),
    (
        "composer",
        msg("settings.sections.composer"),
        msg("settings.composer.sendMessageWith"),
        "enter ctrl shortcut send compose",
    ),
    (
        "composer",
        msg("settings.sections.composer"),
        msg("settings.composer.format"),
        "html rich plain text formatting writing compose",
    ),
    (
        "composer",
        msg("settings.sections.composer"),
        msg("settings.composer.suggestFrom"),
        "autocomplete contacts suggestions writing compose",
    ),
    (
        "rules",
        msg("rules.title"),
        msg("rules.title"),
        "filters automatic move tag archive",
    ),
    (
        "calendars",
        msg("settings.calendars.nav"),
        msg("settings.calendars.nav"),
        "caldav google events reminders week numbers invites",
    ),
    (
        "calendars",
        msg("settings.calendars.nav"),
        msg("settings.calendar.local"),
        "local on-device hide disable",
    ),
    (
        "calendars",
        msg("settings.calendars.nav"),
        msg("settings.calendar.defaultCalendar"),
        "new event",
    ),
    (
        "calendars",
        msg("settings.calendars.nav"),
        msg("settings.calendars.subscribe"),
        "ics icalendar webcal address read-only",
    ),
    (
        "contacts",
        msg("contacts.title"),
        msg("contacts.localBook"),
        "address books import export vcard contacts",
    ),
    (
        "contacts",
        msg("contacts.title"),
        msg("contacts.addressBooks"),
        "carddav google sync contacts accounts",
    ),
    (
        "encryption",
        msg("crypto.account.title"),
        msg("crypto.prefs.encryptWhenPossible"),
        "openpgp pgp encrypt sign automatic",
    ),
    (
        "encryption",
        msg("crypto.account.title"),
        msg("crypto.peers.listTitle"),
        "openpgp pgp keys",
    ),
    (
        "encryption",
        msg("crypto.account.title"),
        msg("crypto.sources.title"),
        "openpgp pgp keyserver",
    ),
    (
        "web",
        msg("gnome.web.pages"),
        msg("gnome.web.profiles"),
        "browser site account container profiles",
    ),
    (
        "web",
        msg("gnome.web.pages"),
        msg("settings.sections.notifications"),
        "notifications browser site permission",
    ),
    (
        "web",
        msg("gnome.web.pages"),
        msg("gnome.web.clearData"),
        "browser cookies sign out privacy",
    ),
    (
        "sync",
        msg("sync.title"),
        msg("sync.title"),
        "devices join code webdav folder",
    ),
    (
        "servers",
        msg("profiles.title"),
        msg("profiles.title"),
        "server profile switch sign in",
    ),
    (
        "mcp",
        msg("mcp.title"),
        msg("mcp.title"),
        "mcp clients claude port",
    ),
];

/// The title a setting's row or group has on its page, where the index calls
/// it by another.
fn shown_title(title: Msg) -> &'static str {
    let on_page = [
        (
            "settings.quietHours.title",
            "settings.sections.notifications",
        ),
        ("contacts.addressBooks", "settings.calendars.accounts"),
    ];
    let other = on_page.iter().find(|(called, _)| title == msg(called));
    other.map_or_else(|| title.t(), |(_, shown)| t(shown))
}

/// The CSS class of rows with names the user gave, which may be a setting's.
pub const USERS_OWN: &str = "users-own";

/// The row titled `title` under `within`, or else the group: a row may be
/// called what its group is.
fn titled(within: &gtk::Widget, title: &str) -> Option<gtk::Widget> {
    let row = |widget: &gtk::Widget| {
        let row = widget.downcast_ref::<adw::PreferencesRow>();
        row.is_some_and(|row| row.title() == title && !row.has_css_class(USERS_OWN))
    };
    let group = |widget: &gtk::Widget| {
        let group = widget.downcast_ref::<adw::PreferencesGroup>();
        group.is_some_and(|group| group.title() == title)
    };
    first_under(within, &row).or_else(|| first_under(within, &group))
}

fn first_under(within: &gtk::Widget, is_it: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if is_it(within) {
        return Some(within.clone());
    }
    let mut child = within.first_child();
    while let Some(next) = child {
        if let Some(found) = first_under(&next, is_it) {
            return Some(found);
        }
        child = next.next_sibling();
    }
    None
}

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
                account_name(a),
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
            .tooltip_text(add_tooltip.unwrap_or(t("common.add")))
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

    /// The settings there are here, of `SETTINGS_INDEX`.
    pub fn settings_index(&self) -> impl Iterator<Item = (&'static str, Msg, Msg, &'static str)> {
        SETTINGS_INDEX
            .iter()
            .copied()
            .filter(|(page, _, title, _)| {
                let page_offered = match *page {
                    "contacts" => self.has_contacts_settings(),
                    "encryption" => self.core.offers("pgp.account.state"),
                    "sync" => self.core.offers("sync.status"),
                    "mcp" => self.server().is_none(),
                    _ => true,
                };
                let title = *title;
                let of_this_computer = title == msg("settings.backup.fileTitle")
                    || title == msg("settings.network.proxy");
                page_offered
                    && (title != msg("contacts.localBook") || self.core.offers("carddav.contacts"))
                    && (title != msg("contacts.addressBooks") || self.core.offers("carddav.add"))
                    && !(of_this_computer && self.server().is_some())
                    && (title != msg("settings.calendar.local")
                        && title != msg("settings.calendar.defaultCalendar")
                        || self.writes_elsewhere())
                    && (title != msg("settings.calendars.subscribe")
                        || self.core.offers("caldav.subscribe"))
                    && (title != msg("settings.updates.autoCheck") || self.updates.supported())
                    && (title != msg("settings.appearance.monochromeTrayIcon")
                        || self.tray.is_hosted())
                    && (title != msg("settings.appearance.conversationFooterButtons")
                        || self.prefs.footer() == "actions")
            })
    }

    /// Open the Settings dialog on `page`, at its setting `title`.
    pub fn preferences_at(self: &Rc<Self>, page: &str, title: Msg) {
        self.preferences_on(page);
        let open = self.settings_dialog.borrow().clone();
        if let Some(open) = open.and_then(|open| open.upgrade()) {
            open.reveal(shown_title(title));
        }
    }

    /// Whether the Settings dialog is currently open.
    pub fn settings_open(&self) -> bool {
        self.settings_dialog
            .borrow()
            .as_ref()
            .and_then(|d| d.upgrade())
            .is_some()
    }

    /// Open the Settings dialog on `shown_page`, or when empty on the page it
    /// was closed on, as in Meron: "general" at first, and once that is gone.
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
            .title(t("settings.label"))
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

        // Beside the sidebar, a page has little room before the panes collapse:
        // rows with buttons stack at any breakpoint. The last that fits counts.
        dialog.add_breakpoint(adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            780.0,
            adw::LengthUnit::Sp,
        )));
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
                reveals: Cell::new(0),
                select: RefCell::default(),
                rebuild_sidebar: RefCell::default(),
                on_leave: RefCell::default(),
                on_accounts_refresh: RefCell::default(),
            }),
        };

        // Once the user goes on, what comes late no longer takes them away.
        let doing = gtk::EventControllerLegacy::new();
        doing.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = settings.downgrade();
        doing.connect_event(move |_, event| {
            use gtk::gdk::EventType::{ButtonPress, KeyPress, Scroll, TouchBegin};
            let goes_on = [ButtonPress, KeyPress, Scroll, TouchBegin].contains(&event.event_type());
            if goes_on && let Some(settings) = weak.upgrade() {
                let reveals = &settings.inner.reveals;
                reveals.set(reveals.get() + 1);
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(doing);

        let search = gtk::SearchEntry::builder()
            .placeholder_text(t("kanban.actions.search"))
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
            .title(t("settings.label"))
            .child(&sidebar_toolbar)
            .build();

        let content_page = adw::NavigationPage::builder()
            .title(t("settings.label"))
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
                        wrap_page(t("settings.sections.general"), &w.general_page(&settings)),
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
            let settings = settings.downgrade();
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
                for (page_id, page_title, title, keywords) in w.settings_index() {
                    let haystack = format!(
                        "{} {} {}",
                        title.t().to_lowercase(),
                        page_title.t().to_lowercase(),
                        keywords
                    );
                    if terms.iter().all(|term| haystack.contains(term)) {
                        found += 1;
                        let lines = gtk::Box::new(gtk::Orientation::Vertical, 1);
                        lines.append(
                            &gtk::Label::builder()
                                .label(title.t())
                                .xalign(0.0)
                                .ellipsize(gtk::pango::EllipsizeMode::End)
                                .build(),
                        );
                        lines.append(
                            &gtk::Label::builder()
                                .label(page_title.t())
                                .xalign(0.0)
                                .css_classes(["caption", "dim-label"])
                                .build(),
                        );
                        let btn = gtk::Button::builder()
                            .child(&lines)
                            .css_classes(["flat", "settings-nav-item"])
                            .build();
                        let (select_fn, entry) = (select_fn.clone(), entry.downgrade());
                        let settings = settings.clone();
                        btn.connect_clicked(move |_| {
                            if let Some(entry) = entry.upgrade() {
                                entry.set_text("");
                            }
                            select_fn(page_id, false, true);
                            if let Some(settings) = settings.upgrade()
                                && title != page_title
                            {
                                settings.reveal(shown_title(title));
                            }
                        });
                        results_box.append(&btn);
                    }
                }
                if found == 0 {
                    results_box.append(&empty_hint(t("chats.noResults")));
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
                    (
                        "general",
                        "preferences-system-symbolic",
                        t("settings.sections.general"),
                    ),
                    (
                        "messages",
                        "mail-unread-symbolic",
                        t("settings.sections.messages"),
                    ),
                    (
                        "composer",
                        "document-edit-symbolic",
                        t("settings.sections.composer"),
                    ),
                    ("rules", "meron-rules-symbolic", t("rules.title")),
                    (
                        "calendars",
                        "x-office-calendar-symbolic",
                        t("settings.calendars.nav"),
                    ),
                ] {
                    add_nav(&sidebar_box, id, icon_nav_button(icon, title));
                }

                if w.has_contacts_settings() {
                    add_nav(
                        &sidebar_box,
                        "contacts",
                        icon_nav_button("avatar-default-symbolic", t("contacts.title")),
                    );
                }

                if w.core.offers("pgp.account.state") {
                    add_nav(
                        &sidebar_box,
                        "encryption",
                        icon_nav_button("channel-secure-symbolic", t("crypto.account.title")),
                    );
                }

                add_nav(
                    &sidebar_box,
                    "web",
                    icon_nav_button("meron-globe-symbolic", t("gnome.web.pages")),
                );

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
                        .label(t("settings.sections.advanced"))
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
                        icon_nav_button("view-refresh-symbolic", t("sync.title")),
                    );
                }
                add_nav(
                    &adv_box,
                    "servers",
                    icon_nav_button("network-server-symbolic", t("profiles.title")),
                );
                if has_mcp {
                    add_nav(
                        &adv_box,
                        "mcp",
                        icon_nav_button("computer-symbolic", t("mcp.title")),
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
                sidebar_box.append(&group_header(
                    t("settings.sections.kanbanBoards"),
                    Some(t("kanban.actions.addBoardShort")),
                    Some(add_board),
                ));
                if boards.is_empty() {
                    sidebar_box.append(&empty_hint(t("settings.sections.noBoards")));
                } else {
                    for board in &boards {
                        let id = str_of(board, "id");
                        let name = str_of(board, "name");
                        let avatar = crate::avatar::new(22, None, false);
                        avatar.set_icon_name(Some("meron-board-symbolic"));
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
                    t("settings.sections.mailAccounts"),
                    Some(t("accounts.actions.addAccount")),
                    Some(add_mail),
                ));
                if mail_accounts.is_empty() {
                    sidebar_box.append(&empty_hint(t("settings.sections.noMailAccounts")));
                } else {
                    for account in &mail_accounts {
                        let id = str_of(account, "id");
                        let name = account_name(account);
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
                        Rc::new(move |_: &gtk::Button| {
                            if let Some(w) = w.upgrade() {
                                let picked = (services.len() == 1).then(|| services[0].clone());
                                w.add_account_on(AddAccountTab::Chat(picked));
                            }
                        }) as Rc<dyn Fn(&gtk::Button)>
                    });
                    sidebar_box.append(&group_header(
                        t("chats.accounts"),
                        Some(t("chats.addAccount")),
                        add_chat,
                    ));
                    if chat_accounts.is_empty() {
                        sidebar_box.append(&empty_hint(t("chats.noAccounts")));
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
                                w.add_account_on(AddAccountTab::Rss);
                            }
                        }) as Rc<dyn Fn(&gtk::Button)>
                    });
                    sidebar_box.append(&group_header(
                        t("settings.sections.feedAccounts"),
                        Some(t("mobile.accounts.addRssAccount")),
                        add_feed,
                    ));
                    if feed_accounts.is_empty() {
                        sidebar_box.append(&empty_hint(t("settings.sections.noFeedAccounts")));
                    } else {
                        for account in &feed_accounts {
                            let id = str_of(account, "id");
                            let name = account_name(account);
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
                        t("accounts.local.name"),
                        Some(t("accounts.local.name")),
                        add_local,
                    ));
                    if local_accounts.is_empty() {
                        sidebar_box.append(&empty_hint(t("settings.sections.noLocalFolders")));
                    } else {
                        for account in &local_accounts {
                            let id = str_of(account, "id");
                            let name = account_name(account);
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
        let page = match shown_page {
            "" => self.settings_page.borrow().clone(),
            page => page.to_string(),
        };
        let explicit = !page.is_empty();
        select_fn(&page, true, explicit);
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
                            settings.set_current_title(&account_name(&account));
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
        let split = split.downgrade();
        dialog.connect_closed(move |_| {
            if let Some(settings) = kept.take() {
                if let Some(w) = w.upgrade() {
                    // On a narrow window it may have been left on the sidebar.
                    let on_sidebar = split
                        .upgrade()
                        .is_some_and(|split| split.is_collapsed() && !split.shows_content());
                    let page = settings.inner.active_id.borrow().clone();
                    w.settings_page
                        .replace(if on_sidebar { String::new() } else { page });
                }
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
            return Some(wrap_page(&account_name(&account), &page));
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
            "general" => Some(wrap_page(
                t("settings.sections.general"),
                &self.general_page(settings),
            )),
            "messages" => Some(wrap_page(
                t("settings.sections.messages"),
                &self.messages_page(),
            )),
            "composer" => Some(wrap_page(
                t("settings.sections.composer"),
                &self.composer_page(),
            )),
            "rules" => Some(wrap_page(t("rules.title"), &self.rules_page(settings))),
            "calendars" => Some(wrap_page(
                t("settings.calendars.nav"),
                &self.calendars_page(settings),
            )),
            "contacts" if self.has_contacts_settings() => Some(wrap_page(
                t("contacts.title"),
                &self.contacts_page(settings),
            )),
            "encryption" if self.core.offers("pgp.account.state") => Some(wrap_page(
                t("crypto.account.title"),
                &self.encryption_page(settings),
            )),
            "web" => Some(wrap_page(t("gnome.web.pages"), &self.web_settings_page())),
            "sync" if self.core.offers("sync.status") => {
                Some(wrap_page(t("sync.title"), &self.sync_page(settings)))
            }
            "servers" => Some(wrap_page(t("profiles.title"), &self.servers_page(settings))),
            "mcp" if self.server().is_none() => {
                Some(wrap_page(t("mcp.title"), &self.assistants_prefs_page()))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// English words find a setting in any language.
    #[test]
    fn settings_are_found_by_their_english_words() {
        for (page, words) in [
            (
                "general",
                "appearance theme avatars sender pictures preview sidebar quiet hours notifications background shortcuts proxy network backup restore export import storage cache logs updates",
            ),
            (
                "messages",
                "reading layout tabs mark read remote images dark size font typography translation meronpan privacy codes",
            ),
            (
                "composer",
                "writing compose quote reply send enter suggestions",
            ),
            ("contacts", "carddav google address books"),
            ("encryption", "openpgp keys sign keyserver"),
            ("web", "browser profiles cookies notifications"),
        ] {
            for word in words.split(' ') {
                let found = SETTINGS_INDEX.iter().any(|(of, _, _, known)| {
                    *of == page && known.split(' ').any(|one| one == word)
                });
                assert!(found, "{page}: {word}");
            }
        }
    }
}
