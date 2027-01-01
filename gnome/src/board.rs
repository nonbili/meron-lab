//! The kanban board, as in Meron: one column per folder (unified, or of one
//! account), threads as cards, and the conversation opening beside the board
//! in the same tabbed reading pane the mail view uses.

use super::board_column::refused;
use super::board_search::OwnFilter;
use super::boards::{Card, ColumnSpec, columns};
use super::chat_sources::{Source, space_of};
use super::i18n::{because, t};
use super::marks::{Mark, Marks, Stored};
use super::menus::{self, Item};
use super::more::Pager;
use super::web_columns::Placed;
use super::{FOLDER_FILTER_FROM, FOLDERS, Load, Window, folders, is_feeds, label, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

pub struct Column {
    pub(super) spec: ColumnSpec,
    pub(super) widget: gtk::Box,
    pub(super) avatar: adw::Avatar,
    /// The name its avatar was last given, in a column of chats.
    pub(super) avatar_name: RefCell<String>,
    /// Which service the chats of a column of them are on.
    pub(super) service: gtk::Image,
    pub title: gtk::Label,
    /// The button its name is in, for the account's other folders.
    pub switch: Option<gtk::MenuButton>,
    pub(super) list: gtk::ListBox,
    pub(super) count: gtk::Label,
    /// The unread mail of its folder by account, as stored, and when that was
    /// asked for. None where it doesn't show all of a folder.
    pub(super) counted: RefCell<Option<BTreeMap<String, (u64, u64)>>>,
    /// `threads` without what is being marked.
    pub(super) stored: RefCell<Stored>,
    pub(super) pager: Rc<Pager>,
    /// The search, filter and "Has Attachment" it was last read with.
    pub(super) asked: RefCell<Option<(String, Filter, bool)>>,
    pub(super) menu: gtk::MenuButton,
    pub(super) threads: RefCell<Vec<Value>>,
    pub(super) minimized: Rc<Cell<bool>>,
    /// Minimizes it, or widens it again.
    pub(super) turn: OnceCell<Rc<dyn Fn(bool)>>,
    /// Loads started, and the latest one shown, so a slow load doesn't put
    /// older mail back over newer.
    pub(super) loads_started: Cell<u64>,
    pub(super) load_shown: Cell<u64>,
    /// The last that asked the servers.
    pub(super) fetch_started: Cell<u64>,
    /// It shows what the servers found of the words typed, which may not be
    /// stored.
    pub(super) live: Cell<bool>,
    /// Asked of the server once, when it was never fetched.
    pub(super) fetched: Cell<bool>,
}

impl Column {
    /// Widen it if it is minimized: what a search finds in it would be hidden.
    pub(super) fn widen(&self) {
        if let Some(turn) = self.turn.get().filter(|_| self.minimized.get()) {
            turn(false);
        }
    }
}

impl Filter {
    /// As the core takes it.
    pub fn name(self) -> &'static str {
        match self {
            Filter::All => "",
            Filter::Unread => "unread",
            Filter::Starred => "starred",
        }
    }

    pub fn named(name: &str) -> Filter {
        match name {
            "unread" => Filter::Unread,
            "starred" => Filter::Starred,
            _ => Filter::All,
        }
    }

    /// Whether `thread` is one of those.
    pub fn passes(self, thread: &Value) -> bool {
        match self {
            Filter::All => true,
            Filter::Unread => thread["unread_count"].as_u64().unwrap_or(0) > 0,
            Filter::Starred => thread["starred"] == true || thread["has_starred_items"] == true,
        }
    }
}

/// All of an account's feeds as one count nothing: its feeds do.
pub(super) fn unread_in(threads: &[Value]) -> u64 {
    let each = threads.iter().filter(|thread| thread["all_feeds"] != true);
    each.filter_map(|thread| thread["unread_count"].as_u64())
        .sum()
}

/// What a column says when it lists nothing.
pub(super) fn nothing_here(says: &str) -> gtk::Label {
    let empty = label(says, &["dim-label"]);
    empty.set_xalign(0.5);
    empty.set_justify(gtk::Justification::Center);
    empty.set_wrap(true);
    empty.set_ellipsize(gtk::pango::EllipsizeMode::None);
    empty.set_margin_top(24);
    empty.set_margin_bottom(24);
    empty
}

/// Column widths, as in Meron: its default, its limits, and the menu's step.
const COLUMN_WIDTH: i32 = 360;
/// The least a conversation beside the columns gets.
const READER_WIDTH: i32 = 360;
const COLUMN_WIDTH_RANGE: (i32, i32) = (240, 700);
const COLUMN_WIDTH_STEP: i32 = 20;
/// The room around the columns (see `.board-columns` in style.rs).
const COLUMNS_MARGIN: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    All,
    Unread,
    Starred,
}

impl Column {
    /// Whether it was last read with something that leaves out unread mail.
    pub(super) fn is_narrowed(&self) -> bool {
        self.asked
            .borrow()
            .as_ref()
            .is_some_and(|(query, filter, attachments)| {
                !query.is_empty() || *filter == Filter::Starred || *attachments
            })
    }
}

pub struct Board {
    /// The board's title row, over all that is under it.
    pub root: gtk::Box,
    /// The columns, and the conversation open beside them.
    split: gtk::Paned,
    /// Whether the divider has had its first place; after that it stays
    /// where the user drags it.
    placed: Cell<bool>,
    /// The conversation of the card opened last and the column it is in, until
    /// it shows.
    pub(super) picked_in: RefCell<Option<(String, glib::WeakRef<gtk::Box>)>>,
    pub reader_slot: adw::Bin,
    pub search: gtk::SearchEntry,
    /// The search with its options, and the one column it is limited to, if
    /// any ("Search in" among the options).
    pub search_field: super::search::SearchField,
    pub(super) search_column: RefCell<Option<Rc<Column>>>,
    pub(super) search_chip: super::search::Chip,
    pub(super) scope_choice: gtk::DropDown,
    pub(super) columns_box: gtk::Box,
    name: gtk::Label,
    tile: gtk::Stack,
    picture: adw::Avatar,
    /// The board's background, behind its columns.
    behind: gtk::Overlay,
    single: Cell<bool>,
    /// From a conversation to the columns it hides.
    pub back: gtk::Button,
    /// The user's boards as stored, whether any were, and the one shown.
    pub boards: RefCell<Vec<Value>>,
    pub stored: Cell<bool>,
    pub shown: RefCell<String>,
    /// Changes kept so far, so settings read before one don't undo it.
    pub saves: Cell<u64>,
    pub minimized: RefCell<serde_json::Map<String, Value>>,
    /// Each account's folders, and the unread mail on the boards that count
    /// it.
    pub listed: RefCell<BTreeMap<String, Vec<Value>>>,
    /// When they were asked for, as `marks` has the time.
    pub listed_at: Cell<u64>,
    pub unreads: RefCell<BTreeMap<String, u64>>,
    /// The boards or accounts changed while no board was shown.
    pub stale: Cell<bool>,
    /// How many times they were counted, for a count to know it is the last.
    pub counts: Cell<u64>,
    /// What is being marked, shown so before the servers agree.
    pub marks: Marks,
    /// Whether to search again once no mail is on its way out of a folder.
    pub(super) search_stale: Cell<bool>,
    /// The card being dragged and the column it is from, and whether the
    /// columns wait for it to land before they are drawn again.
    pub(super) carried: RefCell<Option<(Rc<Column>, Card)>>,
    /// The column being dragged, and the board's columns as they were before.
    pub(super) moving: RefCell<Option<(gtk::Box, Vec<gtk::Box>)>>,
    pub(super) redraw: Cell<bool>,
    pub(super) lock_scroll: Cell<bool>,
    lock_action: gio::SimpleAction,
    /// Whether the columns share the window's width, all as wide.
    fitted: Cell<bool>,
    /// Those columns: one may need more room than others, and all get as much.
    sharing: gtk::SizeGroup,
    fit_action: gio::SimpleAction,
    /// The folders the core watches for the columns on screen.
    watched: RefCell<Vec<(String, String)>>,
    add_button: gtk::MenuButton,
    /// Where the "+" is, at the end of the columns.
    add_slot: gtk::Box,
    /// The "+" button's, lent to the board's menu button while that is hidden.
    add_popover: gtk::Popover,
    add_list: gtk::ListBox,
    add_filter: gtk::SearchEntry,
    add_web: gtk::Button,
    /// What each row of `add_list` adds; None for section headings.
    add_choices: RefCell<Vec<Option<ColumnSpec>>>,
    pub filters: [gtk::ToggleButton; 3],
    pub(super) columns: RefCell<Vec<Rc<Column>>>,
    pub web: super::web_columns::WebColumns,
    pub(super) filter: Cell<Filter>,
    /// The columns' own, kept as they are drawn anew or on another board.
    pub(super) own_filters: RefCell<HashMap<ColumnSpec, OwnFilter>>,
    /// The board menu's settings: only threads with attachments, and the
    /// columns' width with the stepper that changes it.
    pub(super) attachments_only: Cell<bool>,
    pub column_width: Cell<i32>,
    width_line: gtk::Box,
    width_label: gtk::Label,
    /// The row with the name, the filters and that menu, which a board may
    /// go without.
    head: gtk::Box,
    menu_button: gtk::MenuButton,
    narrower: gtk::Button,
    wider: gtk::Button,
}

/// The button of the board's menu, the line in it that sets the columns' width,
/// and that one's parts.
fn board_menu() -> (
    gtk::MenuButton,
    gtk::Box,
    gtk::Label,
    gtk::Button,
    gtk::Button,
) {
    // Column width with a − and + on either side of the value, in one row.
    let stepper = |icon: &str, tooltip: &str| {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(tooltip));
        button.add_css_class("flat");
        button.add_css_class("circular");
        button
    };
    let narrower = stepper("list-remove-symbolic", t("kanban.actions.narrowColumns"));
    let wider = stepper("list-add-symbolic", t("kanban.actions.widenColumns"));
    let width_label = gtk::Label::new(None);
    width_label.add_css_class("numeric");
    width_label.set_width_chars(7);
    let name = gtk::Label::builder()
        .label(t("settings.kanban.columnWidth"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("menu-stepper");
    row.append(&name);
    row.append(&narrower);
    row.append(&width_label);
    row.append(&wider);

    let button = gtk::MenuButton::builder()
        .icon_name("view-more-horizontal-symbolic")
        .tooltip_text(t("kanban.actions.boardOptions"))
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    (button, row, width_label, narrower, wider)
}

fn filter_names() -> [&'static str; 3] {
    [t("filters.all"), t("filters.unread"), t("filters.starred")]
}

impl Board {
    pub(super) fn save_sensitive(&self, column: bool) {
        let save = &self.search_field.options.save;
        save.set_sensitive(column);
        save.set_tooltip_text(Some(if column {
            t("kanban.actions.saveSearchAsColumn")
        } else {
            t("kanban.actions.saveSearchNeedsColumn")
        }));
    }

    /// Open or close the reading pane beside the columns. It first takes
    /// about 45% of the room, as in Meron.
    pub fn show_reader(&self, show: bool) {
        if show && !self.placed.get() && self.split.width() > 0 {
            self.split
                .set_position((self.split.width() as f64 * 0.55) as i32);
            self.placed.set(true);
        }
        self.reader_slot.set_visible(show);
        self.show_one();
    }

    /// Whether there is room for the columns or the conversation, not both.
    pub fn set_single(&self, single: bool) {
        self.single.set(single);
        self.reader_slot
            .set_width_request(if single { -1 } else { READER_WIDTH });
        // Only their icons fit then.
        for (button, text) in self.filters.iter().zip(filter_names()) {
            if let Some(content) = button.child().and_downcast::<adw::ButtonContent>() {
                content.set_label(if single { "" } else { text });
            }
            button.set_tooltip_text(single.then_some(text));
            button.update_property(&[gtk::accessible::Property::Label(text)]);
        }
        self.show_one();
    }

    fn show_one(&self) {
        let covered = self.single.get() && self.shows_reader();
        self.behind.set_visible(!covered);
        self.back.set_visible(covered);
        self.hold_columns();
    }

    /// Have columns that share the window's width keep it while a conversation
    /// is open beside them: it covers some, to which the board scrolls, rather
    /// than have each web page laid out anew as it opens and closes.
    fn hold_columns(&self) {
        let held = self.fitted.get() && self.shows_reader() && !self.single.get();
        let width = if held { self.split.width() } else { 0 };
        self.columns_box
            .set_width_request(if width > 0 { width } else { -1 });
    }

    /// Give a column its width: as the user set it, or an equal share of the
    /// window's, over which the board scrolls once they would be too narrow.
    pub fn fit(&self, column: &gtk::Box, minimized: bool) {
        let fitted = self.fitted.get();
        let width = match (minimized, fitted) {
            (true, _) => super::column_fold::NARROW,
            (false, true) => COLUMN_WIDTH_RANGE.0,
            (false, false) => self.column_width.get(),
        };
        column.set_size_request(width, -1);
        let shares = fitted && !minimized;
        // Said either way, or it would expand as its name does.
        column.set_hexpand(shares);
        let group = &self.sharing;
        let within = group.widgets().iter().any(|one| one == column);
        if shares && !within {
            group.add_widget(column);
        } else if within && !shares {
            group.remove_widget(column);
        }
    }

    /// Open the choice of columns to add: at the "+" at the end of the row,
    /// scrolled into view, or below the board's menu button where that is
    /// hidden, or at the top of a board without a header.
    fn offer_columns(&self) {
        if self.add_slot.get_visible() {
            self.add_button.grab_focus();
            self.add_button.popup();
            return;
        }
        let (over, at) = if self.head.get_visible() {
            let Some(at) = self.menu_button.compute_bounds(&self.head) else {
                return;
            };
            (&self.head, at)
        } else {
            let middle = self.root.width() as f32 / 2.0;
            let top = gtk::graphene::Rect::new(middle, 0.0, 1.0, 1.0);
            (&self.root, top)
        };
        if self.add_button.popover().is_some() {
            self.add_button.set_popover(None::<&gtk::Popover>);
            self.add_popover.set_parent(over);
        }
        self.add_popover
            .set_pointing_to(Some(&gtk::gdk::Rectangle::new(
                at.x() as i32,
                at.y() as i32,
                at.width() as i32,
                at.height() as i32,
            )));
        self.add_popover.popup();
    }

    /// Scroll the board as far as it takes to show all of `column`, or what has
    /// the focus in one wider than the view.
    fn show_column(&self, column: &gtk::Box) {
        let scroll = self
            .columns_box
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>();
        let Some((scroll, at)) = scroll.zip(column.compute_bounds(&self.columns_box)) else {
            return;
        };
        let view = scroll.hadjustment();
        let page = view.page_size();
        let mut at = at;
        if f64::from(at.width()) > page
            && let Some(focus) = column.root().and_then(|root| root.focus())
            && focus.is_ancestor(column)
            && let Some(within) = focus.compute_bounds(&self.columns_box)
        {
            at = within;
        }
        let (start, end) = (f64::from(at.x()), f64::from(at.x() + at.width()));
        // It fills the view: as well there as at its start.
        if start <= view.value() && view.value() + page <= end {
            return;
        }
        // With the board's own margin beside it.
        view.clamp_page(start - COLUMNS_MARGIN, end + COLUMNS_MARGIN);
    }

    /// The columns as they stand, those of web pages among them.
    pub(super) fn columns_drawn(&self) -> Vec<gtk::Box> {
        let mut columns = Vec::new();
        let mut child = self.columns_box.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.has_css_class("kanban-column")
                && let Ok(column) = widget.downcast::<gtk::Box>()
            {
                columns.push(column);
            }
        }
        columns
    }

    /// The core watches none of the folders any more.
    pub fn forget_watches(&self) {
        self.watched.take();
    }

    pub fn shows_reader(&self) -> bool {
        self.reader_slot.is_visible()
    }

    pub fn new() -> Board {
        let search_field = super::search::search_field(t("kanban.searchBoardAction"));
        let search = search_field.entry.clone();
        search_field.options.save.set_visible(true);
        let search_chip = super::search::Chip::new(&search, t("kanban.searchScope.allColumns"));

        // Title row: the board's tile and name, then the filters.
        let plain = gtk::Image::from_icon_name("meron-board-symbolic");
        plain.add_css_class("board-tile");
        let picture = crate::avatar::new(32, None, false);
        let tile = gtk::Stack::builder()
            .valign(gtk::Align::Center)
            .css_classes(["board-tile-picture"])
            .build();
        tile.add_named(&plain, Some("plain"));
        tile.add_named(&picture, Some("picture"));
        let name = label("", &["heading"]);
        name.set_hexpand(true);
        let filter_button = |icon: &str, text: &str| {
            gtk::ToggleButton::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name(icon)
                        .label(text)
                        .build(),
                )
                .css_classes(["flat"])
                .build()
        };
        let names = filter_names();
        let all = filter_button("meron-inbox-symbolic", names[0]);
        let unread = filter_button("mail-unread-symbolic", names[1]);
        let starred = filter_button("starred-symbolic", names[2]);
        unread.set_group(Some(&all));
        starred.set_group(Some(&all));
        all.set_active(true);
        let filters_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        filters_box.add_css_class("board-filters");
        filters_box.set_valign(gtk::Align::Center);
        filters_box.append(&all);
        filters_box.append(&unread);
        filters_box.append(&starred);
        // Next to the filters, as in Meron: what only the board offers.
        let (board_menu, width_line, width_label, narrower, wider) = board_menu();
        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        title_row.set_css_classes(&["pane-head", "board-title"]);
        title_row.append(&tile);
        title_row.append(&name);
        title_row.append(&filters_box);
        title_row.append(&board_menu);
        let menu_button = board_menu.clone();

        // The columns, side by side, with a place to add one at the end.
        let add_list = gtk::ListBox::new();
        add_list.add_css_class("navigation-sidebar");
        let add_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .child(&add_list)
            .build();
        let add_filter = gtk::SearchEntry::builder()
            .placeholder_text(t("folders.searchPlaceholder"))
            .visible(false)
            .build();
        add_filter.add_css_class("folder-filter");
        let add_content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        add_content.append(&add_filter);
        add_content.append(&add_scroll);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.append(&gtk::Image::from_icon_name("meron-globe-symbolic"));
        line.append(&label(&format!("{}…", t("gnome.web.page")), &["body"]));
        let add_web = gtk::Button::builder()
            .child(&line)
            .css_classes(["flat"])
            .build();
        add_content.append(&add_web);
        let add_popover = gtk::Popover::builder().child(&add_content).build();
        let add_button = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(t("kanban.actions.addColumn"))
            .popover(&add_popover)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        add_button.add_css_class("circular");
        let add_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        add_slot.add_css_class("kanban-add");
        add_slot.append(&add_button);
        add_button.set_vexpand(true);
        let columns_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        columns_box.add_css_class("board-columns");
        columns_box.append(&add_slot);
        let columns_scroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&columns_box)
            .build();
        // The view would take a menu's place for the menu button's, and go to
        // the board's start: see `follow_focus`.
        if let Some(view) = columns_scroll.child().and_downcast::<gtk::Viewport>() {
            view.set_scroll_to_focus(false);
        }
        scroll_sideways_with_shift(&columns_scroll);

        let behind = gtk::Overlay::new();
        behind.set_vexpand(true);
        behind.add_overlay(&columns_scroll);
        behind.set_measure_overlay(&columns_scroll, true);

        // The conversation opens beside the board, so the columns stay in
        // view while reading. The divider between them can be dragged to
        // give either side more room.
        let reader_slot = adw::Bin::builder()
            .visible(false)
            .width_request(READER_WIDTH)
            .build();
        let split = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&behind)
            .end_child(&reader_slot)
            // The columns scroll sideways, so they give way when room is
            // short; the conversation keeps its minimum width.
            .shrink_start_child(true)
            .shrink_end_child(false)
            .build();
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some(t("buttons.back")));
        back.set_visible(false);
        // The conversation opens under the title row, as in Meron: the
        // filters stay where they are as it comes and goes.
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("board");
        root.append(&title_row);
        root.append(&split);

        Board {
            root,
            split,
            placed: Cell::new(false),
            picked_in: RefCell::default(),
            reader_slot,
            search,
            search_field,
            search_column: RefCell::default(),
            search_chip,
            scope_choice: gtk::DropDown::from_strings(&[t("kanban.searchScope.allColumns")]),
            columns_box,
            name,
            tile,
            picture,
            behind,
            single: Cell::new(false),
            back,
            boards: RefCell::default(),
            stored: Cell::new(false),
            shown: RefCell::default(),
            saves: Cell::new(0),
            minimized: RefCell::default(),
            listed: RefCell::default(),
            listed_at: Cell::new(0),
            unreads: RefCell::default(),
            stale: Cell::new(false),
            counts: Cell::new(0),
            marks: Marks::default(),
            search_stale: Cell::default(),
            carried: RefCell::default(),
            moving: RefCell::default(),
            redraw: Cell::new(false),
            lock_scroll: Cell::new(false),
            lock_action: gio::SimpleAction::new_stateful("lock-scroll", None, &false.to_variant()),
            fitted: Cell::new(false),
            sharing: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            fit_action: gio::SimpleAction::new_stateful("fit-columns", None, &false.to_variant()),
            watched: RefCell::default(),
            add_button,
            add_slot,
            add_popover,
            add_list,
            add_filter,
            add_web,
            add_choices: RefCell::default(),
            filters: [all, unread, starred],
            columns: RefCell::default(),
            web: Default::default(),
            filter: Cell::new(Filter::All),
            own_filters: RefCell::default(),
            attachments_only: Cell::new(false),
            column_width: Cell::new(COLUMN_WIDTH),
            width_line,
            width_label,
            head: title_row,
            menu_button,
            narrower,
            wider,
        }
    }
}

impl Window {
    /// Connect the board's controls; called once the window exists.
    pub(super) fn wire_board(self: &Rc<Self>) {
        for (at, button) in self.board.filters.iter().enumerate() {
            let w = self.clone();
            // Clicked, not toggled: the one that is on already still takes
            // the columns' own filters off.
            button.connect_clicked(move |_| w.filter_board(at));
        }
        let w = self.clone();
        self.board
            .search
            .connect_search_changed(move |_| w.clone().load_board());
        self.wire_board_menu();
        self.wire_board_search();
        let w = self.clone();
        self.board.add_list.connect_row_activated(move |_, row| {
            let choice = w
                .board
                .add_choices
                .borrow()
                .get(row.index() as usize)
                .cloned()
                .flatten();
            if let Some(spec) = choice {
                w.board.add_popover.popdown();
                w.change_columns(|columns| {
                    if !columns.contains(&spec) {
                        columns.push(spec);
                    }
                });
                w.redraw_columns();
            }
        });
        // The folders there are when it opens.
        let w = self.clone();
        let popover = &self.board.add_popover;
        popover.connect_show(move |_| {
            w.fill_add_choices();
            w.board.add_filter.grab_focus();
            let w = w.clone();
            glib::spawn_future_local(async move {
                let before = w.board.listed.borrow().clone();
                w.list_folders().await;
                if *w.board.listed.borrow() != before {
                    w.fill_add_choices();
                }
            });
        });
        let filter = self.board.add_filter.downgrade();
        let button = self.board.add_button.downgrade();
        popover.connect_closed(move |popover| {
            if let Some(filter) = filter.upgrade() {
                filter.set_text("");
            }
            // Back to its own button, once what was picked in it has run.
            let (popover, button) = (popover.clone(), button.clone());
            glib::idle_add_local_once(move || {
                if let Some(button) = button.upgrade().filter(|button| button.popover().is_none())
                    && !popover.is_visible()
                {
                    popover.unparent();
                    // Where the other one is, which it would keep.
                    popover.set_pointing_to(None);
                    button.set_popover(Some(&popover));
                }
            });
        });
        let list = self.board.add_list.downgrade();
        self.board.add_filter.connect_search_changed(move |_| {
            if let Some(list) = list.upgrade() {
                list.invalidate_filter();
            }
        });
        self.scroll_while_dragging();
        self.move_columns_live();
        self.follow_focus();
        self.read_web_columns();
        self.tell_web_notifiers();
        let w = self.clone();
        self.board.add_web.connect_clicked(move |_| {
            w.board.add_popover.popdown();
            w.add_web_page();
        });
    }

    /// The board menu's actions, as in Meron's: filter by attachments, mark
    /// every column read, add a column, and the columns' width.
    fn wire_board_menu(self: &Rc<Self>) {
        let actions = gio::SimpleActionGroup::new();

        let w = self.clone();
        let attachments =
            gio::SimpleAction::new_stateful("has-attachment", None, &false.to_variant());
        attachments.connect_activate(move |action, _| {
            let on = !action
                .state()
                .and_then(|s| s.get::<bool>())
                .unwrap_or(false);
            action.set_state(&on.to_variant());
            w.board.attachments_only.set(on);
            w.clear_own_filters(|own| own.attachments = None);
            // As in Meron, the menu button shows that a filter in it is on.
            if on {
                w.board.menu_button.add_css_class("filter-on");
            } else {
                w.board.menu_button.remove_css_class("filter-on");
            }
            w.clone().load_board();
        });
        actions.add_action(&attachments);

        let w = self.clone();
        let read = gio::SimpleAction::new("mark-all-read", None);
        read.connect_activate(move |_, _| {
            let columns = w.board.columns.borrow();
            w.mark_read(columns.iter().map(|column| column.spec.clone()).collect());
        });
        actions.add_action(&read);

        let w = self.clone();
        let add = gio::SimpleAction::new("add-column", None);
        add.connect_activate(move |_, _| w.board.offer_columns());
        actions.add_action(&add);

        // Whether the board stays put while something is dragged to its edge.
        let w = self.clone();
        let lock = &self.board.lock_action;
        lock.connect_activate(move |_, _| {
            let on = !w.board.lock_scroll.get();
            w.show_lock_scroll(on);
            w.save_lock_scroll(on);
        });
        actions.add_action(lock);

        let w = self.clone();
        let fit = &self.board.fit_action;
        fit.connect_activate(move |_, _| {
            // Kept by the board's ID, which a board not stored yet loses.
            if !w.board.stored.get() {
                w.save_boards();
            }
            let shown = w.board.shown.borrow().clone();
            w.save_fitted(&shown, !w.board.fitted.get());
            w.fit_columns();
        });
        actions.add_action(fit);

        // The board's width changed, with a conversation open. Not at once: it
        // is being laid out.
        let w = Rc::downgrade(self);
        self.board.split.connect_max_position_notify(move |_| {
            let w = w.clone();
            glib::idle_add_local_once(move || {
                if let Some(w) = w.upgrade() {
                    w.board.hold_columns();
                }
            });
        });

        let w = self.clone();
        let head = gio::SimpleAction::new("toggle-header", None);
        head.connect_activate(move |_, _| {
            let shown = w.board.shown.borrow().clone();
            w.set_bare(&shown, !w.is_bare(&shown));
        });
        actions.add_action(&head);

        let w = self.clone();
        let settings = gio::SimpleAction::new("settings", None);
        settings.connect_activate(move |_, _| w.board_settings());
        actions.add_action(&settings);
        self.window.insert_action_group("board", Some(&actions));
        let w = Rc::downgrade(self);
        menus::made_as_it_opens(&self.board.menu_button, move |window| {
            w.upgrade()
                .map(|w| w.board_items(window))
                .unwrap_or_default()
        });

        for (button, step) in [
            (&self.board.narrower, -COLUMN_WIDTH_STEP),
            (&self.board.wider, COLUMN_WIDTH_STEP),
        ] {
            let w = self.clone();
            button.connect_clicked(move |_| {
                w.show_column_width(w.board.column_width.get() + step);
                w.save_column_width(w.board.column_width.get());
            });
        }
        self.show_column_width(COLUMN_WIDTH);
    }

    /// The board's menu, as in Meron's: the attachment filter, marking every
    /// column read, adding a column, the columns' width, and the board's
    /// settings.
    fn board_items(&self, window: &gtk::ApplicationWindow) -> menus::Groups {
        let board = &self.board;
        let item = |icon, text, action| Item::act(window, icon, text, action, None);
        let turn = |icon, text, on: &Cell<bool>, action: &'static str| {
            let window = window.downgrade();
            Item::turn(icon, text, on.get(), move |_| {
                if let Some(window) = window.upgrade() {
                    let _ = WidgetExt::activate_action(&window, action, None);
                }
            })
        };
        vec![
            vec![turn(
                "mail-attachment-symbolic",
                t("filters.hasAttachment"),
                &board.attachments_only,
                "board.has-attachment",
            )],
            vec![
                item(
                    "meron-mail-read-symbolic",
                    t("kanban.actions.markAllColumnsRead"),
                    "board.mark-all-read",
                ),
                item(
                    "list-add-symbolic",
                    t("kanban.actions.addColumn"),
                    "board.add-column",
                ),
            ],
            vec![
                turn(
                    "zoom-fit-best-symbolic",
                    t("gnome.board.fitColumns"),
                    &board.fitted,
                    "board.fit-columns",
                ),
                Item::show(&board.width_line),
                turn(
                    "changes-prevent-symbolic",
                    t("settings.kanban.lockScroll"),
                    &board.lock_scroll,
                    "board.lock-scroll",
                ),
            ],
            vec![
                // Back from the board's menu in the strip.
                item(
                    "view-conceal-symbolic",
                    t("gnome.board.hideHeader"),
                    "board.toggle-header",
                ),
                item(
                    "emblem-system-symbolic",
                    t("kanban.board.settings"),
                    "board.settings",
                ),
            ],
        ]
    }

    pub(super) fn show_lock_scroll(&self, on: bool) {
        self.board.lock_scroll.set(on);
        self.board.lock_action.set_state(&on.to_variant());
    }

    pub(super) fn show_column_width(&self, width: i32) {
        let width = width.clamp(COLUMN_WIDTH_RANGE.0, COLUMN_WIDTH_RANGE.1);
        self.board.column_width.set(width);
        self.board.width_label.set_label(&format!("{width} px"));
        self.board
            .narrower
            .set_sensitive(width > COLUMN_WIDTH_RANGE.0);
        self.board.wider.set_sensitive(width < COLUMN_WIDTH_RANGE.1);
        self.fit_columns();
    }

    /// Show the board's header, unless it goes without.
    pub(super) fn show_board_head(&self) {
        let bare = self.is_bare(&self.board.shown.borrow());
        self.board.head.set_visible(!bare);
    }

    /// What the board's header has its columns show, and whether only what has
    /// attachments. Everything without one: nothing would tell of a filter.
    pub(super) fn board_filter(&self) -> (Filter, bool) {
        if self.is_bare(&self.board.shown.borrow()) {
            return (Filter::All, false);
        }
        (self.board.filter.get(), self.board.attachments_only.get())
    }

    /// Give the columns their width, as the board shown has them.
    fn fit_columns(&self) {
        let board = &self.board;
        let fitted = self.is_fitted();
        board.fitted.set(fitted);
        board.fit_action.set_state(&fitted.to_variant());
        // The width set is that of columns that don't share the window's.
        board.width_line.set_sensitive(!fitted);
        // Some may be off the board by now.
        for column in board.sharing.widgets() {
            board.sharing.remove_widget(&column);
        }
        for column in board.columns.borrow().iter() {
            board.fit(&column.widget, column.minimized.get());
        }
        for (widget, minimized) in board.web.widgets() {
            board.fit(&widget, minimized);
        }
        // Its room goes to the columns, which are added from the menu too. A
        // board with none keeps it, or it would be blank.
        let shows_add = !fitted || board.columns_drawn().is_empty();
        board.add_slot.set_visible(shows_add);
        board.hold_columns();
    }

    /// Mark everything in some columns read, the way Meron does per column: a
    /// feed account's items, a folder of an account, or of all of them. Not a
    /// saved search's: more is in its folder than it shows.
    pub(super) fn mark_read(self: &Rc<Self>, mut columns: Vec<ColumnSpec>) {
        columns.retain(|column| self.is_here(column));
        let calls: Vec<(ColumnSpec, &'static str, Value)> = columns
            .iter()
            .filter_map(|column| {
                let (method, params) = self.marking_read(column)?;
                Some((column.clone(), method, params))
            })
            .collect();
        let chats: Vec<Source> = columns
            .iter()
            .filter(|column| column.of_chats())
            .map(|column| column.source())
            .collect();
        self.mark_folders_read(calls, chats, true);
    }

    /// Mark folders read, each by its call, and the chats of `chats`. Mail
    /// looks read at once, and unread again if a server refuses. A failure is
    /// told, and with `tells` that it is done.
    pub(super) fn mark_folders_read(
        self: &Rc<Self>,
        calls: Vec<(ColumnSpec, &'static str, Value)>,
        chats: Vec<Source>,
        tells: bool,
    ) {
        let begin = |spec: &ColumnSpec| self.board.marks.begin_folder(spec);
        let tickets: Vec<u64> = calls.iter().map(|(spec, ..)| begin(spec)).collect();
        if !tickets.is_empty() {
            self.look_marked();
        }
        // Side by side, so a slow server holds up only its own folders.
        let writes: Vec<_> = calls
            .into_iter()
            .zip(tickets)
            .map(|((_, method, params), ticket)| {
                let w = self.clone();
                glib::spawn_future_local(async move {
                    w.mark_turn(ticket).await;
                    let result = w.core.call(method, params).await;
                    let failed = match result {
                        Ok(result) => {
                            let failed = refused(&result);
                            let (accounts, why): (Vec<_>, Vec<_>) = failed.into_iter().unzip();
                            w.board.marks.end_but(ticket, accounts);
                            (!why.is_empty()).then(|| why.join("; "))
                        }
                        Err(err) => {
                            w.board.marks.end(ticket, false);
                            Some(err)
                        }
                    };
                    w.marks_ended(&[]);
                    failed
                })
            })
            .collect();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let chats_read = chats.is_empty() || this.mark_chats_read(&chats).await;
            let mut failed = None;
            for write in writes {
                failed = failed.or(write.await.ok().flatten());
            }
            if let Some(err) = failed {
                this.say(&because(t("mobile.status.markAllReadFailed"), &err));
            } else if !chats_read {
                this.say(t("mobile.status.markAllReadFailed"));
            } else if tells {
                this.say(&because(
                    t("threads.actions.markAllAsRead"),
                    &t("buttons.done"),
                ));
            }
        });
    }

    /// Draw the lists and the badges again with what is being marked.
    fn look_marked(self: &Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.iter().filter(|c| !c.spec.of_chats()) {
            let shown = column.threads.borrow().clone();
            let threads = self.shown_again(&shown, &column.stored.borrow());
            self.show_column_count(column, &threads);
            if threads == shown {
                continue;
            }
            // Drawn again, the column would drop the card being dragged.
            if self.board.carried.borrow().is_some() {
                self.board.redraw.set(true);
                continue;
            }
            let made = self.clone().fill_list(&column.list, &shown, &threads);
            column.threads.replace(threads);
            self.carry_cards(column, &made);
        }
        self.show_list_marked();
        self.redraw_strip();
        self.count_boards();
        // The menu this may be asked from is in a row of the switcher.
        let w = self.clone();
        glib::idle_add_local_once(move || w.render_folders());
    }

    /// Show `threads` marked until each of the tickets this gives ends.
    pub(super) fn show_marks(self: &Rc<Self>, threads: &[Value], mark: Mark) -> Vec<u64> {
        let begin = |thread| self.board.marks.begin_thread(thread, mark);
        let tickets = threads.iter().map(begin).collect();
        self.look_marked();
        tickets
    }

    /// Take `threads` off the lists until each of the tickets this gives ends.
    pub(super) fn show_leaving(self: &Rc<Self>, threads: &[Value]) -> Vec<u64> {
        let begin = |thread| self.board.marks.begin_leaving(thread);
        let tickets = threads.iter().map(begin).collect();
        self.look_marked();
        tickets
    }

    /// The conversations `ids` stay after all: they show where they were.
    pub(super) fn put_back(self: &Rc<Self>, ids: &[String]) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.iter().filter(|c| !c.spec.of_chats()) {
            let shown = column.threads.borrow().clone();
            let threads = column.stored.borrow().put_back(&shown, ids);
            if threads.len() == shown.len() {
                continue;
            }
            // Drawn again, the column would drop the card being dragged.
            if self.board.carried.borrow().is_some() {
                self.board.redraw.set(true);
                continue;
            }
            let made = self.clone().fill_list(&column.list, &shown, &threads);
            column.threads.replace(threads);
            self.carry_cards(column, &made);
        }
        self.put_back_in_list(ids);
    }

    /// Wait for what has to be written before `ticket`.
    pub(super) async fn mark_turn(&self, ticket: u64) {
        while self.board.marks.waits(ticket, &self.accounts.borrow()) {
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
    }

    /// Marking is over, but for `given_up`, which never were asked for: all is
    /// drawn again as it is in the store.
    pub(super) fn marks_ended(self: &Rc<Self>, given_up: &[u64]) {
        for ticket in given_up {
            self.board.marks.end(*ticket, false);
        }
        self.look_marked();
        // The core doesn't tell of what was marked from here.
        self.conversations_changed(&json!({}));
        // Search results may hold mail that isn't in the store.
        if self.on_board() {
            if self.board.marks.is_settled() {
                self.drop_unfit_cards();
            }
            self.clone().follow_board();
        } else if self.search.text().is_empty() {
            self.clone().reload_quiet();
        } else if self.board.marks.is_settled() {
            self.drop_unfit();
        }
        if !self.board.marks.any_leaving() && self.board.search_stale.take() {
            self.search_again();
        }
        // Starred is read without its account's folders.
        if *self.folder.borrow() == super::Shown::Starred {
            self.clone().reload_folders();
        }
        self.clone().mail_changed();
    }

    /// Take off the columns that aren't read again what their filters let
    /// through no more.
    fn drop_unfit_cards(self: &Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.iter().filter(|column| column.live.get()) {
            let (filter, _) = self.column_filter(column);
            let shown = column.threads.borrow().clone();
            let fits = |thread: &&Value| filter.passes(thread);
            let threads: Vec<Value> = shown.iter().filter(fits).cloned().collect();
            if threads.len() == shown.len() {
                continue;
            }
            // Drawn again, the column would drop the card being dragged.
            if self.board.carried.borrow().is_some() {
                self.board.redraw.set(true);
                continue;
            }
            self.show_column_count(column, &threads);
            let made = self.clone().fill_list(&column.list, &shown, &threads);
            column.threads.replace(threads);
            self.carry_cards(column, &made);
        }
    }

    /// Have `threads`, asked for at `since`, look as they were marked.
    pub(super) fn show_marked(&self, threads: &mut Vec<Value>, since: u64) {
        let marks = &self.board.marks;
        marks.drop_gone(threads, since);
        marks.show(threads, since, &self.accounts.borrow());
    }

    /// A list that shows `shown` of what is `stored`, with what is being marked.
    pub(super) fn shown_again(&self, shown: &[Value], stored: &Stored) -> Vec<Value> {
        let marks = &self.board.marks;
        marks.shown_again(shown, stored, &self.accounts.borrow())
    }

    pub(super) fn marking_read(&self, spec: &ColumnSpec) -> Option<(&'static str, Value)> {
        if spec.query.is_some() || spec.starred() || spec.of_chats() {
            return None;
        }
        if spec.unified() {
            let params = json!({ "folder": spec.folder });
            return Some(("messages.markAllReadUnified", params));
        }
        if self.column_of_feeds(spec) {
            // Feeds are only marked read by the account.
            let params = json!({ "account": spec.account });
            return spec.inbox().then_some(("rss.markAllRead", params));
        }
        let params = json!({ "account": spec.account, "folder": spec.folder });
        Some(("messages.markAllRead", params))
    }

    /// The same, with whose folder it is.
    pub(super) fn column_place(&self, spec: &ColumnSpec) -> String {
        let title = self.column_title(spec);
        if let Some(account) = self.source_account(&spec.account) {
            let whose = self.chat_account_label(&account);
            return match space_of(&spec.source(), &self.chats.folders.borrow()) {
                Some(_) => format!("{whose} / {title}"),
                None => whose,
            };
        }
        match self.account(&spec.account) {
            Some(account) if crate::account_name(&account) != title => {
                format!("{} / {title}", crate::account_name(&account))
            }
            _ => title,
        }
    }

    /// The conversations of the column `list` is in.
    pub(super) fn board_threads(&self, list: &gtk::ListBox) -> Option<Vec<Value>> {
        let columns = self.board.columns.borrow();
        let column = columns.iter().find(|column| column.list == *list)?;
        Some(column.threads.borrow().clone())
    }

    /// The columns' lists, the one a card is picked in first.
    pub(super) fn board_lists(&self) -> Vec<(gtk::ListBox, Vec<Value>)> {
        let mut columns = self.board.columns.borrow().clone();
        columns.sort_by_key(|column| column.list.selected_row().is_none());
        columns
            .iter()
            .map(|column| (column.list.clone(), column.threads.borrow().clone()))
            .collect()
    }

    /// The list to step through with the keys: the column a card is picked
    /// in, else the first with any.
    pub(super) fn board_list_in_use(&self) -> Option<(gtk::ListBox, Vec<Value>)> {
        let columns = self.board.columns.borrow();
        let filled = |column: &&Rc<Column>| {
            !column.minimized.get()
                && !column.spec.of_chats()
                && !column.threads.borrow().is_empty()
        };
        columns
            .iter()
            .find(|column| !column.spec.of_chats() && column.list.selected_row().is_some())
            .or_else(|| columns.iter().find(filled))
            .map(|column| (column.list.clone(), column.threads.borrow().clone()))
    }

    /// Show the board chosen, as it is stored now.
    pub(super) fn open_board(self: &Rc<Self>) {
        let Some(board) = self.shown_board() else {
            return;
        };
        self.board.stale.set(false);
        self.board.shown.replace(str_of(&board, "id"));
        self.show_board_look();
        self.draw_columns(&columns(&board));
        self.clone().load_board();
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.list_folders().await;
            for column in w.board.columns.borrow().iter() {
                column.title.set_label(&w.column_title(&column.spec));
                column
                    .title
                    .set_tooltip_text(Some(&w.column_place(&column.spec)));
                super::switch_folder::offer(column, w.can_switch(&column.spec));
            }
            w.watch_columns();
        });
    }

    /// Draw the columns again as the board now has them.
    pub(super) fn redraw_columns(self: &Rc<Self>) {
        if self.on_board() {
            self.open_board();
        }
    }

    /// The columns of the board on screen, those of accounts that aren't here
    /// too.
    pub(super) fn columns_shown(&self) -> Vec<ColumnSpec> {
        self.shown_board()
            .map(|board| columns(&board))
            .unwrap_or_default()
    }

    /// Draw the columns again now that the one of `from` is of `to`. A search
    /// limited to it stays with it.
    pub(super) fn redraw_switched(self: &Rc<Self>, from: &ColumnSpec, to: &ColumnSpec) {
        if !self.on_board() {
            return;
        }
        let searched = self.board.search_column.borrow().clone();
        self.draw_columns(&self.columns_shown());
        if searched.is_some_and(|column| column.spec == *from) {
            let columns = self.board.columns.borrow();
            let now = columns.iter().find(|column| column.spec == *to).cloned();
            drop(columns);
            self.limit_search(now);
        }
        self.open_board();
    }

    /// The board's name, picture and background.
    pub(super) fn show_board_look(self: &Rc<Self>) {
        let Some(shown) = self.shown_board() else {
            return;
        };
        let board = &self.board;
        board.name.set_label(&str_of(&shown, "name"));
        let picture = self.board_picture(&shown);
        board.picture.set_custom_image(picture.as_ref());
        board.tile.set_visible_child_name(if picture.is_some() {
            "picture"
        } else {
            "plain"
        });
        let behind = self.background(&shown["wallpaper"]);
        board.behind.set_child(behind.as_ref());
    }

    /// Whether a column is of an account that is here: a board may come from
    /// another device. A column of chats says so itself, as those are read
    /// later.
    fn is_here(&self, spec: &ColumnSpec) -> bool {
        spec.unified() || spec.of_chats() || self.account(&spec.account).is_some()
    }

    /// Fit the columns shown to those wanted, keeping what is the same.
    pub(super) fn draw_columns(self: &Rc<Self>, wanted: &[ColumnSpec]) {
        let old = self.board.columns.take();
        let mut kept: Vec<Rc<Column>> = Vec::new();
        for spec in wanted.iter().filter(|spec| self.is_here(spec)) {
            let same = old.iter().find(|column| {
                column.spec == *spec && column.minimized.get() == self.is_minimized(spec)
            });
            let column = match same {
                Some(column) => column.clone(),
                None => self.new_column(spec.clone()),
            };
            kept.push(column);
        }
        let mut fewer = false;
        for column in &old {
            if !kept.iter().any(|other| Rc::ptr_eq(other, column)) {
                self.board.columns_box.remove(&column.widget);
                fewer = true;
            }
        }
        let mut before: Option<gtk::Box> = None;
        for column in &kept {
            let widget = &column.widget;
            if widget.parent().is_none() {
                self.board
                    .columns_box
                    .insert_child_after(widget, before.as_ref());
            } else {
                self.board
                    .columns_box
                    .reorder_child_after(widget, before.as_ref());
            }
            before = Some(widget.clone());
        }
        let searched = self.board.search_column.borrow().clone();
        if searched.is_some_and(|at| !kept.iter().any(|column| Rc::ptr_eq(column, &at))) {
            self.limit_search(None);
        }
        self.board.columns.replace(kept);
        self.place_web_columns();
        if fewer {
            // With the columns in place, which it goes through.
            self.clear_picks();
        }
    }

    /// Have the core watch the folders on screen, as it only does inboxes by
    /// itself, and let go of those no longer shown.
    pub(super) fn watch_columns(self: &Rc<Self>) {
        let mut wanted: Vec<(String, String)> = Vec::new();
        if self.on_board() {
            let listed = self.board.listed.borrow();
            let accounts = self.accounts.borrow();
            let mail = accounts.iter().filter(|account| {
                !is_feeds(account) && account["paused"] != true && account["id"] != "local"
            });
            for account in mail {
                let id = str_of(account, "id");
                for column in self.board.columns.borrow().iter() {
                    let spec = &column.spec;
                    let folder = if spec.inbox() || spec.starred() {
                        None
                    } else if spec.unified() && account["included_in_unified"] != false {
                        listed.get(&id).and_then(|listed| {
                            folders::for_role(listed, &spec.folder.to_lowercase())
                        })
                    } else {
                        (spec.account == id).then(|| spec.folder.clone())
                    };
                    let watch = folder.map(|folder| (id.clone(), folder));
                    wanted.extend(watch.filter(|watch| !wanted.contains(watch)));
                }
            }
        }
        let watched = self.board.watched.replace(wanted.clone());
        let ended = watched.iter().filter(|watch| !wanted.contains(watch));
        let begun = wanted.iter().filter(|watch| !watched.contains(watch));
        let calls: Vec<(&'static str, Value)> = ended
            .map(|watch| ("watch.stop", watch))
            .chain(begun.map(|watch| ("watch.start", watch)))
            .map(|(method, (account, folder))| {
                (method, json!({ "account": account, "folder": folder }))
            })
            .collect();
        let w = self.clone();
        glib::spawn_future_local(async move {
            for (method, params) in calls {
                // Mail still comes in as the folders are synced.
                if let Err(err) = w.core.call(method, params).await {
                    eprintln!("meron-gnome: {method}: {err}");
                }
            }
        });
    }

    /// The "+" menu: every unified folder, then each account's own, one column
    /// each. Those on the board already can't be picked again.
    fn fill_add_choices(&self) {
        let list = &self.board.add_list;
        list.remove_all();
        let mut rows: Vec<(usize, String, Option<ColumnSpec>)> = Vec::new();
        let there: Vec<ColumnSpec> = self
            .board
            .columns
            .borrow()
            .iter()
            .map(|column| column.spec.clone())
            .collect();
        let mut add = |depth: usize, icon: &str, text: &str, spec: Option<ColumnSpec>| {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            if depth == 0 {
                line.append(&label(text, &["heading", "dim-label"]));
            } else {
                line.set_margin_start((depth as i32 - 1) * 16);
                line.append(&gtk::Image::from_icon_name(icon));
                let title = label(text, if spec.is_some() { &[] } else { &["dim-label"] });
                title.set_max_width_chars(28);
                line.append(&title);
            }
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .activatable(spec.is_some())
                .selectable(false)
                .build();
            if spec.as_ref().is_some_and(|spec| there.contains(spec)) {
                row.set_sensitive(false);
                row.set_tooltip_text(Some(t("kanban.columns.alreadyThere")));
            }
            list.append(&row);
            rows.push((depth, text.to_string(), spec));
        };
        add(0, "", t("accounts.unified"), None);
        for (at, folder) in FOLDERS.iter().enumerate() {
            let spec = ColumnSpec::everywhere(folder.role);
            add(1, folder.icon, folder.label.t(), Some(spec));
            if at == 0 {
                let spec = ColumnSpec::everywhere("starred");
                add(1, "starred-symbolic", t("filters.starred"), Some(spec));
            }
        }
        let listed = self.board.listed.borrow();
        for account in self.accounts.borrow().iter() {
            let id = str_of(account, "id");
            add(0, "", &crate::account_name(account), None);
            for row in listed
                .get(&id)
                .map(|all| folders::tree(all))
                .unwrap_or_default()
            {
                let name_shown = super::folder_actions::row_name(&row, is_feeds(account));
                let folder = row.folder.unwrap_or_default();
                let (name, role) = (str_of(&folder, "name"), str_of(&folder, "role"));
                let icon = match FOLDERS.iter().find(|known| known.role == role) {
                    Some(_) if is_feeds(account) => "application-rss+xml-symbolic",
                    Some(known) => known.icon,
                    None => "folder-symbolic",
                };
                let spec = (!name.is_empty()).then(|| ColumnSpec::new(&id, &name));
                add(row.depth + 1, icon, &name_shown, spec);
            }
        }
        for account in self.chats.accounts.borrow().iter() {
            add(0, "", &self.chat_account_label(account), None);
            for choice in self.chat_source_choices(account, false) {
                let (account, folder) = &choice.source;
                let spec = ColumnSpec::new(account, folder);
                add(1, "user-available-symbolic", &choice.name, Some(spec));
            }
        }
        let choices = rows.iter().filter(|(_, _, spec)| spec.is_some()).count();
        self.board
            .add_filter
            .set_visible(choices > FOLDER_FILTER_FROM);
        let needle = self.board.add_filter.downgrade();
        *self.board.add_choices.borrow_mut() =
            rows.iter().map(|(_, _, spec)| spec.clone()).collect();
        list.set_filter_func(move |row| {
            let keys: Vec<(usize, &str, bool)> = rows
                .iter()
                .map(|(depth, text, spec)| (*depth, text.as_str(), spec.is_some()))
                .collect();
            let typed = needle.upgrade().map(|needle| needle.text());
            folders::filtered(&keys, &typed.unwrap_or_default())
                .get(row.index() as usize)
                .copied()
                .unwrap_or(true)
        });
    }

    /// The column the focus goes to comes into view, also as one of its menus
    /// opens, its name's among them.
    fn follow_focus(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.window.connect_focus_widget_notify(move |window| {
            let Some(w) = w.upgrade().filter(|w| w.on_board()) else {
                return;
            };
            let mut at = gtk::prelude::GtkWindowExt::focus(window);
            while let Some(widget) = at {
                if widget.has_css_class("kanban-column") {
                    if let Ok(column) = widget.downcast::<gtk::Box>() {
                        w.bring_into_view(&column);
                    }
                    return;
                }
                at = widget.parent();
            }
        });
    }

    /// Open the conversation of `row`, whose column stays in view if it is on
    /// the board.
    pub(super) fn open_row(self: &Rc<Self>, row: &gtk::ListBoxRow, thread: Value) {
        let mut at = row.parent();
        while let Some(widget) = at.take_if(|widget| !widget.has_css_class("kanban-column")) {
            at = widget.parent();
        }
        let column = at.and_downcast::<gtk::Box>();
        let picked = column.map(|column| (str_of(&thread, "thread_id"), column.downgrade()));
        self.board.picked_in.replace(picked);
        self.clone().open_thread(thread, super::Target::Current);
    }

    /// Scroll the board to `column`, as wide as it is once laid out: a
    /// minimized one opens as it is clicked.
    pub(super) fn bring_into_view(self: &Rc<Self>, column: &gtk::Box) {
        let (w, shown) = (Rc::downgrade(self), column.downgrade());
        crate::fold::after_layout(column, move || {
            if let (Some(w), Some(shown)) = (w.upgrade(), shown.upgrade()) {
                w.board.show_column(&shown);
            }
        });
    }

    /// The widget of a column, unless its account isn't here.
    pub(super) fn widget_of(&self, placed: &Placed) -> Option<gtk::Box> {
        match placed {
            Placed::Mail(spec) => {
                let columns = self.board.columns.borrow();
                let column = columns.iter().find(|column| column.spec == *spec);
                column.map(|column| column.widget.clone())
            }
            Placed::Web(id) => self.board.web.widget(id),
        }
    }

    /// Put the web columns of the board shown among its others.
    pub(super) fn place_web_columns(self: &Rc<Self>) {
        let columns = &self.board.columns_box;
        for gone in self.draw_web_columns() {
            if gone.parent().is_some() {
                columns.remove(&gone);
            }
        }
        let mut before: Option<gtk::Box> = None;
        for placed in self.arranged() {
            let Some(widget) = self.widget_of(&placed) else {
                continue;
            };
            if widget.parent().is_none() {
                columns.insert_child_after(&widget, before.as_ref());
            } else {
                columns.reorder_child_after(&widget, before.as_ref());
            }
            before = Some(widget);
        }
        self.show_board_head();
        self.fit_columns();
    }

    pub(super) fn load_board(self: Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns {
            self.clone().load_column(column, Load::Quiet);
        }
    }

    /// The store changed: show it, but where it may not have all that was
    /// found.
    pub(super) fn follow_board(self: Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.into_iter().filter(|column| !column.live.get()) {
            self.clone().load_column(column, Load::Quiet);
        }
    }

    /// Fetch what the columns show from the servers.
    pub(super) fn fetch_board(self: Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns {
            self.clone().load_column(column, Load::Fetch);
        }
    }
}

/// The wheel with Shift held moves the board sideways, wherever the pointer
/// is. GTK does so by itself only beside the columns: a list that scrolls up
/// and down keeps the event, though it has nowhere to go sideways.
fn scroll_sideways_with_shift(scroll: &gtk::ScrolledWindow) {
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    let scrolls = scroll.downgrade();
    wheel.connect_scroll(move |wheel, _, dy| {
        let shift = gtk::gdk::ModifierType::SHIFT_MASK;
        let Some(scroll) = scrolls.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let across = scroll.hadjustment();
        // A board that fits leaves it to what is in the columns.
        if !wheel.current_event_state().contains(shift)
            || across.upper() - across.lower() <= across.page_size()
        {
            return glib::Propagation::Proceed;
        }
        // As far as GTK's own scrolling goes.
        let step = match wheel.unit() {
            gtk::gdk::ScrollUnit::Wheel => across.page_size().powf(2.0 / 3.0),
            _ => 2.5,
        };
        across.set_value(across.value() + dy * step);
        glib::Propagation::Stop
    });
    scroll.add_controller(wheel);
}
