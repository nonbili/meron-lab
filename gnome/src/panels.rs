//! The side panel on the right, as in Meron: Contacts, the calendar or Tasks,
//! shown and hidden with the buttons at the top right. And the full calendar,
//! opened from the strip's calendar button, which can go back to the panel.

use super::calendars::dot;
use super::{Window, label, scrolled, str_of};
use crate::task_editor::{self, Fields};
use crate::task_notice::{self, Notice};
use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// As wide as Meron's side panel.
pub const PANEL_WIDTH: f64 = 340.0;

/// How many days the calendar panel lists from the day picked, as in Meron.
const AGENDA_DAYS: i64 = 7;

/// Events a day cell of the full calendar shows before "+N more".
const CELL_EVENTS: usize = 3;

pub struct Panels {
    pub stack: gtk::Stack,
    contacts_search: gtk::SearchEntry,
    contacts_list: gtk::ListBox,
    contacts: RefCell<Vec<Value>>,
    pub mini: gtk::Calendar,
    /// What else the calendar's header offers, filled in by the window.
    calendar_actions: gtk::Box,
    /// The synced calendars, the ones hidden (once known), and the one the
    /// last new event went in.
    pub calendars: RefCell<Vec<Value>>,
    pub hidden: RefCell<Option<Vec<String>>>,
    pub last_calendar: RefCell<String>,
    agenda: gtk::Box,
    pub tasks_title: gtk::Label,
    /// The title opens the lists to choose from.
    pub tasks_switch: gtk::MenuButton,
    pub task_list_action: gio::SimpleAction,
    /// The list picked there, and the open tasks shown, in order.
    pub picked_list: RefCell<String>,
    pub open_tasks: RefCell<Vec<String>>,
    tasks_entry: gtk::Entry,
    tasks_list: gtk::ListBox,
    done_list: gtk::ListBox,
    done_expander: gtk::Expander,
    /// Task notices show over the panel, as in Meron, next to the task
    /// they are about rather than across the whole window.
    tasks_toasts: adw::ToastOverlay,
    /// The task open in its editor, if any, and that editor while shown,
    /// with the task it edits and its row.
    editing: RefCell<String>,
    editor: RefCell<Option<(String, gtk::ListBoxRow, task_editor::Editor)>>,
    /// Whether the list keeps only due days, not times (Google Tasks).
    date_only: Cell<bool>,
    /// Whether the server lets this device change the list (CalDAV).
    pub read_only: Cell<bool>,
    pub list_id: RefCell<String>,

    /// The full calendar: a month at a time.
    pub full: adw::ToolbarView,
    pub full_header: adw::HeaderBar,
    full_title: adw::WindowTitle,
    today: gtk::Button,
    previous: gtk::Button,
    next: gtk::Button,
    grid: gtk::Grid,
    pub full_actions: gtk::Box,
    /// The first day of the month the full calendar shows.
    pub month: Cell<NaiveDate>,
}

impl Panels {
    pub fn new() -> Panels {
        // Contacts: a search over everyone Meron knows, from address books
        // and from mail.
        let contacts_search = gtk::SearchEntry::builder()
            .placeholder_text("Search contacts")
            .build();
        contacts_search.add_css_class("panel-search");
        let contacts_list = gtk::ListBox::new();
        contacts_list.add_css_class("navigation-sidebar");
        let contacts_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        contacts_box.append(&contacts_search);
        contacts_box.append(&scrolled(&contacts_list));
        let new_contact = icon_button("list-add-symbolic", "New Contact");
        new_contact.set_action_name(Some("win.notice"));
        new_contact
            .set_action_target_value(Some(&"Editing contacts isn't available yet".to_variant()));
        let contacts = panel_page(
            "system-users-symbolic",
            &label("Contacts", &["heading"]),
            &[new_contact.upcast()],
            &contacts_box,
        );

        // The calendar: a small month to pick a day, and the week from that
        // day on. The full month grid is a button away.
        let mini = gtk::Calendar::new();
        mini.add_css_class("mini-calendar");
        let agenda = gtk::Box::new(gtk::Orientation::Vertical, 0);
        agenda.add_css_class("agenda");
        let calendar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        calendar_box.append(&mini);
        calendar_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        calendar_box.append(&scrolled(&agenda));
        let new_event = icon_button("list-add-symbolic", "New Event");
        new_event.set_action_name(Some("win.new-event"));
        let calendar_actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let expand = icon_button("view-fullscreen-symbolic", "Open Full Calendar");
        expand.set_action_name(Some("win.calendar-full"));
        let calendar = panel_page(
            "x-office-calendar-symbolic",
            &label("Calendar", &["heading"]),
            &[
                new_event.upcast(),
                calendar_actions.clone().upcast(),
                expand.upcast(),
            ],
            &calendar_box,
        );

        // Tasks: the default list, a field to add to it, and the done ones
        // folded away at the bottom.
        let tasks_entry = gtk::Entry::builder()
            .placeholder_text("Add a task")
            .primary_icon_name("list-add-symbolic")
            .build();
        tasks_entry.add_css_class("panel-search");
        let tasks_list = gtk::ListBox::new();
        tasks_list.add_css_class("task-list");
        tasks_list.set_selection_mode(gtk::SelectionMode::None);
        let done_list = gtk::ListBox::new();
        done_list.add_css_class("task-list");
        done_list.set_selection_mode(gtk::SelectionMode::None);
        // As in Meron, the done ones are pinned under the open ones rather
        // than following them, so a long list can't push them out of sight.
        // Opened, they scroll on their own, up to half the panel.
        let done_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&done_list)
            .build();
        let done_expander = gtk::Expander::builder()
            .label("Completed")
            .child(&done_scroll)
            .build();
        done_expander.add_css_class("task-done-section");
        let open_scroll = scrolled(&tasks_list);
        let tasks_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tasks_box.append(&tasks_entry);
        tasks_box.append(&open_scroll);
        tasks_box.append(&done_expander);
        let cap_done = {
            let (open_scroll, done_scroll, done_expander) = (
                open_scroll.downgrade(),
                done_scroll.downgrade(),
                done_expander.downgrade(),
            );
            move || {
                let (Some(open), Some(done), Some(section)) = (
                    open_scroll.upgrade(),
                    done_scroll.upgrade(),
                    done_expander.upgrade(),
                ) else {
                    return;
                };
                let half = (open.height() + section.height()) / 2;
                let title = section.height() - done.height();
                let cap = (half - title).max(0);
                if done.max_content_height() != cap {
                    done.set_max_content_height(cap);
                }
            }
        };
        // Sizes are only known after layout, so the cap follows in an idle.
        let later = move || {
            let cap_done = cap_done.clone();
            glib::idle_add_local_once(cap_done);
        };
        let on_resize = later.clone();
        open_scroll
            .vadjustment()
            .connect_page_size_notify(move |_| on_resize());
        done_expander.connect_expanded_notify(move |_| later());
        let list_menu = gio::Menu::new();
        list_menu.append(Some("Rename List…"), Some("win.task-list-rename"));
        list_menu.append(Some("Clear Completed"), Some("win.task-list-clear"));
        list_menu.append(Some("Delete List"), Some("win.task-list-delete"));
        let list_button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("List Actions")
            .menu_model(&list_menu)
            .build();
        list_button.add_css_class("flat");
        let tasks_toasts = adw::ToastOverlay::new();
        tasks_toasts.set_child(Some(&tasks_box));
        let tasks_title = label("Tasks", &["heading"]);
        let title_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        title_line.append(&tasks_title);
        title_line.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let tasks_switch = gtk::MenuButton::builder()
            .child(&title_line)
            .tooltip_text("Switch List")
            .css_classes(["flat"])
            .build();
        let tasks = panel_page(
            "checkbox-checked-symbolic",
            &tasks_switch,
            &[list_button.upcast()],
            &tasks_toasts,
        );

        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .width_request(PANEL_WIDTH as i32)
            .build();
        stack.add_named(&contacts, Some("contacts"));
        stack.add_named(&calendar, Some("calendar"));
        stack.add_named(&tasks, Some("tasks"));

        // The full calendar. Its header has the month and the way back to the
        // panel; the app's own buttons are added at its end by the window.
        let today = gtk::Button::with_label("Today");
        let previous = icon_button("go-previous-symbolic", "Previous Month");
        let next = icon_button("go-next-symbolic", "Next Month");
        let restore = icon_button("view-restore-symbolic", "Show in Side Panel");
        restore.set_action_name(Some("win.calendar-panel"));
        let add = icon_button("list-add-symbolic", "New Event");
        add.set_action_name(Some("win.new-event"));
        let full_title = adw::WindowTitle::new("", "");
        let full_header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .title_widget(&full_title)
            .build();
        full_header.pack_start(&today);
        full_header.pack_start(&previous);
        full_header.pack_start(&next);
        let weekdays = gtk::Box::builder().homogeneous(true).build();
        weekdays.add_css_class("month-weekdays");
        let monday = NaiveDate::from_ymd_opt(2024, 1, 1).expect("valid date");
        for offset in 0..7 {
            let name = label(
                &(monday + Duration::days(offset)).format("%a").to_string(),
                &["caption-heading", "dim-label"],
            );
            weekdays.append(&name);
        }
        let grid = gtk::Grid::builder()
            .row_homogeneous(true)
            .column_homogeneous(true)
            .vexpand(true)
            .build();
        grid.add_css_class("month-grid");
        let month_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        month_box.add_css_class("month");
        month_box.append(&weekdays);
        month_box.append(&grid);
        let full = adw::ToolbarView::new();
        full.add_top_bar(&full_header);
        full.set_content(Some(&month_box));
        // The window packs these after its own buttons, so they sit left of them.
        let full_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        full_actions.append(&add);
        full_actions.append(&restore);

        Panels {
            stack,
            contacts_search,
            contacts_list,
            contacts: RefCell::default(),
            mini,
            calendar_actions,
            calendars: RefCell::default(),
            hidden: RefCell::default(),
            last_calendar: RefCell::default(),
            agenda,
            tasks_title,
            tasks_switch,
            task_list_action: gio::SimpleAction::new_stateful(
                "task-list",
                Some(glib::VariantTy::STRING),
                &"".to_variant(),
            ),
            picked_list: RefCell::default(),
            open_tasks: RefCell::default(),
            tasks_entry,
            tasks_list,
            done_list,
            done_expander,
            tasks_toasts,
            editing: RefCell::default(),
            editor: RefCell::default(),
            date_only: Cell::new(false),
            read_only: Cell::new(false),
            list_id: RefCell::default(),
            full,
            full_header,
            full_title,
            today,
            previous,
            next,
            grid,
            full_actions,
            month: Cell::new(first_of_month(Local::now().date_naive())),
        }
    }
}

impl Window {
    pub fn wire_panels(self: &Rc<Self>) {
        let panels = &self.panels;
        let w = self.clone();
        panels
            .contacts_search
            .connect_search_changed(move |_| w.clone().load_contacts());
        let w = self.clone();
        panels.contacts_list.connect_row_activated(move |_, row| {
            let contact = w
                .panels
                .contacts
                .borrow()
                .get(row.index() as usize)
                .cloned();
            if let Some(contact) = contact {
                w.compose(crate::compose::Draft::to(&address_line(&contact)));
            }
        });

        panels.calendar_actions.append(&self.calendars_button());
        panels.full_actions.insert_child_after(
            &self.calendars_button(),
            panels.full_actions.first_child().as_ref(),
        );
        for signal in [
            "day-selected",
            "next-month",
            "prev-month",
            "next-year",
            "prev-year",
        ] {
            let w = self.clone();
            panels.mini.connect_local(signal, false, move |_| {
                w.clone().load_calendar_panel();
                None
            });
        }

        // Clicking outside an open task closes it, as Done does, as in Meron.
        // It closes as the click ends, before what was clicked takes it, so
        // the redraw that follows cannot take away a row being clicked. A
        // plain event controller sees every click, even one a button takes.
        let outside = gtk::EventControllerLegacy::new();
        outside.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pending: RefCell<Option<Rc<dyn Fn()>>> = RefCell::default();
        outside.connect_event({
            let w = self.clone();
            move |_, event| {
                match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                        let editor = w.panels.editor.borrow();
                        let finish = editor.as_ref().and_then(|(_, row, editor)| {
                            let (x, y) = event.position()?;
                            let (left, top) = w.window.surface_transform();
                            let inside = editor.picker.is_visible()
                                || w.window
                                    .pick(x - left, y - top, gtk::PickFlags::DEFAULT)
                                    .is_some_and(|picked| {
                                        picked == *row || picked.is_ancestor(row)
                                    });
                            (!inside).then(|| editor.finish.clone())
                        });
                        *pending.borrow_mut() = finish;
                    }
                    gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd => {
                        let finish = pending.borrow_mut().take();
                        if let Some(finish) = finish {
                            finish();
                        }
                    }
                    gdk::EventType::TouchCancel => {
                        pending.borrow_mut().take();
                    }
                    _ => {}
                }
                glib::Propagation::Proceed
            }
        });
        self.window.add_controller(outside);
        let w = self.clone();
        panels.tasks_entry.connect_activate(move |entry| {
            let title = entry.text().trim().to_string();
            if title.is_empty() {
                return;
            }
            entry.set_text("");
            let w = w.clone();
            glib::spawn_future_local(async move {
                let list_id = w.panels.list_id.borrow().clone();
                // Once added, the core's "tasks.changed" redraws the list.
                if let Err(err) = w
                    .core
                    .call(
                        "tasks.create",
                        json!({ "list_id": list_id, "title": title }),
                    )
                    .await
                {
                    w.task_error(&err);
                }
            });
        });

        let w = self.clone();
        panels.today.connect_clicked(move |_| {
            w.clone()
                .show_month(first_of_month(Local::now().date_naive()))
        });
        let w = self.clone();
        panels.previous.connect_clicked(move |_| {
            let month = w.panels.month.get();
            w.clone()
                .show_month(first_of_month(month - Duration::days(1)));
        });
        let w = self.clone();
        panels.next.connect_clicked(move |_| {
            let month = w.panels.month.get();
            w.clone()
                .show_month(first_of_month(month + Duration::days(31)));
        });
    }

    /// Show `name` in the side panel ("contacts", "calendar" or "tasks"), or
    /// close it with "".
    pub fn set_panel(self: &Rc<Self>, name: &str) {
        self.panel_action.set_state(&name.to_variant());
        if name.is_empty() {
            self.side.set_show_sidebar(false);
            return;
        }
        // The calendar is either full or in the panel, not both.
        if name == "calendar" && self.on_calendar() {
            self.leave_full_calendar();
        }
        self.panels.stack.set_visible_child_name(name);
        self.side.set_show_sidebar(true);
        match name {
            "contacts" => self.clone().load_contacts(),
            "calendar" => self.clone().load_calendar_panel(),
            _ => self.clone().load_tasks(),
        }
    }

    /// Tasks changed, here or elsewhere: the side panel shows them anew
    /// when it shows them at all.
    pub fn tasks_changed(self: &Rc<Self>) {
        if self.panel() == "tasks" {
            self.clone().load_tasks();
        }
    }

    /// Opens the contacts at the side, showing `address`.
    pub fn show_contact(self: &Rc<Self>, address: &str) {
        self.panels.contacts_search.set_text(address);
        self.set_panel("contacts");
    }

    /// Searches the mail for messages with `address`, where the list or
    /// the board is shown.
    pub fn messages_with(&self, address: &str) {
        let search = if self.on_board() {
            &self.board.search
        } else {
            &self.search
        };
        search.set_text(address);
    }

    pub fn panel(&self) -> String {
        self.panel_action
            .state()
            .and_then(|state| state.get::<String>())
            .unwrap_or_default()
    }

    pub fn on_calendar(&self) -> bool {
        self.views.visible_child_name().as_deref() == Some("calendar")
    }

    /// The calendar in full, in place of mail or the board.
    pub fn open_full_calendar(self: &Rc<Self>) {
        if self.panel() == "calendar" {
            self.set_panel("");
        }
        if self.on_calendar() {
            return;
        }
        *self.before_calendar.borrow_mut() = self
            .views
            .visible_child_name()
            .map(|name| name.to_string())
            .unwrap_or("mail".into());
        // It opens on the month the panel was showing.
        self.panels
            .month
            .set(first_of_month(date_of(&self.panels.mini.date())));
        self.views.set_visible_child_name("calendar");
        self.clone().load_full_calendar();
    }

    pub fn leave_full_calendar(&self) {
        let before = self.before_calendar.borrow().clone();
        self.views.set_visible_child_name(&before);
    }

    fn load_contacts(self: Rc<Self>) {
        let query = self.panels.contacts_search.text().to_string();
        glib::spawn_future_local(async move {
            let result = self
                .core
                .call(
                    "mail.suggestContacts",
                    json!({ "query": query, "limit": 100, "directory": true }),
                )
                .await;
            if self.panels.contacts_search.text() != query {
                return;
            }
            let contacts = match result {
                Ok(result) => result["contacts"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    self.toasts.add_toast(adw::Toast::new(&err));
                    return;
                }
            };
            let list = &self.panels.contacts_list;
            list.remove_all();
            for contact in &contacts {
                let addr = str_of(contact, "addr");
                let name = str_of(contact, "name");
                let shown = if name.is_empty() { addr.clone() } else { name };
                let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
                text.set_valign(gtk::Align::Center);
                text.append(&label(&shown, &[]));
                text.append(&label(&addr, &["caption", "dim-label"]));
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row_box.append(&adw::Avatar::new(32, Some(&shown), true));
                row_box.append(&text);
                let row = gtk::ListBoxRow::builder()
                    .child(&row_box)
                    .tooltip_text(format!("Write to {shown}"))
                    .build();
                list.append(&row);
            }
            if contacts.is_empty() {
                let none = label(
                    if query.is_empty() {
                        "No contacts yet"
                    } else {
                        "No matches"
                    },
                    &["dim-label"],
                );
                none.set_xalign(0.5);
                none.set_margin_top(24);
                list.append(
                    &gtk::ListBoxRow::builder()
                        .child(&none)
                        .activatable(false)
                        .selectable(false)
                        .build(),
                );
            }
            *self.panels.contacts.borrow_mut() = contacts;
        });
    }

    /// Everything on the calendar from `from` up to `to`, tasks due included.
    async fn calendar_items(&self, from: NaiveDate, to: NaiveDate) -> Vec<Value> {
        self.read_calendars().await;
        let params = json!({
            "from": midnight(from),
            "to": midnight(to),
            "include_tasks": true,
            "hidden_calendars": self.hidden_calendars(),
        });
        match self.core.call("calendar.events", params).await {
            Ok(result) => result["events"].as_array().cloned().unwrap_or_default(),
            Err(err) => {
                self.toasts.add_toast(adw::Toast::new(&err));
                Vec::new()
            }
        }
    }

    pub fn load_calendar_panel(self: Rc<Self>) {
        let picked = date_of(&self.panels.mini.date());
        let month = first_of_month(picked);
        glib::spawn_future_local(async move {
            let from = month.min(picked);
            let to = (month + Duration::days(42)).max(picked + Duration::days(AGENDA_DAYS));
            let items = self.calendar_items(from, to).await;
            if date_of(&self.panels.mini.date()) != picked {
                return;
            }
            // Days with something on get a mark in the small month.
            let mini = &self.panels.mini;
            mini.clear_marks();
            let mut day = month;
            while day.month() == month.month() {
                if items.iter().any(|item| on_day(item, day)) {
                    mini.mark_day(day.day());
                }
                day += Duration::days(1);
            }

            // The day picked always shows, if only to say it is free; later
            // days only when something is on.
            let agenda = &self.panels.agenda;
            while let Some(child) = agenda.first_child() {
                agenda.remove(&child);
            }
            let today = Local::now().date_naive();
            for offset in 0..AGENDA_DAYS {
                let day = picked + Duration::days(offset);
                let on: Vec<&Value> = items.iter().filter(|item| on_day(item, day)).collect();
                if offset > 0 && on.is_empty() {
                    continue;
                }
                let name = day.format("%A, %-d %b").to_string();
                let heading = label(
                    &if day == today {
                        format!("Today · {name}")
                    } else {
                        name
                    },
                    &[
                        "caption-heading",
                        if day == today { "accent" } else { "dim-label" },
                    ],
                );
                heading.add_css_class("agenda-day");
                agenda.append(&heading);
                if on.is_empty() {
                    let free = label("Nothing scheduled", &["caption", "dim-label"]);
                    free.add_css_class("agenda-row");
                    agenda.append(&free);
                }
                for item in on {
                    let row = gtk::Button::builder()
                        .child(&agenda_row(item, day, self.color_of(item)))
                        .css_classes(["flat", "agenda-row"])
                        .build();
                    let (w, item) = (self.clone(), item.clone());
                    row.connect_clicked(move |_| w.open_calendar_item(&item));
                    agenda.append(&row);
                }
            }
        });
    }

    fn show_month(self: Rc<Self>, month: NaiveDate) {
        self.panels.month.set(month);
        self.load_full_calendar();
    }

    pub fn load_full_calendar(self: Rc<Self>) {
        let month = self.panels.month.get();
        let title = month.format("%B %Y").to_string();
        self.panels.full_title.set_title(&title);
        let first = month - Duration::days(month.weekday().num_days_from_monday() as i64);
        glib::spawn_future_local(async move {
            let items = self.calendar_items(first, first + Duration::days(42)).await;
            if self.panels.month.get() != month {
                return;
            }
            let grid = &self.panels.grid;
            while let Some(child) = grid.first_child() {
                grid.remove(&child);
            }
            let today = Local::now().date_naive();
            for index in 0..42 {
                let day = first + Duration::days(index);
                let cell = gtk::Box::new(gtk::Orientation::Vertical, 3);
                cell.add_css_class("month-cell");
                if day.month() != month.month() {
                    cell.add_css_class("month-other");
                }
                let number = gtk::Label::new(Some(&day.day().to_string()));
                number.add_css_class("month-day");
                number.set_halign(gtk::Align::Start);
                if day == today {
                    number.add_css_class("today");
                }
                cell.append(&number);
                let on: Vec<&Value> = items.iter().filter(|item| on_day(item, day)).collect();
                for item in on.iter().take(CELL_EVENTS) {
                    let time = if item["all_day"].as_bool().unwrap_or(false) {
                        String::new()
                    } else {
                        format!("{} ", clock(item["start"].as_i64().unwrap_or(0)))
                    };
                    let title = str_of(item, "title");
                    let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                    if let Some(dot) = self.color_of(item).and_then(|color| dot(&color)) {
                        line.append(&dot);
                    }
                    line.append(&label(&format!("{time}{title}"), &[]));
                    let chip = gtk::Button::builder()
                        .child(&line)
                        .css_classes(["flat", "event-chip"])
                        .build();
                    let (w, opened) = (self.clone(), (*item).clone());
                    chip.connect_clicked(move |_| w.open_calendar_item(&opened));
                    if item["source"].as_str() == Some("task") {
                        chip.add_css_class("task-chip");
                    }
                    chip.set_tooltip_text(Some(&title));
                    cell.append(&chip);
                }
                if on.len() > CELL_EVENTS {
                    // The rest are in the day's list, in the side panel.
                    let more = gtk::Button::builder()
                        .child(&label(
                            &format!("+{} more", on.len() - CELL_EVENTS),
                            &["caption", "dim-label"],
                        ))
                        .css_classes(["flat", "event-chip", "more-chip"])
                        .build();
                    let w = self.clone();
                    more.connect_clicked(move |_| w.show_day(day));
                    cell.append(&more);
                }
                // A click on the day itself starts an event there. The
                // events on it take their own clicks.
                let click = gtk::GestureClick::new();
                let w = self.clone();
                click.connect_released(move |_, _, _, _| w.new_event(Some(day)));
                cell.add_controller(click);
                grid.attach(&cell, (index % 7) as i32, (index / 7) as i32, 1, 1);
            }
        });
    }

    /// Lists a day's events in the side panel.
    fn show_day(self: &Rc<Self>, day: NaiveDate) {
        if let Ok(date) =
            glib::DateTime::from_local(day.year(), day.month() as i32, day.day() as i32, 0, 0, 0.0)
        {
            self.panels.mini.select_day(&date);
        }
        self.set_panel("calendar");
    }

    /// Shows a task in its list, opened to edit.
    pub fn show_task(self: &Rc<Self>, list: &str, task: &str) {
        self.panels.picked_list.replace(list.to_string());
        self.panels.editing.replace(task.to_string());
        self.set_panel("tasks");
    }

    pub fn load_tasks(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            let lists = match self.core.call("tasks.lists", json!({})).await {
                Ok(lists) => lists,
                Err(err) => {
                    self.task_error(&err);
                    return;
                }
            };
            let list_id = crate::task_lists::shown_list(&lists, &self.panels.picked_list.borrow());
            let list = lists["lists"]
                .as_array()
                .and_then(|lists| lists.iter().find(|list| str_of(list, "id") == list_id));
            let title = list
                .map(|list| str_of(list, "title"))
                .unwrap_or("Tasks".into());
            self.panels
                .date_only
                .set(list.is_some_and(|list| str_of(list, "provider") == "google"));
            self.panels
                .read_only
                .set(list.is_some_and(|list| list["read_only"].as_bool().unwrap_or(false)));
            self.panels.tasks_title.set_label(&title);
            *self.panels.list_id.borrow_mut() = list_id.clone();
            let params = json!({ "list_id": list_id, "include_completed": true });
            let tasks = match self.core.call("tasks.items", params).await {
                Ok(result) => result["tasks"].as_array().cloned().unwrap_or_default(),
                Err(err) => {
                    self.task_error(&err);
                    return;
                }
            };
            // A task gone from the list, or a list that can't be changed,
            // takes its editor with it.
            let editing = self.panels.editing.borrow().clone();
            if self.panels.read_only.get()
                || !tasks.iter().any(|task| str_of(task, "id") == editing)
            {
                self.panels.editing.borrow_mut().clear();
            }
            // The open editor moves to the task's new row, keeping what was
            // typed and where, rather than being made anew from the core's
            // copy of the task.
            let mut previous = self
                .panels
                .editor
                .borrow_mut()
                .take()
                .filter(|(task_id, _, _)| *task_id == *self.panels.editing.borrow())
                .map(|(_, _, editor)| editor);
            if let Some(editor) = &previous {
                editor.moving.set(true);
            }
            let focus = previous.as_ref().and_then(|editor| {
                gtk::prelude::GtkWindowExt::focus(&self.window)
                    .filter(|focus| focus.is_ancestor(&editor.widget))
            });
            self.panels.tasks_list.remove_all();
            self.panels.done_list.remove_all();
            let mut done = 0;
            let mut open = Vec::new();
            for task in &tasks {
                let finished = task["done"].as_bool().unwrap_or(false);
                let row = self.clone().task_row(task, &mut previous);
                if finished {
                    done += 1;
                    self.panels.done_list.append(&row);
                } else {
                    open.push(str_of(task, "id"));
                    if !self.panels.read_only.get() {
                        self.sortable_task(&row, &str_of(task, "id"));
                    }
                    self.panels.tasks_list.append(&row);
                }
            }
            self.panels.open_tasks.replace(open);
            self.show_task_lists(
                lists["lists"].as_array().map_or(&[], Vec::as_slice),
                &list_id,
                done > 0,
            );
            self.panels
                .done_expander
                .set_label(Some(&format!("Completed ({done})")));
            self.panels.done_expander.set_visible(done > 0);
            if let Some((_, _, editor)) = self.panels.editor.borrow().as_ref() {
                editor.moving.set(false);
            }
            if let Some(focus) = focus {
                match focus.downcast::<gtk::Text>() {
                    Ok(text) => {
                        text.grab_focus_without_selecting();
                    }
                    Err(focus) => {
                        focus.grab_focus();
                    }
                }
            }
        });
    }

    /// Says a task call failed: over My Tasks while it is shown, else over
    /// the window, so a save that failed after leaving it is not missed.
    pub fn task_error(&self, err: &str) {
        let toasts = if self.side.shows_sidebar() && self.panel() == "tasks" {
            &self.panels.tasks_toasts
        } else {
            &self.toasts
        };
        toasts.add_toast(adw::Toast::new(err));
    }

    /// Shows a notice over My Tasks, with an Undo when the change can be
    /// taken back. Undone, the core's "tasks.changed" redraws the list.
    pub fn notify(self: &Rc<Self>, notice: Notice) {
        let toast = adw::Toast::new(notice.text);
        if let Some((method, params)) = notice.undo {
            toast.set_button_label(Some("Undo"));
            let w = self.clone();
            toast.connect_button_clicked(move |_| {
                let w = w.clone();
                let params = params.clone();
                glib::spawn_future_local(async move {
                    if let Err(err) = w.core.call(method, params).await {
                        w.task_error(&err);
                    }
                });
            });
        }
        self.panels.tasks_toasts.add_toast(toast);
    }

    /// A closed task's title, then, as in Meron, its details and when it is
    /// due, if it has them.
    fn task_summary(&self, task: &Value, done: bool) -> gtk::Box {
        let title = label(&str_of(task, "title"), &[]);
        title.set_wrap(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_valign(gtk::Align::Center);
        text.set_hexpand(true);
        text.append(&title);
        let notes = str_of(task, "notes");
        if !notes.is_empty() {
            let notes = label(&notes, &["caption", "dim-label"]);
            notes.set_wrap(true);
            notes.set_lines(4);
            notes.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text.append(&notes);
        }
        let due = task["due_at"].as_i64().unwrap_or(0);
        if let Some(day) = task_editor::due_day(due).filter(|_| !done) {
            let today = Local::now().date_naive();
            let has_time = task["due_has_time"].as_bool().unwrap_or(false);
            // Overdue shows red, as in Meron: a time once it has passed, a
            // day once it is over.
            let overdue = if has_time {
                due < Local::now().timestamp()
            } else {
                day < today
            };
            let (mut text_due, class) = match day {
                day if overdue => (day.format("%a, %-d %b").to_string(), "error"),
                day if day == today => ("Today".to_string(), "accent"),
                day if day == today + Duration::days(1) => ("Tomorrow".to_string(), "dim-label"),
                day => (day.format("%a, %-d %b").to_string(), "dim-label"),
            };
            if let Some(time) = task_editor::due_time(due, has_time) {
                text_due.push_str(&time.format(", %H:%M").to_string());
            }
            text.append(&label(&text_due, &["caption", class]));
        }
        text
    }

    /// Opens a task in its editor, closing any other one first, which saves
    /// it and redraws the list once, with this task open.
    fn edit_task(self: &Rc<Self>, task_id: &str) {
        let open = self
            .panels
            .editor
            .borrow()
            .as_ref()
            .map(|(_, _, editor)| editor.finish.clone());
        *self.panels.editing.borrow_mut() = task_id.to_string();
        match open {
            Some(finish) => finish(),
            None => self.clone().load_tasks(),
        }
    }

    /// The editor for `task`, saving through the core; closed, the list
    /// shows the task as before.
    fn task_editor(self: Rc<Self>, task: &Value) -> task_editor::Editor {
        let task_id = str_of(task, "id");
        let fields = Fields {
            title: str_of(task, "title"),
            notes: str_of(task, "notes"),
            due_at: task["due_at"].as_i64().unwrap_or(0),
            due_has_time: task["due_has_time"].as_bool().unwrap_or(false),
        };
        let save = {
            let w = self.clone();
            move |fields: Fields| {
                let w = w.clone();
                let params = json!({
                    "task_id": task_id,
                    "title": fields.title,
                    "notes": fields.notes,
                    "due_at": fields.due_at,
                    "due_has_time": fields.due_has_time,
                });
                // Saved, the core's "tasks.changed" redraws the list.
                glib::spawn_future_local(async move {
                    if let Err(err) = w.core.call("tasks.update", params).await {
                        w.task_error(&err);
                    }
                });
            }
        };
        let close = {
            let (w, task_id) = (self.clone(), str_of(task, "id"));
            move || {
                // Unless another task is opening in its place.
                let mut editing = w.panels.editing.borrow_mut();
                if *editing == task_id {
                    editing.clear();
                }
                drop(editing);
                w.clone().load_tasks();
            }
        };
        task_editor::editor(
            fields,
            self.panels.date_only.get(),
            Rc::new(save),
            Rc::new(close),
        )
    }

    /// A task: a box to tick, its title, and when it is due. The task open
    /// for editing takes `previous`, its editor before the redraw, if any.
    fn task_row(
        self: Rc<Self>,
        task: &Value,
        previous: &mut Option<task_editor::Editor>,
    ) -> gtk::ListBoxRow {
        let read_only = self.panels.read_only.get();
        let done = task["done"].as_bool().unwrap_or(false);
        let check = gtk::CheckButton::builder()
            .active(done)
            .valign(gtk::Align::Center)
            .build();
        check.add_css_class("selection-mode");
        check.set_sensitive(!read_only);
        let task_id = str_of(task, "id");
        let editing = *self.panels.editing.borrow() == task_id;
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row_box.append(&check);
        let editor = editing.then(|| {
            check.set_valign(gtk::Align::Start);
            check.set_margin_top(6);
            let editor = match previous.take() {
                Some(editor) => {
                    if let Some(parent) = editor.widget.parent().and_downcast::<gtk::Box>() {
                        parent.remove(&editor.widget);
                    }
                    editor
                }
                None => self.clone().task_editor(task),
            };
            row_box.append(&editor.widget);
            editor
        });
        if editor.is_none() && read_only {
            row_box.append(&self.task_summary(task, done));
        } else if editor.is_none() {
            let text = self.task_summary(task, done);
            // As in Meron, clicking a task opens it for editing.
            let open = gtk::GestureClick::new();
            open.connect_released({
                let (w, task_id) = (self.clone(), task_id.clone());
                move |gesture, _, _, _| {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    w.edit_task(&task_id);
                }
            });
            text.add_controller(open);
            row_box.append(&text);
        }
        // As in Meron, delete shows while pointing at the task and floats over
        // the end of its title rather than taking a column of its own.
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete Task")
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .build();
        delete.add_css_class("circular");
        delete.add_css_class("task-delete");
        delete.set_visible(!read_only);
        // Hidden, it takes no clicks: a tap on a touchscreen, which shows no
        // pointer first, opens the task, whose editor shows delete.
        delete.set_can_target(editor.is_some());
        let overlay = gtk::Overlay::builder().child(&row_box).build();
        overlay.add_overlay(&delete);
        if editor.is_none() {
            let pointing = gtk::EventControllerMotion::new();
            pointing.connect_enter({
                let delete = delete.clone();
                move |pointing, _, _| {
                    let touch = pointing
                        .current_event_device()
                        .is_some_and(|device| device.source() == gdk::InputSource::Touchscreen);
                    delete.set_can_target(!touch);
                }
            });
            pointing.connect_leave({
                let delete = delete.clone();
                move |_| delete.set_can_target(false)
            });
            overlay.add_controller(pointing);
        }
        let row = gtk::ListBoxRow::builder()
            .child(&overlay)
            .activatable(false)
            .build();
        if done {
            row.add_css_class("task-done");
        }
        if let Some(editor) = editor {
            row.add_css_class("editing");
            *self.panels.editor.borrow_mut() = Some((task_id.clone(), row.clone(), editor));
        }
        delete.connect_clicked({
            let w = self.clone();
            let params = json!({ "task_id": task_id });
            move |_| {
                let w = w.clone();
                let params = params.clone();
                // Deleted, the core's "tasks.changed" redraws the list.
                glib::spawn_future_local(async move {
                    match w.core.call("tasks.delete", params).await {
                        Ok(answer) => w.notify(task_notice::after_delete(&answer)),
                        Err(err) => w.task_error(&err),
                    }
                });
            }
        });
        check.connect_toggled(move |check| {
            let w = self.clone();
            let done = check.is_active();
            // Ticked, the task closes, saving what was typed, rather than
            // staying open under Completed.
            let open = w
                .panels
                .editor
                .borrow()
                .as_ref()
                .filter(|(editing, _, _)| done && *editing == task_id)
                .map(|(_, _, editor)| editor.finish.clone());
            if let Some(finish) = open {
                finish();
            }
            let task_id = task_id.clone();
            let params = json!({ "task_id": task_id, "done": done });
            glib::spawn_future_local(async move {
                // Done, the core's "tasks.changed" redraws the list; not
                // done, the redraw puts the box back as it was.
                match w.core.call("tasks.setDone", params).await {
                    Ok(_) => {
                        if let Some(notice) = task_notice::after_tick(&task_id, done) {
                            w.notify(notice);
                        }
                    }
                    Err(err) => {
                        w.task_error(&err);
                        w.load_tasks();
                    }
                }
            });
        });
        row
    }
}

/// One of the side panel's pages: its icon and name, buttons at the end of
/// its header, and what it shows. Its header carries the window buttons while
/// it is open beside the rest.
fn panel_page(
    icon: &str,
    title: &impl IsA<gtk::Widget>,
    end: &[gtk::Widget],
    content: &impl IsA<gtk::Widget>,
) -> adw::ToolbarView {
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class("accent");
    let start = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    start.add_css_class("panel-title");
    start.append(&image);
    start.append(title);
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_title(false)
        .build();
    header.pack_start(&start);
    for widget in end.iter().rev() {
        header.pack_end(widget);
    }
    let page = adw::ToolbarView::new();
    page.add_css_class("side-panel");
    page.add_top_bar(&header);
    page.set_content(Some(content));
    page
}

/// An event under a day of the agenda: when, what and where.
fn agenda_row(item: &Value, day: NaiveDate, color: Option<String>) -> gtk::Box {
    let start = item["start"].as_i64().unwrap_or(0);
    let end = item["end"].as_i64().unwrap_or(0);
    let task = item["source"].as_str() == Some("task");
    let when = if item["all_day"].as_bool().unwrap_or(false) {
        "All day".to_string()
    } else if task || end <= start {
        clock(start)
    } else {
        let edge = |at: i64| {
            let date = Local
                .timestamp_opt(at, 0)
                .single()
                .map(|when| when.date_naive());
            if date == Some(day) {
                clock(at)
            } else {
                format!("{} {}", short_day(at), clock(at))
            }
        };
        format!("{} – {}", edge(start), edge(end))
    };
    let time = label(&when, &["caption", "dim-label", "numeric"]);
    time.set_width_chars(13);
    time.set_valign(gtk::Align::Start);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let title = label(&str_of(item, "title"), &[]);
    if task {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&gtk::Image::from_icon_name("checkbox-symbolic"));
        line.append(&title);
        text.append(&line);
    } else if let Some(dot) = color.and_then(|color| dot(&color)) {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&dot);
        line.append(&title);
        text.append(&line);
    } else {
        text.append(&title);
    }
    let location = str_of(item, "location");
    if !location.is_empty() {
        text.append(&label(&location, &["caption", "dim-label"]));
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&time);
    row.append(&text);
    row
}

/// A main-menu or list-menu item that only says what the app leaves out so far.
pub fn notice_item(text: &str, notice: &str) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(text), None);
    item.set_action_and_target_value(Some("win.notice"), Some(&notice.to_variant()));
    item
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button
}

/// "Name <addr>" for the To field.
fn address_line(contact: &Value) -> String {
    crate::compose::named_address(&str_of(contact, "name"), &str_of(contact, "addr"))
}

/// Whether a calendar item falls on `day`, in whole or in part.
/// All-day items carry calendar dates, as midnight UTC, as in Meron.
fn on_day(item: &Value, day: NaiveDate) -> bool {
    let start = item["start"].as_i64().unwrap_or(0);
    let end = item["end"].as_i64().unwrap_or(0);
    if item["all_day"].as_bool().unwrap_or(false) {
        let date = day
            .and_hms_opt(0, 0, 0)
            .expect("midnight exists")
            .and_utc()
            .timestamp();
        return start <= date && date < end.max(start + 86_400);
    }
    start < midnight(day + Duration::days(1)) && end.max(start + 1) > midnight(day)
}

fn midnight(day: NaiveDate) -> i64 {
    let naive = day.and_hms_opt(0, 0, 0).expect("midnight exists");
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|when| when.timestamp())
        .unwrap_or(0)
}

pub fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).expect("every month has a first")
}

pub fn date_of(date: &glib::DateTime) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month() as u32, date.day_of_month() as u32)
        .unwrap_or_else(|| Local::now().date_naive())
}

fn clock(unix: i64) -> String {
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| when.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn short_day(unix: i64) -> String {
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| when.format("%-d %b").to_string())
        .unwrap_or_default()
}
