//! Web pages as columns of a board, among those of mail. They are kept on
//! this computer alone, apart from the boards: their sign-ins are here, and
//! Meron's other apps would drop columns they don't know.

use super::boards::{ColumnSpec, columns};
use super::here::WEB_COLUMNS;
use super::i18n::{because, t, tf};
use super::menus::{self, Item};
use super::web_fullscreen::{fill_the_screen, take_away, uncover};
use super::web_page::{
    Aside, Open, as_on_phone, clear, follow_proxy, guard, host, say_where_links_go, seem_seen,
    site, with_address,
};
use super::web_profiles::{Look, Profile};
use super::web_window::WebWindow;
use super::{Window, ask, column_fold, feeds, label, open_uri, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use webkit::prelude::*;

/// How large a page may be drawn, and by how much more each time.
const ZOOM: (f64, f64) = (0.5, 2.0);
const ZOOM_STEP: f64 = 0.1;

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub id: String,
    board: String,
    pub url: String,
    /// Where its page went on to, for the next start; empty while at its own
    /// address.
    at: String,
    /// What it is called; its site, when empty.
    name: String,
    /// The profile its cookies and storage are in; one for its site alone,
    /// when empty.
    pub profile: String,
    /// The site whose cookies and storage it shares without a profile; its
    /// own, when empty.
    kept_with: String,
    /// Whether a link led to it, rather than the user adding it.
    linked: bool,
    pub zoom: f64,
    /// Whether its site is asked for its pages for phones.
    pub mobile: bool,
    minimized: bool,
    /// Whether its page is let go of until the user wants it back.
    paused: bool,
    /// The key of the column of mail it comes after; none, when empty.
    after: String,
}

impl Spec {
    fn read(value: &Value) -> Option<Spec> {
        let text = |key: &str| str_of(value, key);
        let spec = Spec {
            id: text("id"),
            board: text("board"),
            url: text("url"),
            at: Some(text("at"))
                .filter(|at| host(at).is_some())
                .unwrap_or_default(),
            name: text("name"),
            profile: text("profile"),
            // It names a folder too.
            kept_with: Some(text("kept_with"))
                .filter(|kept| site(&format!("https://{kept}")).as_ref() == Some(kept))
                .unwrap_or_default(),
            linked: value["linked"] == true,
            zoom: value["zoom"].as_f64().unwrap_or(1.0).clamp(ZOOM.0, ZOOM.1),
            mobile: value["mobile"] == true,
            minimized: value["minimized"] == true,
            paused: value["paused"] == true,
            after: text("after"),
        };
        // The profile names a folder.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        let fine = !spec.id.is_empty() && site(&spec.url).is_some();
        (fine && spec.profile.chars().all(plain)).then_some(spec)
    }

    fn value(&self) -> Value {
        json!({
            "id": self.id,
            "board": self.board,
            "url": self.url,
            "at": self.at,
            "name": self.name,
            "profile": self.profile,
            "kept_with": self.kept_with,
            "linked": self.linked,
            "zoom": self.zoom,
            "mobile": self.mobile,
            "minimized": self.minimized,
            "paused": self.paused,
            "after": self.after,
        })
    }

    /// Its page went on to `at`. Whether that is somewhere else.
    fn moved_to(&mut self, at: &str) -> bool {
        // What isn't on the web, such as an empty page, is no place to start.
        if host(at).is_none() {
            return false;
        }
        let at = if at == self.url { "" } else { at };
        let moved = self.at != at;
        if moved {
            self.at = at.to_string();
        }
        moved
    }

    /// What it is called.
    pub fn title(&self) -> String {
        match self.name.is_empty() {
            true => site(&self.url).unwrap_or_default(),
            false => self.name.clone(),
        }
    }

    /// What its column says it is: the name it was given, or what the page
    /// itself is `titled`.
    fn heading(&self, titled: &str) -> String {
        match self.name.is_empty() && !titled.is_empty() {
            true => titled.to_string(),
            false => self.title(),
        }
    }

    /// All of what it is, as its heading may be cut short, and where it is
    /// `at`, as a page may be titled anything.
    fn tip(&self, titled: &str, profile: Option<&Profile>, at: &str) -> String {
        let mut first = self.heading(titled);
        if let Some(profile) = profile {
            first = format!("{first} · {}", profile.name);
        }
        match self.name.is_empty() || titled.is_empty() {
            true => format!("{first}\n{at}"),
            false => format!("{first}\n{titled}\n{at}"),
        }
    }

    /// The site the user chose to have on the board.
    pub fn chosen_site(&self) -> Option<String> {
        site(&self.url).filter(|_| !self.linked)
    }

    /// The site it shares cookies and storage with, without a profile.
    fn kept_site(&self) -> String {
        match self.kept_with.is_empty() {
            true => site(&self.url).unwrap_or_default(),
            false => self.kept_with.clone(),
        }
    }

    /// What a link to `url` opens aside, on a page of this that is `at`: as
    /// signed in as the page is where it stays on its site.
    fn led_aside(&self, url: &str, at: Option<&str>) -> Spec {
        let stays = self.profile.is_empty() && at.and_then(site) == site(url);
        Spec {
            url: url.to_string(),
            at: String::new(),
            name: String::new(),
            kept_with: if stays {
                self.kept_site()
            } else {
                String::new()
            },
            linked: true,
            minimized: false,
            paused: false,
            ..self.clone()
        }
    }

    /// The folder its cookies and storage are in.
    pub fn folder(&self) -> String {
        match self.profile.is_empty() {
            true => format!("site-{}", self.kept_site()),
            false => super::web_profiles::folder(&self.profile),
        }
    }
}

/// A column of a board, of mail or a web page by its ID.
#[derive(Clone, Debug, PartialEq)]
pub enum Placed {
    Mail(ColumnSpec),
    Web(String),
}

/// The columns of a board in order: each web page after the column it is
/// kept with, or at the end where that is gone.
fn arrange(mail: &[ColumnSpec], web: &[Spec]) -> Vec<Placed> {
    let after = |key: &str| {
        web.iter()
            .filter(move |spec| spec.after == key)
            .map(|spec| Placed::Web(spec.id.clone()))
            .collect::<Vec<_>>()
    };
    let mut order = after("");
    for column in mail {
        order.push(Placed::Mail(column.clone()));
        order.extend(after(&column.key()));
    }
    for spec in web {
        let placed = Placed::Web(spec.id.clone());
        if !order.contains(&placed) {
            order.push(placed);
        }
    }
    order
}

/// What a web page comes after once the mail columns changed: the same one,
/// the one now in its place, or the nearest before it that is left.
fn moved_on(after: &str, before: &[String], now: &[String]) -> String {
    let left = |key: &String| now.contains(key);
    let Some(at) = before.iter().position(|key| key == after) else {
        return after.to_string();
    };
    if left(&before[at]) {
        return after.to_string();
    }
    if before.len() == now.len() && !before.contains(&now[at]) {
        return now[at].clone();
    }
    let nearest = before[..at].iter().rev().find(|key| left(key));
    nearest.cloned().unwrap_or_default()
}

/// The columns of a board, as `arrange` has them, with one of its web pages last.
fn arrange_last(mail: &[ColumnSpec], web: &[Spec], id: &str) -> Vec<Placed> {
    let last = Placed::Web(id.to_string());
    let mut order = arrange(mail, web);
    order.retain(|placed| *placed != last);
    order.push(last);
    order
}

/// `order` with the web page `twin` right after `id`.
fn beside(mut order: Vec<Placed>, id: &str, twin: &str) -> Vec<Placed> {
    let of = Placed::Web(id.to_string());
    let at = order.iter().position(|placed| *placed == of);
    let to = at.map_or(order.len(), |at| at + 1);
    order.insert(to, Placed::Web(twin.to_string()));
    order
}

/// Where a page was when it was let go of, to go on from there.
#[derive(Clone)]
pub struct Left {
    /// With what it went through before, and how far it was scrolled.
    state: Option<webkit::WebViewSessionState>,
    title: String,
    at: String,
}

impl Left {
    /// Where the page of `spec` was as the app ended; None at its own address.
    fn kept(spec: &Spec) -> Option<Left> {
        (!spec.at.is_empty()).then(|| Left {
            state: None,
            title: String::new(),
            at: spec.at.clone(),
        })
    }

    /// Where `page` is; None where it got nowhere yet.
    pub fn of(page: &webkit::WebView) -> Option<Left> {
        let at = page.uri().filter(|url| host(url).is_some())?;
        Some(Left {
            state: page.session_state(),
            title: page.title().unwrap_or_default().trim().to_string(),
            at: at.to_string(),
        })
    }
}

/// Have `page` go on from where it was `left`, or start at `url`.
pub fn go_on(page: &webkit::WebView, left: Option<Left>, url: &str) {
    let state = left.as_ref().and_then(|left| left.state.as_ref());
    if let Some(state) = state {
        page.restore_session_state(state);
    }
    let last = page
        .back_forward_list()
        .and_then(|list| list.current_item());
    match (last, left) {
        (Some(last), _) => page.go_to_back_forward_list_item(&last),
        (None, Some(left)) => page.load_uri(&left.at),
        (None, None) => page.load_uri(url),
    }
}

pub struct WebColumn {
    pub spec: Spec,
    pub widget: gtk::Box,
    slot: adw::Bin,
    /// Where the link under the pointer goes.
    address: gtk::Label,
    icon: gtk::Image,
    title: gtk::Label,
    /// Its profile's icon.
    badge: Option<gtk::Image>,
    back: gtk::Button,
    /// None until it is first on screen, and while minimized or paused: a
    /// page takes too much memory to keep out of sight.
    page: RefCell<Option<webkit::WebView>>,
    left: RefCell<Option<Left>>,
    minimized: Rc<Cell<bool>>,
    paused: Cell<bool>,
    /// Whether a link opened it since the app started.
    from_link: Cell<bool>,
    /// Minimizes it, or widens it.
    turn: OnceCell<Rc<dyn Fn(bool)>>,
}

impl WebColumn {
    /// Look as its profile now does, with the page left as it is.
    pub fn follow_profile(&self, profile: &Profile) {
        let Some(badge) = &self.badge else {
            return;
        };
        profile.color_only(&self.widget);
        profile.show_in(badge);
    }

    /// What its page is titled; empty for none.
    fn titled(&self) -> String {
        if let Some(left) = self.left.borrow().as_ref().filter(|_| self.paused.get()) {
            return left.title.clone();
        }
        let title = self.page.borrow().as_ref().and_then(|page| page.title());
        title.map_or_else(String::new, |title| title.trim().to_string())
    }

    fn show_title(&self) {
        self.title.set_label(&self.spec.heading(&self.titled()));
    }

    /// The address its page is at, or starts from.
    pub fn at(&self) -> String {
        if let Some(left) = self.left.borrow().as_ref() {
            return left.at.clone();
        }
        let at = self.page.borrow().as_ref().and_then(|page| page.uri());
        let at = at.filter(|url| host(url).is_some());
        at.map_or_else(|| self.spec.url.clone(), |url| url.to_string())
    }

    pub fn is_loaded(&self) -> bool {
        self.page.borrow().is_some()
    }

    /// Where its page is now, to go on from there. One that got nowhere yet
    /// starts over, from where it was to go on.
    fn stands(&self) -> Option<Left> {
        let page = self.page.borrow().clone();
        match page.filter(|page| page.uri().is_some()) {
            Some(page) => Some(Left {
                state: page.session_state(),
                title: self.titled(),
                at: self.at(),
            }),
            None => self.left.borrow().clone(),
        }
    }

    /// Let go of the page, to go on from where it is later.
    fn leave(&self) {
        let left = self.stands();
        self.unload();
        self.left.replace(left);
    }

    /// Let go of the page and what it runs in, and of where it was.
    pub fn unload(&self) {
        self.left.take();
        self.slot.set_child(None::<&gtk::Widget>);
        self.back.set_sensitive(false);
        // WebKit would keep its process a while, for another page.
        if let Some(page) = self.page.take() {
            take_away(&page);
            page.terminate_web_process();
        }
        self.show_title();
    }
}

#[derive(Default)]
pub struct WebColumns {
    /// Those of every board.
    pub specs: RefCell<Vec<Spec>>,
    /// The profiles the user made.
    pub profiles: RefCell<Vec<Profile>>,
    /// Those drawn so far. One of a board not shown now keeps its page.
    pub columns: RefCell<Vec<Rc<WebColumn>>>,
    pub sessions: RefCell<BTreeMap<String, webkit::NetworkSession>>,
    /// What pages notified of and wasn't closed yet.
    pub notices: RefCell<BTreeMap<String, webkit::Notification>>,
    /// The windows showing pages.
    pub windows: RefCell<Vec<WebWindow>>,
    /// The column to show once the boards are read, as a notification started
    /// the app.
    pub awaited: RefCell<Option<String>>,
    /// Saves where pages went on to, once they stay there.
    moved: Cell<Option<glib::SourceId>>,
}

/// How long that waits: a page may change its address as it is scrolled.
const MOVED: std::time::Duration = std::time::Duration::from_millis(500);

impl WebColumns {
    fn of_board(&self, board: &str) -> Vec<Spec> {
        let specs = self.specs.borrow();
        let of_it = specs.iter().filter(|spec| spec.board == board);
        of_it.cloned().collect()
    }

    pub fn widget(&self, id: &str) -> Option<gtk::Box> {
        let columns = self.columns.borrow();
        let column = columns.iter().find(|column| column.spec.id == id);
        column.map(|column| column.widget.clone())
    }

    /// The widgets of those on screen, and whether each is minimized.
    pub fn widgets(&self) -> Vec<(gtk::Box, bool)> {
        let columns = self.columns.borrow();
        let shown = columns
            .iter()
            .filter(|column| column.widget.parent().is_some());
        shown
            .map(|column| (column.widget.clone(), column.minimized.get()))
            .collect()
    }

    /// Connect every page through `proxy`, as the app's was changed.
    pub fn follow_proxy(&self, proxy: &Value) {
        for session in self.sessions.borrow().values() {
            follow_proxy(session, proxy);
        }
    }
}

impl Window {
    pub(super) fn read_web_columns(&self) {
        self.read_web_profiles();
        let kept = self.here.get(WEB_COLUMNS);
        let specs = kept.as_array().into_iter().flatten().filter_map(Spec::read);
        self.board.web.specs.replace(specs.collect());
    }

    pub(super) fn save_web_columns(&self) {
        let specs = self.board.web.specs.borrow();
        let specs: Vec<Value> = specs.iter().map(Spec::value).collect();
        if let Err(err) = self.here.set(WEB_COLUMNS, json!(specs)) {
            eprintln!("meron-gnome: cannot save the web columns: {err}");
        }
    }

    /// Keep where a column's page went on to, for the next start.
    fn web_page_moved(self: &Rc<Self>, id: &str, at: &str) {
        let web = &self.board.web;
        {
            let mut specs = web.specs.borrow_mut();
            let Some(spec) = specs.iter_mut().find(|spec| spec.id == id) else {
                return;
            };
            if !spec.moved_to(at) {
                return;
            }
        }
        let w = Rc::downgrade(self);
        let save = glib::timeout_add_local_once(MOVED, move || {
            if let Some(w) = w.upgrade() {
                // It ran, so there is nothing left to remove.
                w.board.web.moved.take();
                w.save_web_columns();
            }
        });
        if let Some(before) = web.moved.replace(Some(save)) {
            before.remove();
        }
    }

    /// Save where pages went on to now, as the app ends.
    pub(super) fn keep_web_places(&self) {
        if let Some(waiting) = self.board.web.moved.take() {
            waiting.remove();
            self.save_web_columns();
        }
    }

    fn change_web_column(&self, id: &str, change: impl FnOnce(&mut Spec)) {
        if let Some(spec) = self
            .board
            .web
            .specs
            .borrow_mut()
            .iter_mut()
            .find(|spec| spec.id == id)
        {
            change(spec);
        }
        self.save_web_columns();
    }

    /// Every column of the board shown, in order.
    pub(super) fn arranged(&self) -> Vec<Placed> {
        self.arranged_on(&self.board.shown.borrow(), &self.columns_shown())
    }

    /// Every column of a board, whose columns of mail are `mail`, in order.
    pub(super) fn arranged_on(&self, board: &str, mail: &[ColumnSpec]) -> Vec<Placed> {
        arrange(mail, &self.board.web.of_board(board))
    }

    /// Keep the web pages of a board where `order` has them.
    pub(super) fn keep_web_order(&self, order: &[Placed]) {
        let mut specs = self.board.web.specs.borrow_mut();
        let mut after = String::new();
        for placed in order {
            match placed {
                Placed::Mail(column) => after = column.key(),
                Placed::Web(id) => {
                    // At the end, so those after the same column are in order.
                    if let Some(at) = specs.iter().position(|spec| spec.id == *id) {
                        let mut spec = specs.remove(at);
                        spec.after = after.clone();
                        specs.push(spec);
                    }
                }
            }
        }
        drop(specs);
        self.save_web_columns();
    }

    /// Keep web pages in place as a board's columns of mail change.
    pub(super) fn follow_columns(&self, board: &str, before: &[ColumnSpec], now: &[ColumnSpec]) {
        let keys = |columns: &[ColumnSpec]| columns.iter().map(ColumnSpec::key).collect::<Vec<_>>();
        let (before, now) = (keys(before), keys(now));
        let mut changed = false;
        for spec in self.board.web.specs.borrow_mut().iter_mut() {
            let after = moved_on(&spec.after, &before, &now);
            if spec.board == board && spec.after != after {
                spec.after = after;
                changed = true;
            }
        }
        if changed {
            self.save_web_columns();
        }
    }

    /// A board is gone, and its web pages with it.
    pub(super) fn forget_web_columns(self: &Rc<Self>, board: &str) {
        let web = &self.board.web;
        web.specs.borrow_mut().retain(|spec| spec.board != board);
        self.save_web_columns();
        self.place_web_columns();
    }

    /// Fit the web columns drawn to those there are. Returns the widgets of
    /// those not on the board shown.
    pub(super) fn draw_web_columns(self: &Rc<Self>) -> Vec<gtk::Box> {
        let web = &self.board.web;
        let shown = self.board.shown.borrow().clone();
        let there = web.specs.borrow().clone();
        let mut kept = Vec::new();
        let mut off = Vec::new();
        for column in web.columns.take() {
            let spec = there.iter().find(|spec| spec.id == column.spec.id);
            // One changed is drawn anew.
            let same = spec.is_some_and(|spec| {
                (&spec.url, &spec.name, &spec.profile)
                    == (&column.spec.url, &column.spec.name, &column.spec.profile)
            });
            if !same {
                column.unload();
            }
            // By where it is now, as it may have moved from another board.
            if spec.is_none_or(|spec| !same || spec.board != shown) {
                off.push(column.widget.clone());
            }
            if same {
                kept.push(column);
            }
        }
        for spec in there.iter().filter(|spec| spec.board == shown) {
            if !kept.iter().any(|column| column.spec.id == spec.id) {
                kept.push(self.new_web_column(spec.clone()));
            }
        }
        web.columns.replace(kept);
        off
    }

    fn new_web_column(self: &Rc<Self>, spec: Spec) -> Rc<WebColumn> {
        let name = spec.title();
        // Which of several accounts it is.
        let profile = self.web_profile(&spec.profile);
        let icon = gtk::Image::builder()
            .icon_name("meron-globe-symbolic")
            .pixel_size(20)
            .build();
        let title = label(&name, &["heading", "column-name"]);
        title.set_hexpand(true);
        title.set_max_width_chars(1);
        let button = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build()
        };
        let back = button("go-previous-symbolic", t("buttons.back"));
        back.set_sensitive(false);
        let reload = button("view-refresh-symbolic", t("gnome.web.reload"));
        let minimize = column_fold::button();
        let menu = self.web_column_menu(&spec.id);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("kanban-head");
        head.append(&icon);
        let badge = profile.as_ref().map(Profile::image);
        if let Some(badge) = &badge {
            head.append(badge);
        }
        head.append(&title);
        head.append(&back);
        head.append(&reload);
        head.append(&minimize);
        head.append(&menu);
        let slot = adw::Bin::builder().vexpand(true).build();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("kanban-column");
        widget.set_hexpand(false);
        // The page's corners are cut to the column's.
        widget.set_overflow(gtk::Overflow::Hidden);
        if let Some(profile) = &profile {
            widget.add_css_class("with-profile");
            profile.color_only(&widget);
        }
        widget.append(&head);
        let (shown, address) = with_address(&slot);
        widget.append(&shown);
        let paused = Cell::new(spec.paused);
        let left = RefCell::new(Left::kept(&spec));
        let column = Rc::new(WebColumn {
            spec,
            widget,
            slot,
            address,
            icon,
            title: title.clone(),
            badge,
            back: back.clone(),
            page: RefCell::default(),
            left,
            minimized: Rc::default(),
            paused,
            from_link: Cell::default(),
            turn: OnceCell::new(),
        });
        self.make_draggable(&column.widget, &head);

        title.set_has_tooltip(true);
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        title.connect_query_tooltip(move |_, _, _, _, tooltip| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return false;
            };
            let profile = w.web_profile(&c.spec.profile);
            let tip = c.spec.tip(&c.titled(), profile.as_ref(), &c.at());
            tooltip.set_text(Some(&tip));
            true
        });
        let edit = gtk::GestureClick::new();
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        edit.connect_pressed(move |_, presses, _, _| {
            if let (2, Some(w), Some(c)) = (presses, w.upgrade(), c.upgrade()) {
                w.edit_web_column(&c.spec.id);
            }
        });
        title.add_controller(edit);
        let c = Rc::downgrade(&column);
        back.connect_clicked(move |_| {
            let page = c.upgrade().and_then(|c| c.page.borrow().clone());
            if let Some(page) = page {
                page.go_back();
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        reload.connect_clicked(move |_| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            if c.paused.get() {
                return w.pause_web_column(&c, false);
            }
            let page = c.page.borrow().clone();
            match page {
                Some(page) if page.uri().is_some() => page.reload(),
                _ => {
                    c.unload();
                    w.load_web_column(&c);
                }
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        let turned = move |minimized: bool| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            w.change_web_column(&c.spec.id, |spec| spec.minimized = minimized);
            match minimized {
                true => c.leave(),
                false => w.load_web_column(&c),
            }
        };
        let w = Rc::downgrade(self);
        let turn = column_fold::foldable(
            &column.widget,
            &head,
            &minimize,
            &title,
            &[
                title.clone().upcast(),
                back.upcast(),
                reload.upcast(),
                menu.upcast(),
                shown.upcast(),
            ],
            &column.minimized,
            column.spec.minimized,
            move |widget, minimized| {
                if let Some(w) = w.upgrade() {
                    w.board.fit(widget, minimized);
                }
            },
            turned,
        );
        let _ = column.turn.set(turn);
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        column.widget.connect_map(move |_| {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.load_web_column(&c);
            }
        });
        column
    }

    /// Let go of a column's page until the user wants it back, or get it back.
    fn pause_web_column(self: &Rc<Self>, column: &Rc<WebColumn>, pause: bool) {
        self.change_web_column(&column.spec.id, |spec| spec.paused = pause);
        column.paused.set(pause);
        if pause {
            column.leave();
            column.show_title();
        }
        self.load_web_column(column);
    }

    /// Say in place of the page that it is paused, with a way to go on.
    fn show_paused(self: &Rc<Self>, column: &Rc<WebColumn>) {
        let resume = pill(t("chats.resume"));
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
        resume.connect_clicked(move |_| {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.pause_web_column(&c, false);
            }
        });
        let says = adw::StatusPage::builder()
            .icon_name("media-playback-pause-symbolic")
            .title(t("settings.account.paused"))
            .css_classes(["compact"])
            .child(&resume)
            .build();
        column.slot.set_child(Some(&says));
    }

    /// What keeps the cookies and storage in `folder`, one for all its pages.
    pub(super) fn web_session_in(
        self: &Rc<Self>,
        folder: &str,
    ) -> std::io::Result<webkit::NetworkSession> {
        let known = self.board.web.sessions.borrow().get(folder).cloned();
        if let Some(session) = known {
            return Ok(session);
        }
        let session = self.web_session(&self.web_folder().join(folder))?;
        let mut sessions = self.board.web.sessions.borrow_mut();
        sessions.insert(folder.to_string(), session.clone());
        Ok(session)
    }

    /// Opens the links of a page of `spec` in a column beside it, or a window,
    /// with the same profile.
    pub(super) fn opens_aside(self: &Rc<Self>, spec: &Spec) -> Open {
        let (w, spec) = (Rc::downgrade(self), spec.clone());
        Rc::new(move |page, url, to| {
            let Some(w) = w.upgrade() else { return };
            let link = w.as_it_is(&spec).led_aside(url, page.uri().as_deref());
            match to {
                Aside::Column => {
                    if let Some(column) = w.put_beside(link, None) {
                        column.from_link.set(true);
                    }
                }
                Aside::Window => w.open_web_window(link, None),
            }
        })
    }

    /// `spec` where its column is now and looking as that does: both change
    /// without it being drawn anew.
    pub(super) fn as_it_is(&self, spec: &Spec) -> Spec {
        let specs = self.board.web.specs.borrow();
        let now = specs.iter().find(|now| now.id == spec.id);
        let mut spec = spec.clone();
        if let Some(now) = now {
            spec.board = now.board.clone();
            (spec.zoom, spec.mobile) = (now.zoom, now.mobile);
        }
        spec
    }

    /// Take away what was opened for a file alone, which is being saved.
    pub(super) fn drop_empty_page(self: &Rc<Self>, page: webkit::WebView) {
        let w = self.clone();
        // Not while WebKit still tells of the file.
        glib::idle_add_local_once(move || {
            let columns = w.board.web.columns.borrow().clone();
            let of_it = columns
                .iter()
                .find(|column| column.page.borrow().as_ref() == Some(&page));
            match of_it {
                Some(column) if column.from_link.get() => w.remove_web_column(&column.spec.id),
                Some(_) => {}
                None => {
                    if let Some(window) = page.root().and_downcast::<adw::Window>() {
                        window.close();
                    }
                }
            }
        });
    }

    fn remove_web_column(self: &Rc<Self>, id: &str) {
        self.board
            .web
            .specs
            .borrow_mut()
            .retain(|spec| spec.id != id);
        self.save_web_columns();
        self.place_web_columns();
    }

    /// Load a column's page, unless it is there, minimized or paused.
    pub(super) fn load_web_column(self: &Rc<Self>, column: &Rc<WebColumn>) {
        if column.minimized.get() || column.is_loaded() {
            return;
        }
        if column.paused.get() {
            return self.show_paused(column);
        }
        let spec = &column.spec;
        let folder = spec.folder();
        let session = match self.web_session_in(&folder) {
            Ok(session) => session,
            Err(err) => return self.web_page_failed(column, &err.to_string()),
        };
        let page = webkit::WebView::builder()
            .network_session(&session)
            .vexpand(true)
            .build();
        self.pass_on_notices(&page, spec, &spec.id);
        guard(&page, &self.opens_aside(spec));
        say_where_links_go(&page, &column.address);
        seem_seen(&page);
        fill_the_screen(&page, &column.slot);
        // As they are now: the column's own are from when it was drawn.
        let (zoom, mobile) = {
            let specs = self.board.web.specs.borrow();
            let now = specs.iter().find(|one| one.id == spec.id).unwrap_or(spec);
            (now.zoom, now.mobile)
        };
        page.set_zoom_level(zoom);
        if mobile {
            as_on_phone(&page);
        }
        let c = Rc::downgrade(column);
        page.connect_favicon_notify(move |page| {
            if let (Some(c), Some(icon)) = (c.upgrade(), page.favicon()) {
                c.icon.set_paintable(Some(&icon));
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
        page.connect_uri_notify(move |page| {
            let Some(c) = c.upgrade() else { return };
            c.back.set_sensitive(c.is_loaded() && page.can_go_back());
            // Not one let go of already.
            if c.page.borrow().as_ref() == Some(page)
                && let (Some(w), Some(at)) = (w.upgrade(), page.uri())
            {
                w.web_page_moved(&c.spec.id, &at);
            }
        });
        let c = Rc::downgrade(column);
        page.connect_title_notify(move |_| {
            // It has none for a moment as another page loads.
            if let Some(c) = c.upgrade().filter(|c| !c.titled().is_empty()) {
                c.show_title();
            }
        });
        let c = Rc::downgrade(column);
        page.connect_load_changed(move |page, now| {
            if let Some(c) = c.upgrade() {
                c.back.set_sensitive(c.is_loaded() && page.can_go_back());
                if now == webkit::LoadEvent::Finished {
                    c.show_title();
                }
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
        page.connect_web_process_terminated(move |_, why| {
            if why == webkit::WebProcessTerminationReason::TerminatedByApi {
                return;
            }
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.web_page_failed(&c, "");
            }
        });
        column.slot.set_child(Some(&page));
        column.page.replace(Some(page.clone()));
        let (w, column) = (self.clone(), column.clone());
        glib::spawn_future_local(async move {
            // Never around a proxy that is set.
            match w.app_proxy().await {
                Ok(proxy) => {
                    follow_proxy(&session, &proxy);
                    // Let go of again meanwhile.
                    if column.page.borrow().as_ref() != Some(&page) {
                        return;
                    }
                    let left = column.left.take();
                    go_on(&page, left, &column.spec.url);
                }
                Err(err) => {
                    // It got nowhere, so it still goes on from there.
                    let left = column.left.take();
                    w.web_page_failed(&column, &err);
                    column.left.replace(left);
                }
            }
        });
    }

    /// Say in place of the page that it is gone, with a way to try again.
    fn web_page_failed(self: &Rc<Self>, column: &Rc<WebColumn>, why: &str) {
        column.unload();
        let again = pill(t("updates.retry"));
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(column));
        again.connect_clicked(move |_| {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.load_web_column(&c);
            }
        });
        let says = adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .title(t("gnome.web.stopped"))
            .description(glib::markup_escape_text(why))
            .css_classes(["compact"])
            .child(&again)
            .build();
        column.slot.set_child(Some(&says));
    }

    fn web_column_menu(self: &Rc<Self>, id: &str) -> gtk::MenuButton {
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(t("kanban.actions.columnActions"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        // Made as it opens, as a page is either paused or resumed.
        let (w, id) = (Rc::downgrade(self), id.to_string());
        menu.set_create_popup_func(move |menu| {
            let column = w.upgrade().and_then(|w| Some((w.web_column(&id)?, w)));
            if let Some((column, w)) = column {
                let items = w.web_column_items(&column);
                menu.set_popover(Some(&menus::popover(&items)));
            }
        });
        menu
    }

    /// What can be done with a web page's column, in groups.
    fn web_column_items(self: &Rc<Self>, column: &WebColumn) -> menus::Groups {
        let id = &column.spec.id;
        let item = |icon, text: &str, run: fn(&Rc<Window>, &str)| {
            let (w, id) = (Rc::downgrade(self), id.clone());
            Item::new(icon, text, move || {
                if let Some(w) = w.upgrade() {
                    run(&w, &id);
                }
            })
        };
        let (pause, pauses) = match column.paused.get() {
            true => ("media-playback-start-symbolic", t("chats.resume")),
            false => ("media-playback-pause-symbolic", t("chats.pauseSound")),
        };
        let mobile = {
            let specs = self.board.web.specs.borrow();
            let spec = specs.iter().find(|spec| spec.id == *id);
            spec.is_some_and(|spec| spec.mobile)
        };
        let desktop = {
            let (w, id) = (Rc::downgrade(self), id.clone());
            let text = t("gnome.web.desktopSite");
            Item::turn("computer-symbolic", text, !mobile, move |on| {
                if let Some(w) = w.upgrade() {
                    w.show_web_site(&id, !on);
                }
            })
        };
        let page = vec![
            item(
                "document-edit-symbolic",
                t("buttons.edit"),
                Window::edit_web_column,
            ),
            item(
                "web-browser-symbolic",
                t("gnome.web.openInBrowser"),
                Window::open_web_column_outside,
            ),
            item(
                "window-new-symbolic",
                t("threads.actions.openInNewWindow"),
                |w, id| {
                    if let Some(column) = w.web_column(id) {
                        let mut spec = w.as_it_is(&column.spec);
                        (spec.minimized, spec.paused) = (false, false);
                        w.open_web_window(spec, column.stands());
                    }
                },
            ),
            item(
                "meron-link-symbolic",
                t("feeds.copyUrl"),
                Window::copy_web_address,
            ),
            self.open_in_profile_item(id),
            item(pause, pauses, |w, id| {
                if let Some(column) = w.web_column(id) {
                    w.pause_web_column(&column, !column.paused.get());
                }
            }),
        ];
        let looks = vec![
            item("zoom-in-symbolic", t("avatar.zoomIn"), |w, id| {
                w.zoom_web_column(id, ZOOM_STEP)
            }),
            item("zoom-out-symbolic", t("avatar.zoomOut"), |w, id| {
                w.zoom_web_column(id, -ZOOM_STEP)
            }),
            desktop,
        ];
        let clear = item(
            "edit-clear-all-symbolic",
            t("gnome.web.clearData"),
            Window::clear_web_data,
        );
        let kept = vec![clear.danger()];
        let mut whole = vec![item(
            "edit-copy-symbolic",
            t("gnome.web.duplicate"),
            Window::duplicate_web_column,
        )];
        let id = column.spec.id.clone();
        whole.extend(
            self.move_to_board_item(|_| false, move |w, board| w.move_web_column_to(&id, board)),
        );
        whole.push(item(
            "window-close-symbolic",
            t("kanban.actions.hideColumn"),
            Window::remove_web_column,
        ));
        vec![page, looks, kept, whole]
    }

    /// The item of a web column's menu that opens its page in another profile,
    /// its own marked.
    fn open_in_profile_item(self: &Rc<Self>, id: &str) -> Item {
        let specs = self.board.web.specs.borrow();
        let own = specs.iter().find(|spec| spec.id == id);
        let own = own.map(|spec| spec.profile.clone()).unwrap_or_default();
        let choice = |icon, name: &str, profile: &str| {
            let (w, id, to) = (Rc::downgrade(self), id.to_string(), profile.to_string());
            Item::new(icon, name, move || {
                if let Some(w) = w.upgrade() {
                    w.open_in_profile(&id, &to);
                }
            })
            .on(profile == own)
        };
        let automatic = t("settings.messages.meronpanPortUseAutomatic");
        let mut choices = vec![choice("meron-globe-symbolic", automatic, "")];
        let made = self.board.web.profiles.borrow();
        choices.extend(
            made.iter()
                .map(|one| choice(one.icon_name(), &one.name, &one.id)),
        );
        let (w, id) = (Rc::downgrade(self), id.to_string());
        let new = format!("{}…", t("gnome.web.newProfile"));
        let new = Item::new("list-add-symbolic", &new, move || {
            let Some(w) = w.upgrade() else { return };
            let (this, id) = (Rc::downgrade(&w), id.clone());
            let made = move || {
                let Some(w) = this.upgrade() else { return };
                let last = w.board.web.profiles.borrow().last().cloned();
                if let Some(profile) = last {
                    w.open_in_profile(&id, &profile.id);
                }
            };
            w.web_profile_form(&w.window, None, Rc::new(made));
        });
        let groups = vec![choices, vec![new]];
        Item::more(
            "avatar-default-symbolic",
            t("gnome.web.openInProfile"),
            move |menu| {
                // There may be more of them than the screen has room for.
                gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .propagate_natural_width(true)
                    .propagate_natural_height(true)
                    .max_content_height(360)
                    .child(&menus::list(menu, &groups))
                    .build()
                    .upcast()
            },
        )
    }

    /// Have a column's page in another profile, at the address it is at.
    fn open_in_profile(self: &Rc<Self>, id: &str, profile: &str) {
        let Some(column) = self.web_column(id) else {
            return;
        };
        if column.spec.profile == profile {
            return;
        }
        // What it went through before was as someone else.
        let left = column.stands().map(|left| Left {
            state: None,
            ..left
        });
        self.change_web_column(id, |spec| {
            spec.profile = profile.to_string();
            spec.kept_with.clear();
        });
        self.place_web_columns();
        if let Some(column) = self.web_column(id) {
            column.left.replace(left);
            column.show_title();
        }
    }

    fn edit_web_column(self: &Rc<Self>, id: &str) {
        if let Some(column) = self.web_column(id) {
            self.web_page_form(Some(column.spec.clone()));
        }
    }

    /// Put a second column of a web page beside it, which goes on from where
    /// the page is.
    fn duplicate_web_column(self: &Rc<Self>, id: &str) {
        let Some(column) = self.web_column(id) else {
            return;
        };
        let twin = {
            let specs = self.board.web.specs.borrow();
            let Some(spec) = specs.iter().find(|spec| spec.id == id) else {
                return;
            };
            spec.clone()
        };
        self.put_beside(twin, column.stands());
    }

    /// Put a page in a column right after the one whose ID it comes with, or
    /// at the end of the board where that is gone. It goes on from where it
    /// was `left`.
    pub(super) fn put_beside(
        self: &Rc<Self>,
        mut spec: Spec,
        left: Option<Left>,
    ) -> Option<Rc<WebColumn>> {
        // Kept by the board's ID, which a board not stored yet loses.
        if !self.board.stored.get() {
            self.save_boards();
        }
        // Another may fill the screen.
        self.uncover_web_columns();
        if self.board_of(&spec.board).is_none() {
            spec.board = self.board_for_pages();
        }
        // Opened from a window, while the app shows something else or is out
        // of sight.
        self.window.present();
        let shown = self.board.shown.borrow().clone();
        if spec.board != shown || !self.on_board() {
            self.show_board_of(&spec.board);
        }
        let of = std::mem::replace(&mut spec.id, glib::uuid_string_random().to_string());
        let id = spec.id.clone();
        let order = beside(self.arranged(), &of, &id);
        self.board.web.specs.borrow_mut().push(spec);
        self.keep_web_order(&order);
        self.place_web_columns();
        let column = self.web_column(&id)?;
        // Before its page loads, which waits for the proxy.
        column.left.replace(left);
        column.show_title();
        self.bring_into_view(&column.widget);
        Some(column)
    }

    /// Move a web page to the end of another board, with its page as it is.
    fn move_web_column_to(self: &Rc<Self>, id: &str, board: &str) {
        let Some(to) = self.board_of(board) else {
            return;
        };
        // Kept by the board's ID, which a board not stored yet loses.
        if !self.board.stored.get() {
            self.save_boards();
        }
        self.change_web_column(id, |spec| spec.board = board.to_string());
        let web = self.board.web.of_board(board);
        self.keep_web_order(&arrange_last(&columns(&to), &web, id));
        self.place_web_columns();
        self.say(&tf("common.movedTo", &[("place", &str_of(&to, "name"))]));
    }

    pub(super) fn web_column(&self, id: &str) -> Option<Rc<WebColumn>> {
        let columns = self.board.web.columns.borrow();
        columns.iter().find(|column| column.spec.id == id).cloned()
    }

    /// Have no page of a board fill the screen, over what is to be shown.
    pub(super) fn uncover_web_columns(&self) {
        for column in self.board.web.columns.borrow().iter() {
            if let Some(page) = column.page.borrow().as_ref() {
                uncover(page);
            }
        }
    }

    /// Show the board a column is on, scrolled to it, and the page in it.
    pub(super) fn show_web_column(self: &Rc<Self>, id: &str) {
        if self.board.boards.borrow().is_empty() {
            self.board.web.awaited.replace(Some(id.to_string()));
            return;
        }
        let board = {
            let specs = self.board.web.specs.borrow();
            let spec = specs.iter().find(|spec| spec.id == id);
            spec.map(|spec| spec.board.clone())
        };
        let Some(board) = board.filter(|board| self.board_of(board).is_some()) else {
            return;
        };
        // Another may fill the screen.
        self.uncover_web_columns();
        self.show_board_of(&board);
        let Some(column) = self.web_column(id) else {
            return;
        };
        if let Some(turn) = column.turn.get().filter(|_| column.minimized.get()) {
            turn(false);
        }
        // Once the board is laid out with it.
        glib::idle_add_local_once(move || {
            let view = column.widget.ancestor(gtk::Viewport::static_type());
            if let Some(view) = view.and_downcast::<gtk::Viewport>() {
                view.scroll_to(&column.widget, None);
            }
            if let Some(page) = column.page.borrow().as_ref() {
                page.grab_focus();
            }
        });
    }

    fn open_web_column_outside(self: &Rc<Self>, id: &str) {
        let Some(column) = self.web_column(id) else {
            return;
        };
        open_uri(&self.window, &column.at());
    }

    fn copy_web_address(self: &Rc<Self>, id: &str) {
        if let Some(column) = self.web_column(id) {
            self.window.clipboard().set_text(&column.at());
            self.say(t("common.copied"));
        }
    }

    fn zoom_web_column(self: &Rc<Self>, id: &str, by: f64) {
        let mut zoom = 1.0;
        self.change_web_column(id, |spec| {
            // In whole steps, however often it is changed.
            let steps = ((spec.zoom + by) / ZOOM_STEP).round();
            spec.zoom = (steps * ZOOM_STEP).clamp(ZOOM.0, ZOOM.1);
            zoom = spec.zoom;
        });
        if let Some(column) = self.web_column(id)
            && let Some(page) = column.page.borrow().as_ref()
        {
            page.set_zoom_level(zoom);
        }
    }

    /// Show a column's site as phones have it, or as desktops do.
    fn show_web_site(self: &Rc<Self>, id: &str, mobile: bool) {
        self.change_web_column(id, |spec| spec.mobile = mobile);
        if let Some(column) = self.web_column(id) {
            // From its own address, as where it is may be for one of them only.
            column.unload();
            self.load_web_column(&column);
        }
    }

    /// Clear what a column's profile keeps, if the user is sure.
    fn clear_web_data(self: &Rc<Self>, id: &str) {
        let Some(column) = self.web_column(id) else {
            return;
        };
        let w = self.clone();
        glib::spawn_future_local(async move {
            let sure = ask::confirm(
                &w.window,
                t("gnome.web.clearData"),
                t("gnome.web.clearDataHint"),
                t("settings.storage.clearButton"),
                true,
            )
            .await;
            if sure {
                w.clear_web_folders(vec![column.spec.folder()]).await;
            }
        });
    }

    /// Clear what is kept in `folders`, each of a profile or a site.
    pub(super) async fn clear_web_folders(self: &Rc<Self>, folders: Vec<String>) {
        let web = &self.board.web;
        let columns = web.columns.borrow().clone();
        let of_them: Vec<_> = columns
            .into_iter()
            .filter(|column| folders.contains(&column.spec.folder()))
            .collect();
        // A page still there would write some of it back.
        of_them.iter().for_each(|column| column.unload());
        self.close_web_windows(&folders);
        for folder in folders {
            let session = web.sessions.borrow().get(&folder).cloned();
            let kept = session.and_then(|session| session.website_data_manager());
            let cleared = match kept {
                Some(kept) => clear(&kept).await,
                // Not in use since the app started.
                None => self.remove_web_folder(&folder),
            };
            if let Err(err) = cleared {
                self.say_in_front(&because(t("gnome.web.clearData"), &err));
            }
        }
        for column in of_them.iter().filter(|column| column.widget.is_mapped()) {
            self.load_web_column(column);
        }
    }

    pub(super) fn add_web_page(self: &Rc<Self>) {
        self.web_page_form(None);
    }

    /// Ask for a page to add, or change the one of `column`.
    fn web_page_form(self: &Rc<Self>, column: Option<Spec>) {
        let entry = |title: &str, text: Option<&String>| {
            adw::EntryRow::builder()
                .title(title)
                .text(text.map(String::as_str).unwrap_or_default())
                .build()
        };
        let address = entry(t("gnome.web.address"), column.as_ref().map(|c| &c.url));
        address.set_input_purpose(gtk::InputPurpose::Url);
        let name = entry(t("feeds.name"), column.as_ref().map(|c| &c.name));
        let made = self.board.web.profiles.borrow().clone();
        let mut names = vec![t("settings.messages.meronpanPortUseAutomatic").to_string()];
        names.extend(made.iter().map(|profile| profile.name.clone()));
        names.push(format!("{}…", t("gnome.web.newProfile")));
        let new = names.len() as u32 - 1;
        let at = column.as_ref().and_then(|column| {
            let at = made.iter().position(|made| made.id == column.profile)?;
            Some(at as u32 + 1)
        });
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let profile = adw::ComboRow::builder()
            .title(t("settings.account.profile"))
            .model(&gtk::StringList::new(&names))
            .selected(at.unwrap_or_default())
            .build();
        let look = Look::new(&Profile::new(&made));
        for row in look.rows() {
            profile
                .bind_property("selected", &row, "visible")
                .transform_to(move |_, at: u32| Some(at == new))
                .sync_create()
                .build();
        }
        let group = adw::PreferencesGroup::new();
        group.add(&address);
        group.add(&name);
        let kept = adw::PreferencesGroup::builder()
            .description(t("gnome.web.profileHint"))
            .build();
        kept.add(&profile);
        for row in look.rows() {
            kept.add(&row);
        }

        let (title, action) = match column {
            Some(_) => (t("buttons.edit"), t("buttons.save")),
            None => (t("gnome.web.page"), t("common.add")),
        };
        let w = self.clone();
        let (typed, wanted, picked) = (address.clone(), name.clone(), profile.clone());
        let called = look.name.clone();
        let (dialog, done) = feeds::form(title, action, &[&group, &kept], move || {
            let url = web_address(&typed.text()).unwrap_or_default();
            let profile = match picked.selected() {
                0 => String::new(),
                at if at == new => {
                    let made = look.profile();
                    let id = made.id.clone();
                    w.keep_web_profile(made);
                    id
                }
                at => made[at as usize - 1].id.clone(),
            };
            w.keep_web_page(column.as_ref(), url, wanted.text().trim(), profile);
            async { Ok(()) }
        });
        let ready = {
            let (address, profile) = (address.downgrade(), profile.downgrade());
            let (called, done) = (called.downgrade(), done.downgrade());
            Rc::new(move || {
                let (Some(address), Some(profile), Some(called), Some(done)) = (
                    address.upgrade(),
                    profile.upgrade(),
                    called.upgrade(),
                    done.upgrade(),
                ) else {
                    return;
                };
                let known = profile.selected() != new || !called.text().trim().is_empty();
                done.set_sensitive(known && web_address(&address.text()).is_some());
            })
        };
        ready();
        for entry in [&address, &called] {
            let ready = ready.clone();
            entry.connect_changed(move |_| ready());
        }
        profile.connect_selected_notify(move |_| ready());
        for entry in [&address, &name, &called] {
            let done = done.downgrade();
            entry.connect_entry_activated(move |_| {
                if let Some(done) = done.upgrade().filter(|done| done.is_sensitive()) {
                    done.emit_clicked();
                }
            });
        }
        dialog.present(Some(&self.window));
        address.grab_focus();
    }

    /// Add a page at the end of the board shown, or change the one of
    /// `column`.
    fn keep_web_page(
        self: &Rc<Self>,
        column: Option<&Spec>,
        url: String,
        name: &str,
        profile: String,
    ) {
        // Kept by the board's ID, which a board not stored yet loses.
        if !self.board.stored.get() {
            self.save_boards();
        }
        let name = name.to_string();
        match column {
            Some(column) => self.change_web_column(&column.id, |spec| {
                if spec.url != url || spec.profile != profile {
                    spec.kept_with.clear();
                    spec.at.clear();
                }
                spec.linked &= spec.url == url;
                (spec.url, spec.name, spec.profile) = (url, name, profile);
            }),
            None => {
                let mut order = self.arranged();
                let id = glib::uuid_string_random().to_string();
                self.board.web.specs.borrow_mut().push(Spec {
                    id: id.clone(),
                    board: self.board.shown.borrow().clone(),
                    url,
                    at: String::new(),
                    name,
                    profile,
                    kept_with: String::new(),
                    linked: false,
                    zoom: 1.0,
                    mobile: false,
                    minimized: false,
                    paused: false,
                    after: String::new(),
                });
                order.push(Placed::Web(id));
                self.keep_web_order(&order);
            }
        }
        self.place_web_columns();
    }
}

/// A button in place of a page.
fn pill(says: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(says)
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build()
}

/// The web address `typed` is, with or without its scheme.
fn web_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let url = match typed.contains("://") {
        true => typed.to_string(),
        false => format!("https://{typed}"),
    };
    let one = !typed.is_empty() && !typed.contains(char::is_whitespace);
    (one && site(&url).is_some()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, after: &ColumnSpec) -> Spec {
        let after = after.key();
        let value = json!({ "id": id, "board": "b", "url": "https://x.com", "after": after });
        Spec::read(&value).unwrap()
    }

    fn mail() -> [ColumnSpec; 3] {
        ["INBOX", "Work", "Done"].map(|folder| ColumnSpec::new("me", folder))
    }

    #[test]
    fn a_column_is_headed_by_its_name_or_the_title_of_its_page() {
        let [inbox, ..] = mail();
        let mut spec = page("one", &inbox);
        let at = "https://x.com/home";
        assert_eq!(spec.heading(""), "x.com");
        assert_eq!(spec.heading("(2) Home / X"), "(2) Home / X");
        assert_eq!(spec.tip("Home / X", None, at), format!("Home / X\n{at}"));
        spec.name = "News".into();
        assert_eq!(spec.heading("Home / X"), "News");
        assert_eq!(spec.tip("", None, at), format!("News\n{at}"));
        assert_eq!(
            spec.tip("Home / X", None, at),
            format!("News\nHome / X\n{at}")
        );
    }

    #[test]
    fn a_page_is_kept_as_it_was() {
        let [inbox, ..] = mail();
        let mut spec = page("one", &inbox);
        assert!(!spec.mobile);
        (spec.zoom, spec.mobile) = (1.3, true);
        (spec.minimized, spec.paused) = (true, true);
        assert_eq!(Spec::read(&spec.value()), Some(spec.clone()));
        assert_eq!(spec.folder(), "site-x.com");
        spec.profile = "ab-1".into();
        assert_eq!(spec.folder(), "profile-ab-1");
        spec.profile = "../..".into();
        assert_eq!(Spec::read(&spec.value()), None);
        assert_eq!(
            Spec::read(&json!({ "id": "a", "url": "file:///etc" })),
            None
        );
    }

    #[test]
    fn a_page_goes_on_from_where_it_was() {
        let [inbox, ..] = mail();
        let mut spec = page("one", &inbox);
        assert!(Left::kept(&spec).is_none());
        assert!(spec.moved_to("https://x.com/nonbili"));
        assert!(!spec.moved_to("https://x.com/nonbili"));
        assert!(!spec.moved_to("about:blank"));
        let again = Spec::read(&spec.value()).unwrap();
        assert_eq!(again, spec);
        assert_eq!(again.url, "https://x.com");
        assert_eq!(Left::kept(&again).unwrap().at, "https://x.com/nonbili");
        // What a link opens is somewhere of its own.
        assert_eq!(spec.led_aside("https://x.com/a", None).at, "");
        // Back at its own address.
        assert!(spec.moved_to("https://x.com"));
        assert!(Left::kept(&spec).is_none());
        let mut value = spec.value();
        value["at"] = json!("file:///etc");
        assert_eq!(Spec::read(&value).unwrap().at, "");
    }

    #[test]
    fn a_link_stays_signed_in_on_the_site_it_is_on() {
        let [inbox, ..] = mail();
        let from = page("one", &inbox);
        assert_eq!(from.chosen_site().unwrap(), "x.com");
        let at = Some("https://b.test/here");
        // The column went on to another site, and signed in there.
        let same = from.led_aside("https://b.test/more", at);
        assert_eq!(same.folder(), "site-x.com");
        assert_eq!(same.chosen_site(), None);
        assert_eq!(Spec::read(&same.value()), Some(same.clone()));
        assert_eq!(same.led_aside("https://b.test/", at).folder(), "site-x.com");
        let other = same.led_aside("https://c.test/", at);
        assert_eq!(other.folder(), "site-c.test");
        let mut value = same.value();
        value["kept_with"] = json!("../../x");
        assert_eq!(Spec::read(&value).unwrap().folder(), "site-b.test");
    }

    #[test]
    fn pages_go_after_their_columns() {
        let mail = mail();
        let [inbox, work, done] = mail.clone();
        let mut first = page("first", &inbox);
        first.after.clear();
        let gone = page("gone", &ColumnSpec::new("me", "Old"));
        let web = [gone, page("a", &work), first, page("b", &work)];
        let id = |id: &str| Placed::Web(id.into());
        assert_eq!(
            arrange(&mail, &web),
            [
                id("first"),
                Placed::Mail(inbox),
                Placed::Mail(work),
                id("a"),
                id("b"),
                Placed::Mail(done),
                id("gone"),
            ]
        );
    }

    #[test]
    fn pages_stay_in_place_as_columns_change() {
        let keys = |all: &[&str]| all.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        let before = keys(&["a", "b", "c"]);
        // Moved, switched to another folder, taken away.
        assert_eq!(moved_on("b", &before, &keys(&["c", "b", "a"])), "b");
        assert_eq!(moved_on("b", &before, &keys(&["a", "x", "c"])), "x");
        assert_eq!(moved_on("b", &before, &keys(&["a", "c"])), "a");
        assert_eq!(moved_on("a", &before, &keys(&["b", "c"])), "");
        assert_eq!(moved_on("", &before, &keys(&["b"])), "");
    }

    #[test]
    fn a_page_moved_to_a_board_is_its_last() {
        let mail = mail();
        let [inbox, _, done] = mail.clone();
        let gone = page("gone", &ColumnSpec::new("me", "Old"));
        let web = [page("moved", &inbox), gone, page("there", &done)];
        let id = |id: &str| Placed::Web(id.into());
        let order = arrange_last(&mail, &web, "moved");
        assert_eq!(order[3..], [id("there"), id("gone"), id("moved")]);
        let order = arrange_last(&[], &web, "moved");
        assert_eq!(order, [id("gone"), id("there"), id("moved")]);
    }

    #[test]
    fn a_duplicate_goes_right_after_its_page() {
        let mail = mail();
        let [inbox, work, done] = mail.clone();
        let web = [page("a", &work), page("b", &work)];
        let id = |id: &str| Placed::Web(id.into());
        assert_eq!(
            beside(arrange(&mail, &web), "a", "twin"),
            [
                Placed::Mail(inbox),
                Placed::Mail(work),
                id("a"),
                id("twin"),
                id("b"),
                Placed::Mail(done),
            ]
        );
    }

    #[test]
    fn an_address_may_lack_its_scheme() {
        assert_eq!(web_address(" x.com/home ").unwrap(), "https://x.com/home");
        assert_eq!(web_address("http://a.test").unwrap(), "http://a.test");
        for wrong in ["", "two words", "file:///etc/passwd", "https://"] {
            assert_eq!(web_address(wrong), None, "{wrong}");
        }
    }
}
