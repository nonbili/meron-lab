//! The kanban board, as in Meron: one column per folder (unified, or of one
//! account), threads as cards, and the conversation opening beside the board
//! in the same tabbed reading pane the mail view uses.

use super::boards::{Card, ColumnSpec, Dropped, columns, dropped, one_line};
use super::chat_sources::Source;
use super::more::Pager;
use super::{
    FOLDER_FILTER_FROM, FOLDERS, Load, Target, Window, ask, folders, is_feeds, label, str_of,
};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

struct Column {
    spec: ColumnSpec,
    widget: gtk::Box,
    avatar: adw::Avatar,
    title: gtk::Label,
    list: gtk::ListBox,
    count: gtk::Label,
    pager: Rc<Pager>,
    /// The search, filter and "Has Attachment" it was last read with.
    asked: RefCell<Option<(String, Filter, bool)>>,
    threads: RefCell<Vec<Value>>,
    minimized: Cell<bool>,
    /// Loads started, and the latest one shown, so a slow load doesn't put
    /// older mail back over newer.
    loads_started: Cell<u64>,
    load_shown: Cell<u64>,
    /// Asked of the server once, when it was never fetched.
    fetched: Cell<bool>,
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

/// A saved search narrowed by what is typed. The core reads each side of a
/// line starting with AND as a search of its own, so nothing left open in the
/// saved one reaches into the other.
fn narrowed(saved: Option<&str>, typed: &str) -> String {
    let typed = typed.trim();
    let Some(saved) = saved else {
        return typed.to_string();
    };
    // A leading OR would be a stray word there.
    let mut extra = typed;
    while let Some(rest) = extra.strip_prefix("OR") {
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            break;
        }
        extra = rest.trim_start();
    }
    if extra.is_empty() {
        saved.to_string()
    } else {
        format!("{saved}\nAND {extra}")
    }
}

/// The call that reads a column, and its parameters.
fn reading(
    spec: &ColumnSpec,
    query: &str,
    filter: &str,
    attachments: bool,
) -> (&'static str, Value) {
    let mut params = json!({
        "limit": super::more::PAGE,
        "query": query,
        "filter": filter,
        "attachments": attachments,
    });
    if spec.starred() {
        return ("mail.starredItems", params);
    }
    if spec.unified() {
        params["folder_role"] = json!(spec.folder.to_lowercase());
        return ("messages.unifiedRecent", params);
    }
    params["account"] = json!(spec.account);
    params["folder"] = json!(spec.folder);
    params["group"] = json!(true);
    ("messages.recent", params)
}

/// What a column says when it lists nothing.
fn nothing_here(says: &str) -> gtk::Label {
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
const COLUMN_WIDTH_RANGE: (i32, i32) = (240, 700);
const COLUMN_WIDTH_STEP: i32 = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    All,
    Unread,
    Starred,
}

pub struct Board {
    pub root: adw::ToolbarView,
    /// Its end holds the window buttons, unless the conversation or the side
    /// panel beside it does (see Window::sync_window_buttons).
    pub header: adw::HeaderBar,
    split: gtk::Paned,
    /// Whether the divider has had its first place; after that it stays
    /// where the user drags it.
    placed: Cell<bool>,
    pub reader_slot: adw::Bin,
    pub search: gtk::SearchEntry,
    /// The search with its options, and the one column it is limited to, if
    /// any ("Search in" among the options).
    search_field: super::search::SearchField,
    search_column: RefCell<Option<Rc<Column>>>,
    scope_choice: gtk::DropDown,
    columns_box: gtk::Box,
    name: gtk::Label,
    tile: gtk::Stack,
    picture: adw::Avatar,
    /// The board's background, behind its columns.
    behind: gtk::Overlay,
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
    pub unreads: RefCell<BTreeMap<String, u64>>,
    /// The boards or accounts changed while no board was shown.
    pub stale: Cell<bool>,
    /// How many times they were counted, for a count to know it is the last.
    pub counts: Cell<u64>,
    /// The card being dragged and the column it is from, and whether the
    /// columns wait for it to land before they are drawn again.
    carried: RefCell<Option<(Rc<Column>, Card)>>,
    redraw: Cell<bool>,
    lock_scroll: Cell<bool>,
    lock_action: gio::SimpleAction,
    /// The folders the core watches for the columns on screen.
    watched: RefCell<Vec<(String, String)>>,
    add_button: gtk::MenuButton,
    add_list: gtk::ListBox,
    add_filter: gtk::SearchEntry,
    /// What each row of `add_list` adds; None for section headings.
    add_choices: RefCell<Vec<Option<ColumnSpec>>>,
    pub filters: [gtk::ToggleButton; 3],
    columns: RefCell<Vec<Rc<Column>>>,
    filter: Cell<Filter>,
    /// The board menu's settings: only threads with attachments, and the
    /// columns' width with the stepper that changes it.
    attachments_only: Cell<bool>,
    column_width: Cell<i32>,
    width_label: gtk::Label,
    menu_button: gtk::MenuButton,
    narrower: gtk::Button,
    wider: gtk::Button,
}

/// The board's menu, as in Meron's: the attachment filter, marking every
/// column read, adding a column, the columns' width, and the board's
/// settings. Returns the button and the width stepper's parts.
fn board_menu() -> (gtk::MenuButton, gtk::Label, gtk::Button, gtk::Button) {
    let filter = gio::Menu::new();
    filter.append(Some("Has Attachment"), Some("board.has-attachment"));
    let actions = gio::Menu::new();
    actions.append(
        Some("Mark All Columns as Read"),
        Some("board.mark-all-read"),
    );
    actions.append(Some("Add Column…"), Some("board.add-column"));
    let layout = gio::Menu::new();
    let width_item = gio::MenuItem::new(None, None);
    width_item.set_attribute_value("custom", Some(&"column-width".to_variant()));
    layout.append_item(&width_item);
    layout.append(
        Some("Lock Scroll While Dragging"),
        Some("board.lock-scroll"),
    );
    let settings = gio::Menu::new();
    settings.append(Some("Board Settings…"), Some("board.settings"));
    let menu = gio::Menu::new();
    for section in [&filter, &actions, &layout, &settings] {
        menu.append_section(None, section);
    }

    // Column width with a − and + on either side of the value, in one row.
    let stepper = |icon: &str, tooltip: &str| {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(tooltip));
        button.add_css_class("flat");
        button.add_css_class("circular");
        button
    };
    let narrower = stepper("list-remove-symbolic", "Narrower Columns");
    let wider = stepper("list-add-symbolic", "Wider Columns");
    let width_label = gtk::Label::new(None);
    width_label.add_css_class("numeric");
    width_label.set_width_chars(7);
    let name = gtk::Label::builder()
        .label("Column Width")
        .xalign(0.0)
        .hexpand(true)
        .build();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("menu-stepper");
    row.append(&name);
    row.append(&narrower);
    row.append(&width_label);
    row.append(&wider);

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.add_child(&row, "column-width");
    let button = gtk::MenuButton::builder()
        .icon_name("view-more-horizontal-symbolic")
        .tooltip_text("Board Menu")
        .popover(&popover)
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    (button, width_label, narrower, wider)
}

impl Board {
    fn save_sensitive(&self, column: bool) {
        let save = &self.search_field.options.save;
        save.set_sensitive(column);
        save.set_tooltip_text(Some(if column {
            "Add a column showing what this search finds"
        } else {
            "Pick a folder's column under \"Search In\" first: a saved search lives in its folder"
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
    }

    /// The core watches none of the folders any more.
    pub fn forget_watches(&self) {
        self.watched.take();
    }

    pub fn shows_reader(&self) -> bool {
        self.reader_slot.is_visible()
    }

    pub fn new() -> Board {
        // Centered, as wide as the mail view's, so switching between the two
        // leaves it in place.
        let search_field = super::search::search_field("Search board");
        let search = search_field.entry.clone();
        search_field.options.save.set_visible(true);
        let search_width = adw::Clamp::builder()
            .maximum_size(super::SEARCH_WIDTH)
            .tightening_threshold(400)
            .child(&search_field.root)
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .title_widget(&search_width)
            .build();

        // Title row: the board's tile and name, then the filters.
        let plain = gtk::Image::from_icon_name("view-dual-symbolic");
        plain.add_css_class("board-tile");
        let picture = adw::Avatar::new(36, None, false);
        let tile = gtk::Stack::new();
        tile.add_named(&plain, Some("plain"));
        tile.add_named(&picture, Some("picture"));
        let name = label("", &["title-3"]);
        name.set_hexpand(true);
        let filter_button = |icon: &str, text: &str| {
            gtk::ToggleButton::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name(icon)
                        .label(text)
                        .build(),
                )
                .build()
        };
        let all = filter_button("mail-inbox-symbolic", "All");
        let unread = filter_button("mail-unread-symbolic", "Unread");
        let starred = filter_button("starred-symbolic", "Starred");
        unread.set_group(Some(&all));
        starred.set_group(Some(&all));
        all.set_active(true);
        let filters_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        filters_box.add_css_class("linked");
        filters_box.append(&all);
        filters_box.append(&unread);
        filters_box.append(&starred);
        // Next to the filters, as in Meron: what only the board offers.
        let (board_menu, width_label, narrower, wider) = board_menu();
        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        title_row.add_css_class("board-title");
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
            .placeholder_text("Filter Folders")
            .visible(false)
            .build();
        add_filter.add_css_class("folder-filter");
        let add_content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        add_content.append(&add_filter);
        add_content.append(&add_scroll);
        let add_button = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add Column")
            .popover(&gtk::Popover::builder().child(&add_content).build())
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        add_button.add_css_class("circular");
        let add_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        add_slot.add_css_class("kanban-add");
        add_slot.append(&add_button);
        add_button.set_vexpand(true);
        let columns_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        columns_box.add_css_class("board-columns");
        columns_box.append(&add_slot);
        let columns_scroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&columns_box)
            .build();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("board");
        content.append(&title_row);
        let behind = gtk::Overlay::new();
        behind.set_vexpand(true);
        behind.add_overlay(&columns_scroll);
        behind.set_measure_overlay(&columns_scroll, true);
        content.append(&behind);

        // The conversation opens beside the board, so the columns stay in
        // view while reading. The divider between them can be dragged to
        // give either side more room.
        let reader_slot = adw::Bin::builder()
            .visible(false)
            .width_request(360)
            .build();
        let split = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&content)
            .end_child(&reader_slot)
            // The columns scroll sideways, so they give way when room is
            // short; the conversation keeps its minimum width.
            .shrink_start_child(true)
            .shrink_end_child(false)
            .build();

        let root = adw::ToolbarView::new();
        root.add_top_bar(&header);
        root.set_content(Some(&split));
        root.set_top_bar_style(adw::ToolbarStyle::Flat);

        Board {
            root,
            header,
            split,
            placed: Cell::new(false),
            reader_slot,
            search,
            search_field,
            search_column: RefCell::default(),
            scope_choice: gtk::DropDown::from_strings(&["All Columns"]),
            columns_box,
            name,
            tile,
            picture,
            behind,
            boards: RefCell::default(),
            stored: Cell::new(false),
            shown: RefCell::default(),
            saves: Cell::new(0),
            minimized: RefCell::default(),
            listed: RefCell::default(),
            unreads: RefCell::default(),
            stale: Cell::new(false),
            counts: Cell::new(0),
            carried: RefCell::default(),
            redraw: Cell::new(false),
            lock_scroll: Cell::new(false),
            lock_action: gio::SimpleAction::new_stateful("lock-scroll", None, &false.to_variant()),
            watched: RefCell::default(),
            add_button,
            add_list,
            add_filter,
            add_choices: RefCell::default(),
            filters: [all, unread, starred],
            columns: RefCell::default(),
            filter: Cell::new(Filter::All),
            attachments_only: Cell::new(false),
            column_width: Cell::new(COLUMN_WIDTH),
            width_label,
            menu_button,
            narrower,
            wider,
        }
    }
}

impl Window {
    /// Connect the board's controls; called once the window exists.
    pub(super) fn wire_board(self: &Rc<Self>) {
        for (button, filter) in
            self.board
                .filters
                .iter()
                .zip([Filter::All, Filter::Unread, Filter::Starred])
        {
            let w = self.clone();
            button.connect_toggled(move |button| {
                if button.is_active() {
                    w.board.filter.set(filter);
                    w.clone().load_board();
                }
            });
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
                w.board.add_button.popdown();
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
        let popover = self.board.add_button.popover().expect("it has a popover");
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
        popover.connect_closed(move |_| {
            if let Some(filter) = filter.upgrade() {
                filter.set_text("");
            }
        });
        let list = self.board.add_list.downgrade();
        self.board.add_filter.connect_search_changed(move |_| {
            if let Some(list) = list.upgrade() {
                list.invalidate_filter();
            }
        });
        self.scroll_while_dragging();
    }

    /// The board search's options, plus Meron's "Search in" (every column or
    /// one) and "Save Search as Column".
    fn wire_board_search(self: &Rc<Self>) {
        let field = &self.board.search_field;
        self.wire_search_options(field);
        let label = gtk::Label::builder()
            .label("Search In")
            .hexpand(true)
            .xalign(0.0)
            .build();
        field.options.scope.append(&label);
        field.options.scope.append(&self.board.scope_choice);

        // While the columns are listed, the choice jumps to the first and back.
        let listing = Rc::new(Cell::new(false));
        let w = self.clone();
        let filling = listing.clone();
        let follow =
            Rc::new(move |choice: &gtk::DropDown| {
                if filling.get() {
                    return;
                }
                let column = match choice.selected() {
                    0 | gtk::INVALID_LIST_POSITION => None,
                    at => w.board.columns.borrow().get(at as usize - 1).cloned(),
                };
                let changed = match (w.board.search_column.borrow().as_ref(), column.as_ref()) {
                    (Some(a), Some(b)) => !Rc::ptr_eq(a, b),
                    (a, b) => a.is_some() != b.is_some(),
                };
                w.board
                    .save_sensitive(column.as_ref().map(|column| &column.spec).is_some_and(
                        |spec| spec.query.is_none() && !spec.starred() && !spec.of_chats(),
                    ));
                *w.board.search_column.borrow_mut() = column;
                if changed && !w.board.search.text().is_empty() {
                    w.clone().load_board();
                }
            });
        let chosen = follow.clone();
        self.board
            .scope_choice
            .connect_selected_notify(move |choice| chosen(choice));

        // The choice lists the columns there are when the options open.
        let w = self.clone();
        field
            .options
            .button
            .popover()
            .expect("options have a popover")
            .connect_show(move |_| {
                let columns = w.board.columns.borrow();
                let mut names = vec!["All Columns".to_string()];
                names.extend(columns.iter().map(|column| w.column_place(&column.spec)));
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let chosen = w.board.search_column.borrow().as_ref().and_then(|column| {
                    columns
                        .iter()
                        .position(|c| Rc::ptr_eq(c, column))
                        .map(|at| at as u32 + 1)
                });
                let choice = &w.board.scope_choice;
                listing.set(true);
                choice.set_model(Some(&gtk::StringList::new(&names)));
                choice.set_selected(chosen.unwrap_or(0));
                listing.set(false);
                follow(choice);
            });
        self.board.save_sensitive(false);

        // A saved search lives in one column's account and folder, as in Meron.
        let w = self.clone();
        field.options.save.connect_clicked(move |_| {
            let w = w.clone();
            glib::spawn_future_local(async move {
                let Some(column) = w.board.search_column.borrow().clone() else {
                    return;
                };
                let Some(query) = w
                    .built_query(&w.board.search_field)
                    .await
                    .filter(|q| !q.trim().is_empty())
                else {
                    return;
                };
                if let Some(popover) = w.board.search_field.options.button.popover() {
                    popover.popdown();
                }
                let mut spec = column.spec.clone();
                spec.query = Some(one_line(&query));
                *w.board.search_column.borrow_mut() = None;
                w.board.search.set_text("");
                // Beside the column it searches.
                w.change_columns(|columns| {
                    if !columns.contains(&spec) {
                        let at = columns.iter().position(|other| *other == column.spec);
                        columns.insert(at.map_or(columns.len(), |at| at + 1), spec);
                    }
                });
                w.redraw_columns();
            });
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
            let columns = w.board.columns.borrow().clone();
            w.clone().mark_read(columns);
        });
        actions.add_action(&read);

        let w = self.clone();
        let add = gio::SimpleAction::new("add-column", None);
        add.connect_activate(move |_, _| {
            // The "+" at the end of the row, scrolled into view.
            w.board.add_button.grab_focus();
            w.board.add_button.popup();
        });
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
        let settings = gio::SimpleAction::new("settings", None);
        settings.connect_activate(move |_, _| w.board_settings());
        actions.add_action(&settings);
        self.window.insert_action_group("board", Some(&actions));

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
        for column in self
            .board
            .columns
            .borrow()
            .iter()
            .filter(|c| !c.minimized.get())
        {
            column.widget.set_size_request(width, -1);
        }
    }

    /// Mark everything in some columns read, the way Meron does per column: a
    /// feed account's items, a folder of an account, or of all of them. Not a
    /// saved search's: more is in its folder than it shows.
    fn mark_read(self: Rc<Self>, columns: Vec<Rc<Column>>) {
        let calls: Vec<(&'static str, Value)> = columns
            .iter()
            .filter_map(|column| self.marking_read(&column.spec))
            .collect();
        let chats: Vec<Source> = columns
            .iter()
            .filter(|column| column.spec.of_chats())
            .map(|column| column.spec.source())
            .collect();
        glib::spawn_future_local(async move {
            for (method, params) in calls {
                if let Err(err) = self.core.call(method, params).await {
                    self.say(&format!("Couldn't mark it all as read: {err}"));
                    // Some of it may be.
                    return self.mail_changed();
                }
            }
            if !chats.is_empty() && !self.mark_chats_read(&chats).await {
                self.say("Couldn't mark every chat as read");
            } else {
                self.say("All marked as read");
            }
            self.mail_changed();
        });
    }

    fn marking_read(&self, spec: &ColumnSpec) -> Option<(&'static str, Value)> {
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

    fn column_of_feeds(&self, spec: &ColumnSpec) -> bool {
        self.account(&spec.account)
            .is_some_and(|account| is_feeds(&account))
    }

    /// What a column is called: its search, or its folder.
    fn column_title(&self, spec: &ColumnSpec) -> String {
        if let Some(query) = &spec.query {
            return query.clone();
        }
        if spec.of_chats() {
            return self.chat_source_title(&spec.source());
        }
        if spec.starred() {
            return "Unified starred".to_string();
        }
        if spec.unified() {
            let label = spec.role().map_or(spec.folder.as_str(), |role| role.label);
            return format!("Unified {}", label.to_lowercase());
        }
        if spec.inbox() {
            return match self.account(&spec.account) {
                Some(account) if is_feeds(&account) => str_of(&account, "display_name"),
                _ => FOLDERS[0].label.to_string(),
            };
        }
        let listed = self.board.listed.borrow();
        let row = listed.get(&spec.account).and_then(|listed| {
            folders::tree(listed).into_iter().find(|row| {
                let folder = row.folder.as_ref();
                folder.is_some_and(|folder| str_of(folder, "name") == spec.folder)
            })
        });
        row.map_or_else(|| spec.folder.clone(), |row| row.leaf)
    }

    /// The same, with whose folder it is.
    fn column_place(&self, spec: &ColumnSpec) -> String {
        let title = self.column_title(spec);
        if let Some(account) = self.source_account(&spec.account) {
            let whose = self.chat_account_label(&account);
            return if whose == title {
                title
            } else {
                format!("{whose} / {title}")
            };
        }
        match self.account(&spec.account) {
            Some(account) if str_of(&account, "display_name") != title => {
                format!("{} / {title}", str_of(&account, "display_name"))
            }
            _ => title,
        }
    }

    /// Show the board chosen, as it is stored now.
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
            }
            w.watch_columns();
        });
    }

    /// Draw the columns again as the board now has them.
    fn redraw_columns(self: &Rc<Self>) {
        if self.on_board() {
            self.open_board();
        }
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

    /// Fit the columns shown to those wanted, keeping what is the same.
    fn draw_columns(self: &Rc<Self>, wanted: &[ColumnSpec]) {
        let old = self.board.columns.take();
        // Of accounts that are here: a board may come from another device. A
        // column of chats says so itself, as those are read later.
        let here = |spec: &ColumnSpec| {
            spec.unified() || spec.of_chats() || self.account(&spec.account).is_some()
        };
        let mut kept: Vec<Rc<Column>> = Vec::new();
        for spec in wanted.iter().filter(|spec| here(spec)) {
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
            self.board.search_column.replace(None);
        }
        self.board.columns.replace(kept);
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
                row.set_tooltip_text(Some("On the board already"));
            }
            list.append(&row);
            rows.push((depth, text.to_string(), spec));
        };
        add(0, "", "Unified", None);
        for (at, folder) in FOLDERS.iter().enumerate() {
            let spec = ColumnSpec::everywhere(folder.role);
            add(1, folder.icon, folder.label, Some(spec));
            if at == 0 {
                let spec = ColumnSpec::everywhere("starred");
                add(1, "starred-symbolic", "Starred", Some(spec));
            }
        }
        let listed = self.board.listed.borrow();
        for account in self.accounts.borrow().iter() {
            let id = str_of(account, "id");
            add(0, "", &str_of(account, "display_name"), None);
            for row in listed
                .get(&id)
                .map(|all| folders::tree(all))
                .unwrap_or_default()
            {
                let folder = row.folder.unwrap_or_default();
                let (name, role) = (str_of(&folder, "name"), str_of(&folder, "role"));
                let icon = match FOLDERS.iter().find(|known| known.role == role) {
                    Some(_) if is_feeds(account) => "application-rss+xml-symbolic",
                    Some(known) => known.icon,
                    None => "folder-symbolic",
                };
                let spec = (!name.is_empty()).then(|| ColumnSpec::new(&id, &name));
                add(row.depth + 1, icon, &row.leaf, spec);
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

    fn new_column(self: &Rc<Self>, spec: ColumnSpec) -> Rc<Column> {
        let avatar = match self.account(&spec.account) {
            Some(account) => self.account_avatar(&account, 28),
            None if spec.of_chats() => {
                let account = self.source_account(&spec.account).unwrap_or_default();
                let picture = str_of(&account, "avatar");
                self.chat_avatar(&str_of(&account, "name"), &picture, 28)
            }
            None => adw::Avatar::new(28, Some("Unified"), true),
        };
        let title = label(&self.column_title(&spec), &["heading"]);
        title.set_tooltip_text(Some(&self.column_place(&spec)));
        title.set_hexpand(true);
        let count = gtk::Label::new(None);
        count.add_css_class("count-badge");
        count.set_valign(gtk::Align::Center);
        count.set_visible(false);
        let minimize = gtk::Button::from_icon_name("list-remove-symbolic");
        minimize.set_tooltip_text(Some("Minimize Column"));
        minimize.add_css_class("flat");
        minimize.add_css_class("circular");
        let menu = self.column_menu(&spec);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("kanban-head");
        head.append(&avatar);
        head.append(&title);
        head.append(&count);
        head.append(&minimize);
        head.append(&menu);

        let list = gtk::ListBox::new();
        list.add_css_class("kanban-list");
        let list_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let pager = Pager::new(list_scroll);
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("kanban-column");
        // As wide as the user set it, not as there is room.
        widget.set_hexpand(false);
        widget.set_size_request(self.board.column_width.get(), -1);
        widget.append(&head);
        widget.append(&pager.widget);

        let column = Rc::new(Column {
            spec,
            widget,
            avatar,
            title: title.clone(),
            list,
            count,
            pager,
            asked: RefCell::default(),
            threads: RefCell::default(),
            minimized: Cell::new(false),
            loads_started: Cell::new(0),
            load_shown: Cell::new(0),
            fetched: Cell::new(false),
        });
        self.clone().make_draggable(&column, &head);
        self.take_cards(&column);
        self.wire_triage(&column.list);

        // The column holds its widgets, so what they do holds it weakly: one
        // taken off the board would stay in memory.
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        column.pager.connect(move || {
            if let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) {
                w.load_column(c, Load::More);
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        column.list.connect_row_activated(move |_, row| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            let thread = c.threads.borrow().get(row.index() as usize).cloned();
            if let Some(thread) = thread {
                w.open_thread(thread, Target::Current);
            }
        });
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        super::on_double_click(&column.list, move |index| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            let thread = c.threads.borrow().get(index).cloned();
            if let Some(thread) = thread {
                w.keep_thread(&str_of(&thread, "thread_id"));
            }
        });

        // Minimized, a column shrinks to a narrow strip with its avatar and
        // count, as in Meron.
        let parts: Vec<glib::WeakRef<gtk::Widget>> = [
            title.upcast_ref::<gtk::Widget>(),
            menu.upcast_ref(),
            column.pager.widget.upcast_ref(),
        ]
        .map(|part| part.downgrade())
        .into();
        let (c, w) = (Rc::downgrade(&column), Rc::downgrade(self));
        let (shrunk, head) = (minimize.downgrade(), head.downgrade());
        let show = move |minimized: bool| {
            let (Some(c), Some(w)) = (c.upgrade(), w.upgrade()) else {
                return;
            };
            let (Some(shrunk), Some(head)) = (shrunk.upgrade(), head.upgrade()) else {
                return;
            };
            c.minimized.set(minimized);
            for part in parts.iter().filter_map(|part| part.upgrade()) {
                part.set_visible(!minimized);
            }
            let width = if minimized {
                64
            } else {
                w.board.column_width.get()
            };
            c.widget.set_size_request(width, -1);
            head.set_orientation(if minimized {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            shrunk.set_icon_name(if minimized {
                "list-add-symbolic"
            } else {
                "list-remove-symbolic"
            });
            shrunk.set_tooltip_text(Some(if minimized {
                "Expand Column"
            } else {
                "Minimize Column"
            }));
        };
        show(self.is_minimized(&column.spec));
        let (w, c) = (Rc::downgrade(self), Rc::downgrade(&column));
        minimize.connect_clicked(move |_| {
            let (Some(w), Some(c)) = (w.upgrade(), c.upgrade()) else {
                return;
            };
            let minimized = !c.minimized.get();
            show(minimized);
            w.save_minimized(&c.spec, minimized);
        });
        column
    }

    /// What can be done with a column.
    fn column_menu(self: &Rc<Self>, spec: &ColumnSpec) -> gtk::MenuButton {
        type Act = Rc<dyn Fn()>;
        let mut items: Vec<(&str, Act)> = Vec::new();
        if self.marking_read(spec).is_some() || spec.of_chats() {
            let (w, spec) = (Rc::downgrade(self), spec.clone());
            items.push((
                "Mark All as Read",
                Rc::new(move || {
                    let Some(w) = w.upgrade() else { return };
                    let columns = w.board.columns.borrow().clone();
                    let one = columns.into_iter().filter(|c| c.spec == spec).collect();
                    w.mark_read(one);
                }),
            ));
        }
        if let Some(query) = spec.query.clone() {
            let (w, spec) = (Rc::downgrade(self), spec.clone());
            items.push((
                "Edit Search…",
                Rc::new(move || {
                    let Some(w) = w.upgrade() else { return };
                    let (spec, query) = (spec.clone(), query.clone());
                    glib::spawn_future_local(async move {
                        let typed =
                            ask::text(&w.window, "Edit Search", "", "Search", &query, "Save").await;
                        let Some(typed) = typed.map(|typed| one_line(&typed)) else {
                            return;
                        };
                        let mut changed = spec.clone();
                        changed.query = Some(typed);
                        w.change_columns(|columns| {
                            if columns.contains(&changed) {
                                return;
                            }
                            if let Some(at) = columns.iter().position(|other| *other == spec) {
                                columns[at] = changed;
                            }
                        });
                        w.redraw_columns();
                    });
                }),
            ));
        }
        let (w, spec) = (Rc::downgrade(self), spec.clone());
        items.push((
            "Remove Column",
            Rc::new(move || {
                if let Some(w) = w.upgrade() {
                    w.change_columns(|columns| columns.retain(|other| *other != spec));
                    w.redraw_columns();
                }
            }),
        ));
        ask::menu("view-more-symbolic", "Column Menu", items)
    }

    /// While a card or a column is held at the board's edge, the board
    /// scrolls that way, unless the user locked it.
    fn scroll_while_dragging(self: &Rc<Self>) {
        const EDGE: f64 = 60.0;
        const STEP: f64 = 14.0;
        let Some(scroll) = self
            .board
            .columns_box
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return;
        };
        let at: Rc<Cell<Option<f64>>> = Rc::default();
        let over = gtk::DropControllerMotion::new();
        let (w, seen, scrolled) = (Rc::downgrade(self), at.clone(), scroll.downgrade());
        over.connect_enter(move |_, x, _| {
            if seen.replace(Some(x)).is_some() {
                return;
            }
            let Some(scroll) = scrolled.upgrade() else {
                return;
            };
            let (w, at) = (w.clone(), seen.clone());
            scroll.add_tick_callback(move |scroll, _| {
                let (Some(x), Some(w)) = (at.get(), w.upgrade()) else {
                    return glib::ControlFlow::Break;
                };
                if !w.board.lock_scroll.get() {
                    let moving = scroll.hadjustment();
                    if x < EDGE {
                        moving.set_value(moving.value() - STEP);
                    } else if x > scroll.width() as f64 - EDGE {
                        moving.set_value(moving.value() + STEP);
                    }
                }
                glib::ControlFlow::Continue
            });
        });
        let seen = at.clone();
        over.connect_motion(move |_, x, _| seen.set(Some(x)));
        over.connect_leave(move |_| at.set(None));
        scroll.add_controller(over);
    }

    /// Let the column's cards be dragged to another.
    fn carry_cards(self: &Rc<Self>, column: &Rc<Column>, first: usize) {
        for (at, thread) in column.threads.borrow().iter().enumerate().skip(first) {
            let (Some(row), Some(card)) = (column.list.row_at_index(at as i32), Card::of(thread))
            else {
                continue;
            };
            let source = gtk::DragSource::new();
            source.set_actions(gtk::gdk::DragAction::MOVE | gtk::gdk::DragAction::COPY);
            // Of this app alone: which card it is, the board knows.
            source.connect_prepare(|_, _, _| {
                let held = glib::BoxedAnyObject::new(());
                Some(gtk::gdk::ContentProvider::for_value(&held.to_value()))
            });
            let (w, from, held) = (Rc::downgrade(self), Rc::downgrade(column), row.downgrade());
            source.connect_drag_begin(move |source, _| {
                let (Some(w), Some(from), Some(row)) =
                    (w.upgrade(), from.upgrade(), held.upgrade())
                else {
                    return;
                };
                // As it looks now, before it dims.
                let picture = gtk::WidgetPaintable::new(Some(&row)).current_image();
                source.set_icon(Some(&picture), 24, 24);
                row.add_css_class("dragging");
                w.board.carried.replace(Some((from, card.clone())));
            });
            let (w, held) = (Rc::downgrade(self), row.downgrade());
            source.connect_drag_end(move |_, _, _| {
                if let Some(row) = held.upgrade() {
                    row.remove_css_class("dragging");
                }
                if let Some(w) = w.upgrade() {
                    w.board.carried.replace(None);
                    if w.board.redraw.replace(false) {
                        w.load_board();
                    }
                }
            });
            row.add_controller(source);
        }
    }

    /// Let cards of other columns be dropped on this one: moved to its
    /// folder, or copied with Ctrl held, as in Meron.
    fn take_cards(self: &Rc<Self>, column: &Rc<Column>) {
        use gtk::gdk::DragAction;
        let target = gtk::DropTarget::new(
            glib::BoxedAnyObject::static_type(),
            DragAction::MOVE | DragAction::COPY,
        );
        // With Ctrl held, copying is the one action left.
        let copies = |target: &gtk::DropTarget| {
            target
                .current_drop()
                .is_some_and(|drop| !drop.actions().contains(DragAction::MOVE))
        };
        let (w, to) = (Rc::downgrade(self), Rc::downgrade(column));
        let outcome = Rc::new(move |copy: bool| {
            let (w, to) = (w.upgrade()?, to.upgrade()?);
            let (from, card) = w.board.carried.borrow().clone()?;
            let what = dropped(&from.spec, &to.spec, &card, &w.accounts.borrow(), copy);
            Some((w, to, card, what))
        });
        let shown = outcome.clone();
        let mark = Rc::new(move |target: &gtk::DropTarget| {
            let copy = copies(target);
            if let Some((_, to, _, what)) = shown(copy) {
                if matches!(what, Dropped::Nothing | Dropped::Refused(_)) {
                    to.widget.remove_css_class("drop-here");
                } else {
                    to.widget.add_css_class("drop-here");
                }
            }
            if copy {
                DragAction::COPY
            } else {
                DragAction::MOVE
            }
        });
        let marking = mark.clone();
        target.connect_enter(move |target, _, _| marking(target));
        target.connect_motion(move |target, _, _| mark(target));
        let left = Rc::downgrade(column);
        target.connect_leave(move |_| {
            if let Some(column) = left.upgrade() {
                column.widget.remove_css_class("drop-here");
            }
        });
        target.connect_drop(move |target, _, _, _| {
            let Some((w, to, card, what)) = outcome(copies(target)) else {
                return false;
            };
            to.widget.remove_css_class("drop-here");
            match what {
                Dropped::Nothing => false,
                Dropped::Refused(why) => {
                    w.say(why);
                    false
                }
                what => {
                    let name = w.column_place(&to.spec);
                    glib::spawn_future_local(w.drop_card(card, to.spec.clone(), name, what));
                    true
                }
            }
        });
        column.widget.add_controller(target);
    }

    /// Columns are reordered by dragging them by their header, as in Meron.
    /// The column dims while it is carried, and a line on the left or right
    /// of another column shows where it will land.
    fn make_draggable(self: Rc<Self>, column: &Rc<Column>, head: &gtk::Box) {
        // A column is known by its address while it is carried.
        let id = |column: &Rc<Column>| Rc::as_ptr(column) as usize as u64;
        let source = gtk::DragSource::new();
        source.set_actions(gtk::gdk::DragAction::MOVE);
        let carried = Rc::downgrade(column);
        source.connect_prepare(move |_, _, _| {
            Some(gtk::gdk::ContentProvider::for_value(
                &id(&carried.upgrade()?).to_value(),
            ))
        });
        let carried = Rc::downgrade(column);
        source.connect_drag_begin(move |source, _| {
            let Some(carried) = carried.upgrade() else {
                return;
            };
            let picture = gtk::WidgetPaintable::new(Some(&carried.widget)).current_image();
            source.set_icon(Some(&picture), 24, 24);
            carried.widget.add_css_class("dragging");
        });
        let carried = Rc::downgrade(column);
        source.connect_drag_end(move |_, _, _| {
            if let Some(carried) = carried.upgrade() {
                carried.widget.remove_css_class("dragging");
            }
        });
        head.add_controller(source);

        let target = gtk::DropTarget::new(u64::static_type(), gtk::gdk::DragAction::MOVE);
        let landing = Rc::downgrade(column);
        let mark = move |x: f64| {
            let Some(landing) = landing.upgrade() else {
                return gtk::gdk::DragAction::empty();
            };
            let before = x < landing.widget.width() as f64 / 2.0;
            landing
                .widget
                .remove_css_class(if before { "drop-after" } else { "drop-before" });
            landing
                .widget
                .add_css_class(if before { "drop-before" } else { "drop-after" });
            gtk::gdk::DragAction::MOVE
        };
        let marked = mark.clone();
        target.connect_enter(move |_, x, _| marked(x));
        target.connect_motion(move |_, x, _| mark(x));
        let landing = Rc::downgrade(column);
        let unmark = move || {
            if let Some(landing) = landing.upgrade() {
                landing.widget.remove_css_class("drop-before");
                landing.widget.remove_css_class("drop-after");
            }
        };
        let unmarked = unmark.clone();
        target.connect_leave(move |_| unmarked());
        let (w, landing) = (Rc::downgrade(&self), Rc::downgrade(column));
        target.connect_drop(move |_, value, x, _| {
            unmark();
            let (Some(w), Some(landing)) = (w.upgrade(), landing.upgrade()) else {
                return false;
            };
            let Ok(carried) = value.get::<u64>() else {
                return false;
            };
            let mut columns = w.board.columns.borrow_mut();
            let Some(from) = columns.iter().position(|c| id(c) == carried) else {
                return false;
            };
            if Rc::ptr_eq(&columns[from], &landing) {
                return false;
            }
            let moved = columns.remove(from);
            let to = columns
                .iter()
                .position(|c| Rc::ptr_eq(c, &landing))
                .expect("the column dropped on is there");
            let to = if x < landing.widget.width() as f64 / 2.0 {
                to
            } else {
                to + 1
            };
            columns.insert(to, moved.clone());
            let previous = to.checked_sub(1).map(|at| columns[at].widget.clone());
            w.board
                .columns_box
                .reorder_child_after(&moved.widget, previous.as_ref());
            drop(columns);
            // Before or after the same column in the board as stored, which
            // may have others not shown here.
            let after = x >= landing.widget.width() as f64 / 2.0;
            w.change_columns(|columns| {
                let from = columns.iter().position(|spec| *spec == moved.spec);
                let Some(from) = from else { return };
                let spec = columns.remove(from);
                let to = columns.iter().position(|spec| *spec == landing.spec);
                let to = to.map_or(columns.len(), |to| to + usize::from(after));
                columns.insert(to, spec);
            });
            true
        });
        column.widget.add_controller(target);
    }

    pub(super) fn load_board(self: Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns {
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

    /// Show the chats as they are known now in the columns of them.
    pub(super) fn load_chat_columns(self: &Rc<Self>) {
        let columns = self.board.columns.borrow().clone();
        for column in columns.iter().filter(|column| column.spec.of_chats()) {
            self.load_chat_column(column);
        }
    }

    fn load_chat_column(self: &Rc<Self>, column: &Rc<Column>) {
        let (board, spec) = (&self.board, &column.spec);
        // Drawn again, the column would drop the card being dragged.
        if board.carried.borrow().is_some() {
            return board.redraw.set(true);
        }
        let account = self.source_account(&spec.account).unwrap_or_default();
        column.avatar.set_text(Some(&str_of(&account, "name")));
        self.show_chat_picture(&column.avatar, &str_of(&account, "avatar"));
        column.title.set_label(&self.column_title(spec));
        column
            .title
            .set_tooltip_text(Some(&self.column_place(spec)));
        let all = self.chats_of(&[spec.source()]);
        let unread = Window::news_among(&all);
        column.count.set_label(&unread.to_string());
        column.count.set_visible(unread > 0);

        let searched = board.search_column.borrow().clone();
        let searched = searched.is_none_or(|at| Rc::ptr_eq(&at, column));
        let typed = board.search.text();
        let words = if searched { typed.trim() } else { "" };
        let says = if all.is_empty() {
            self.no_chats_text(&spec.account)
        } else if words.is_empty() {
            "No Unread Chats".to_string()
        } else {
            "Nothing Found".to_string()
        };
        // Chats have no stars: filtered by them, there are none to show.
        let says = match board.filter.get() {
            Filter::Starred if !all.is_empty() => "Nothing Starred".to_string(),
            _ => says,
        };
        let chats = self.chats_passing(all, board.filter.get(), words);
        let shown = column.threads.borrow().clone();
        if shown != chats || chats.is_empty() {
            self.clone().fill_list(&column.list, &shown, &chats);
            column.list.set_placeholder(Some(&nothing_here(&says)));
            column.threads.replace(chats);
        }
    }

    fn load_column(self: Rc<Self>, column: Rc<Column>, load: Load) {
        if column.spec.of_chats() {
            return self.load_chat_column(&column);
        }
        let typed = self.board.search.text().to_string();
        let attachments = self.board.attachments_only.get();
        // The search applies to every column, or only the one it is limited to.
        let searched = self
            .board
            .search_column
            .borrow()
            .as_ref()
            .is_none_or(|c| Rc::ptr_eq(c, &column));
        let query = narrowed(
            column.spec.query.as_deref(),
            if searched { &typed } else { "" },
        );
        let filter = self.board.filter.get();
        // Another search or filter makes it another list.
        let asked = Some((query.clone(), filter, attachments));
        if *column.asked.borrow() != asked {
            column.asked.replace(asked);
            column.pager.restart();
        }
        let more = match load {
            Load::More => match column.pager.begin() {
                Some(more) => Some(more),
                None => return,
            },
            _ => None,
        };
        let limit = column.pager.limit();
        let seq = column.loads_started.get() + 1;
        column.loads_started.set(seq);
        glib::spawn_future_local(async move {
            let (method, mut params) = reading(&column.spec, &query, filter.name(), attachments);
            params["refresh"] = json!(load == Load::Fetch);
            match &more {
                Some(more) => params["before_cursor"] = json!(more.cursor),
                // Redrawn, it goes as far as it did.
                None => params["limit"] = json!(limit),
            }
            let result = match self.core.call(method, params).await {
                Ok(result) => result,
                Err(err) => {
                    if let Some(more) = &more {
                        column.pager.failed(more);
                    }
                    return self.say(&err);
                }
            };
            let board = &self.board;
            if board.search.text() != typed
                || board.filter.get() != filter
                || board.attachments_only.get() != attachments
            {
                // Nothing if it is another list by now.
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            if let Some(more) = &more
                && !column.pager.follows(more)
            {
                return;
            }
            // Never fetched, it isn't empty yet: what comes in is told.
            if result["folder_synced"] == false
                && load != Load::Fetch
                && !column.fetched.replace(true)
            {
                self.clone().load_column(column.clone(), Load::Fetch);
            }
            if seq < column.load_shown.get() {
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            // Drawn again, the column would drop the card being dragged.
            if board.carried.borrow().is_some() {
                board.redraw.set(true);
                if let Some(more) = &more {
                    column.pager.end(more);
                }
                return;
            }
            column.load_shown.set(seq);
            let page = &result[if column.spec.starred() {
                "items"
            } else {
                "threads"
            }];
            let threads = page.as_array().cloned().unwrap_or_default();
            let shown = column.threads.borrow().clone();
            let next = str_of(&result, "next_cursor");
            let threads = match &more {
                Some(more) => {
                    let threads = super::more::joined(shown.clone(), threads);
                    let count = threads.len() - shown.len();
                    let partly = super::more::is_partial(&result);
                    column.pager.grew(more, next, count, partly);
                    threads
                }
                None => {
                    column.pager.reread(next);
                    threads
                }
            };
            // The folder's own count, where the column shows all of it.
            let counted = result["folder_unread"]
                .as_u64()
                .filter(|_| query.is_empty());
            let unread = counted.unwrap_or_else(|| {
                let unread = threads.iter().map(|t| t["unread_count"].as_u64());
                unread.map(Option::unwrap_or_default).sum()
            });
            column.count.set_label(&unread.to_string());
            column.count.set_visible(unread > 0);
            let kept = self.clone().fill_list(&column.list, &shown, &threads);
            // Emptied, a list lets go of what it says when empty.
            column
                .list
                .set_placeholder(Some(&nothing_here("No Messages")));
            *column.threads.borrow_mut() = threads;
            self.carry_cards(&column, kept);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_narrows_the_saved_one() {
        assert_eq!(narrowed(None, " bob "), "bob");
        assert_eq!(narrowed(Some("from:ann"), " "), "from:ann");
        assert_eq!(narrowed(Some("a OR b"), "bob"), "a OR b\nAND bob");
        assert_eq!(narrowed(Some("a"), "OR OR bob"), "a\nAND bob");
        assert_eq!(narrowed(Some("a"), "ORDER"), "a\nAND ORDER");
        assert_eq!(narrowed(Some("a"), "OR"), "a");
    }

    #[test]
    fn a_column_is_read_from_where_it_shows() {
        let (method, params) = reading(&ColumnSpec::everywhere("sent"), "", "unread", false);
        assert_eq!(method, "messages.unifiedRecent");
        assert_eq!(params["folder_role"], "sent");
        assert_eq!(params["filter"], "unread");
        let (method, params) = reading(&ColumnSpec::new("a", "Work"), "x", "", true);
        assert_eq!(method, "messages.recent");
        assert_eq!(params["folder"], "Work");
        assert_eq!(params["attachments"], true);
        let starred = ColumnSpec::everywhere("starred");
        assert_eq!(reading(&starred, "", "", false).0, "mail.starredItems");
    }
}
