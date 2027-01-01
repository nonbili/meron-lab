//! The side panel on the right, as in Meron: Contacts, the calendar or Tasks,
//! shown and hidden with the buttons at the top right. And the full calendar,
//! opened from the strip's calendar button, which can go back to the panel.

use super::calendars::dot;
use super::contacts::Book;
use super::i18n::{date, t};
use super::menus::{self, Item};
use super::{Target, Window, label, scrolled, str_of};
use crate::here::SIDE_PANEL;
use crate::task_editor::{self, Fields};
use crate::task_notice::{self, Notice};
use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Put the names of a week's days in `names`, from the first.
pub fn name_weekdays(names: &gtk::Box) {
    while let Some(name) = names.first_child() {
        names.remove(&name);
    }
    let first = super::region::week_start(Local::now().date_naive());
    for offset in 0..7 {
        let name = date(first + Duration::days(offset), "%a");
        names.append(&label(&name, &["caption-heading", "dim-label"]));
    }
}

/// As wide as Meron's side panel.
pub const PANEL_WIDTH: f64 = 340.0;

/// As wide as the small month beside the full calendar needs.
const FULL_SIDE_WIDTH: i32 = 240;

/// How many days the calendar panel lists from the day picked, as in Meron.
const AGENDA_DAYS: i64 = 7;

pub struct Panels {
    pub stack: gtk::Stack,
    /// Whether the panel left open at the last launch was brought back.
    restored: Cell<bool>,
    pub contacts_search: gtk::SearchEntry,
    pub contacts_list: gtk::ListBox,
    /// The list, or in its place the contact picked there.
    pub contacts_views: gtk::Stack,
    pub contact_place: adw::Bin,
    pub contacts: RefCell<Vec<Value>>,
    /// The address books to list, and the one listed; empty for everyone.
    pub contacts_books: gtk::DropDown,
    pub contacts_books_quiet: Cell<bool>,
    pub contact_books: RefCell<Vec<Book>>,
    pub contacts_book: RefCell<String>,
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
    /// Changed tasks on their way to the core, and a count of those that
    /// didn't get there.
    pub saving_tasks: Cell<u32>,
    pub unsaved_tasks: Cell<u32>,
    /// The private note of the contact shown: its key, and what is typed.
    pub note: RefCell<Option<(String, super::contacts::Typed)>>,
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
    /// Every list, in order.
    pub list_ids: RefCell<Vec<String>>,

    /// The full calendar: a month at a time.
    pub full: adw::ToolbarView,
    full_header: gtk::Box,
    pub full_title: gtk::Label,
    today: gtk::Button,
    pub previous: gtk::Button,
    pub next: gtk::Button,
    /// Whether it shows a week instead, the button for which, and that week.
    pub in_week: Cell<bool>,
    pub view: adw::ToggleGroup,
    pub week: super::week::Week,
    /// The names of the days above the month.
    pub weekdays: gtk::Box,
    pub month_box: gtk::Box,
    pub month_scroller: gtk::ScrolledWindow,
    /// The month's six weeks, one below the other.
    pub weeks: gtk::Box,
    pub full_actions: gtk::Box,
    /// The way back to the panel.
    restore: gtk::Button,
    /// Below the calendar in a narrow window: what moves through it.
    foot: gtk::CenterBox,
    /// To the month before or after, and what names the button for an event.
    turning: gtk::Box,
    add_label: adw::ButtonContent,
    /// Beside the month where there is room: a small month, whose day picked
    /// tells which month is shown, and the calendars to show.
    pub full_side: gtk::Box,
    pub full_mini: gtk::Calendar,
    /// Whether the day picked in each small month was today when picked, and
    /// so moves on with it.
    pub mini_today: Cell<bool>,
    pub full_today: Cell<bool>,
    pub full_calendars: gtk::Box,
    /// The boxes to tick there by calendar, and the calendars they are for.
    pub calendar_checks: RefCell<Vec<(String, gtk::CheckButton)>>,
    pub calendars_listed: RefCell<Option<Vec<Value>>>,
    /// What takes the focus in it.
    pub chips: RefCell<Vec<super::month::Chip>>,
    /// The event, and the day, the focus returns to once it is laid out.
    pub returning: RefCell<Option<(Value, NaiveDate)>>,
    /// The event being dragged, whether the calendar changed meanwhile, and
    /// whether one dropped is being saved.
    pub carried: RefCell<Option<super::reschedule::Carried>>,
    pub redraw: Cell<bool>,
    pub saving_move: Cell<bool>,
    /// The calendars' colours, as style classes.
    pub colors: gtk::CssProvider,
}

impl Panels {
    /// `contacts_kept` is whether contacts can be added.
    pub fn new(contacts_kept: bool) -> Panels {
        // Contacts: a search over everyone Meron knows, from address books
        // and from mail.
        let contacts_search = gtk::SearchEntry::builder()
            .placeholder_text(t("contacts.search"))
            .build();
        contacts_search.add_css_class("panel-search");
        let contacts_list = gtk::ListBox::new();
        contacts_list.add_css_class("navigation-sidebar");
        contacts_list.add_css_class("contacts-list");
        let contacts_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        contacts_box.append(&contacts_search);
        let contacts_books = gtk::DropDown::builder()
            .model(&gtk::StringList::new(&[t("contacts.allContacts")]))
            .tooltip_text(t("contacts.addressBooks"))
            .factory(&super::contacts::short_names())
            .css_classes(["panel-choice"])
            .build();
        contacts_box.append(&contacts_books);
        contacts_box.append(&scrolled(&contacts_list));
        let contact_place = adw::Bin::new();
        let contacts_views = gtk::Stack::new();
        contacts_views.add_named(&contacts_box, Some("list"));
        contacts_views.add_named(&contact_place, Some("contact"));
        let new_contact = icon_button("list-add-symbolic", t("contacts.newContact"));
        new_contact.set_visible(contacts_kept);
        new_contact.set_action_name(Some("win.new-contact"));
        let manage = icon_button("emblem-system-symbolic", t("contacts.addressBooks"));
        manage.set_action_name(Some("win.address-books"));
        let contacts = panel_page(
            "system-users-symbolic",
            &label(t("contacts.title"), &["heading"]),
            &[new_contact.upcast(), manage.upcast()],
            &contacts_views,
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
        let new_event = icon_button("list-add-symbolic", t("calendar.newEvent"));
        new_event.set_action_name(Some("win.new-event"));
        let calendar_actions = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let expand = icon_button("view-fullscreen-symbolic", t("calendar.openFullCalendar"));
        expand.set_action_name(Some("win.calendar-full"));
        let calendar = panel_page(
            "x-office-calendar-symbolic",
            &label(t("calendar.title"), &["heading"]),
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
            .placeholder_text(t("tasks.addTask"))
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
            .label(t("tasks.completed"))
            .child(&done_scroll)
            .build();
        done_expander.add_css_class("task-done-section");
        let open_scroll = scrolled(&tasks_list);
        // A list longer than its room would have each task as short as it can
        // be, with a few lines for the notes of the one open for editing.
        for scroll in [&open_scroll, &done_scroll] {
            if let Some(view) = scroll.child().and_downcast::<gtk::Viewport>() {
                view.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
            }
        }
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
        let list_button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(t("common.more"))
            .build();
        menus::made_as_it_opens(&list_button, |window| {
            let item = |icon, text, action| Item::act(window, icon, text, action, None);
            vec![vec![
                item(
                    "document-edit-symbolic",
                    t("tasks.renameList"),
                    "win.task-list-rename",
                ),
                item("go-up-symbolic", t("rules.moveUp"), "win.task-list-up"),
                item(
                    "go-down-symbolic",
                    t("tasks.moveDown"),
                    "win.task-list-down",
                ),
                item(
                    "edit-clear-all-symbolic",
                    t("tasks.clearCompleted"),
                    "win.task-list-clear",
                ),
                item(
                    "user-trash-symbolic",
                    t("tasks.deleteList"),
                    "win.task-list-delete",
                ),
            ]]
        });
        list_button.add_css_class("flat");
        let tasks_toasts = adw::ToastOverlay::new();
        tasks_toasts.set_child(Some(&tasks_box));
        let tasks_title = label(t("tasks.title"), &["heading"]);
        let title_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        title_line.append(&tasks_title);
        title_line.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let tasks_switch = gtk::MenuButton::builder()
            .child(&title_line)
            .tooltip_text(t("tasks.title"))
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
        // panel.
        let today = gtk::Button::with_label(t("calendar.today"));
        let previous = icon_button("go-previous-symbolic", t("calendar.previousMonth"));
        let next = icon_button("go-next-symbolic", t("calendar.nextMonth"));
        let restore = icon_button("view-restore-symbolic", t("calendar.openInSidePanel"));
        restore.set_action_name(Some("win.calendar-panel"));
        let add_label = adw::ButtonContent::builder()
            .icon_name("list-add-symbolic")
            .label(t("calendar.newEvent"))
            .build();
        let add = gtk::Button::builder()
            .child(&add_label)
            .tooltip_text(t("calendar.newEvent"))
            .action_name("win.new-event")
            .css_classes(["suggested-action"])
            .build();
        let full_title = label("", &["heading"]);
        let icon = gtk::Image::from_icon_name("x-office-calendar-symbolic");
        icon.add_css_class("accent");
        let naming = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        naming.append(&icon);
        naming.append(&full_title);
        let full_header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        full_header.set_css_classes(&["pane-head", "calendar-head"]);
        for button in [&previous, &next, &restore] {
            button.add_css_class("flat");
        }
        for button in [&today, &previous, &next, &restore] {
            button.set_valign(gtk::Align::Center);
        }
        full_header.append(&naming);
        full_header.append(&today);
        let turning = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        turning.append(&previous);
        turning.append(&next);
        let view = adw::ToggleGroup::builder()
            .valign(gtk::Align::Center)
            .build();
        for (name, title) in [("month", t("calendar.month")), ("week", t("calendar.week"))] {
            view.add(adw::Toggle::builder().name(name).label(title).build());
        }
        let weekdays = gtk::Box::builder().homogeneous(true).build();
        weekdays.add_css_class("month-weekdays");
        name_weekdays(&weekdays);
        let weeks = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .homogeneous(true)
            .vexpand(true)
            .css_classes(["month-grid"])
            .build();
        let month_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        month_box.set_hexpand(true);
        month_box.append(&weekdays);
        // Scrolls in a window too low for the weeks.
        let month_scroller = scrolled(&weeks);
        month_box.append(&month_scroller);
        let full_mini = gtk::Calendar::new();
        full_mini.add_css_class("mini-calendar");
        let full_calendars = gtk::Box::new(gtk::Orientation::Vertical, 0);
        full_calendars.add_css_class("calendar-list");
        let side_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side_box.append(&full_mini);
        side_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        side_box.append(&full_calendars);
        let side_scroll = scrolled(&side_box);
        side_scroll.set_width_request(FULL_SIDE_WIDTH);
        let full_side = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        full_side.append(&side_scroll);
        full_side.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let full_content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        full_content.add_css_class("month");
        full_content.append(&full_side);
        full_content.append(&month_box);
        let week = super::week::Week::new();
        full_content.append(&week.root);
        let colors = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &colors,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let full = adw::ToolbarView::new();
        full.add_top_bar(&full_header);
        full.set_content(Some(&full_content));
        let foot = gtk::CenterBox::builder()
            .css_classes(["toolbar"])
            .visible(false)
            .build();
        full.add_bottom_bar(&foot);
        let full_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        full_actions.set_hexpand(true);
        full_actions.set_halign(gtk::Align::End);
        full_actions.set_valign(gtk::Align::Center);
        full_actions.append(&turning);
        full_actions.append(&view);
        full_actions.append(&add);
        full_actions.append(&restore);
        full_header.append(&full_actions);

        Panels {
            stack,
            restored: Cell::new(false),
            contacts_search,
            contacts_list,
            contacts_views,
            contact_place,
            contacts: RefCell::default(),
            contacts_books,
            contacts_books_quiet: Cell::new(false),
            contact_books: RefCell::default(),
            contacts_book: RefCell::default(),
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
            saving_tasks: Cell::default(),
            unsaved_tasks: Cell::default(),
            note: RefCell::default(),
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
            list_ids: RefCell::default(),
            full,
            full_header,
            full_title,
            today,
            previous,
            next,
            in_week: Cell::new(false),
            view,
            week,
            weekdays,
            month_box,
            month_scroller,
            weeks,
            full_actions,
            restore,
            foot,
            turning,
            add_label,
            full_side,
            full_mini,
            mini_today: Cell::new(true),
            full_today: Cell::new(true),
            full_calendars,
            calendar_checks: RefCell::default(),
            calendars_listed: RefCell::default(),
            chips: RefCell::default(),
            returning: RefCell::default(),
            carried: RefCell::default(),
            redraw: Cell::new(false),
            saving_move: Cell::new(false),
            colors,
        }
    }

    /// Moves the buttons that go through the full calendar below it while the
    /// window is one of `narrow`.
    pub fn follow_width(&self, narrow: [&adw::Breakpoint; 3]) {
        let start = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        self.foot.set_start_widget(Some(&start));
        for narrow in narrow {
            narrow.add_setter(&self.foot, "visible", Some(&true.to_value()));
            narrow.add_setter(&self.add_label, "label", Some(&"".to_value()));
            // The buttons of the side panel are beside it, and do the same.
            narrow.add_setter(&self.restore, "visible", Some(&false.to_value()));
            let (header, actions) = (self.full_header.clone(), self.full_actions.clone());
            let (today, turning) = (self.today.clone(), self.turning.clone());
            let (view, foot) = (self.view.clone(), self.foot.clone());
            narrow.connect_apply({
                let (header, actions) = (header.clone(), actions.clone());
                let (today, turning) = (today.clone(), turning.clone());
                let (view, foot, start) = (view.clone(), foot.clone(), start.clone());
                move |_| {
                    header.remove(&today);
                    actions.remove(&turning);
                    actions.remove(&view);
                    start.append(&today);
                    start.append(&turning);
                    foot.set_end_widget(Some(&view));
                }
            });
            let start = start.clone();
            narrow.connect_unapply(move |_| {
                start.remove(&today);
                start.remove(&turning);
                foot.set_end_widget(None::<&gtk::Widget>);
                header.insert_child_after(&today, header.first_child().as_ref());
                actions.prepend(&view);
                actions.prepend(&turning);
            });
        }
    }

    /// Marks the days of `month` with something on in a small month.
    pub fn mark_days(&self, mini: &gtk::Calendar, month: NaiveDate, items: &[Value]) {
        mini.clear_marks();
        let mut day = month;
        while day.month() == month.month() {
            if items.iter().any(|item| on_day(item, day)) {
                mini.mark_day(day.day());
            }
            day += Duration::days(1);
        }
    }
}

/// How many lines of its notes a closed task shows, as in Meron.
const NOTES_LINES: usize = 4;

/// A task's notes as one paragraph, its lines kept: a label counts the lines
/// it may show for each paragraph anew. What is past them is left out.
fn notes_in_brief(notes: &str) -> String {
    let lines: Vec<&str> = notes.trim_end().lines().collect();
    let mut brief = lines[..lines.len().min(NOTES_LINES)].join("\u{2028}");
    if lines.len() > NOTES_LINES {
        brief.push('…');
    }
    brief
}

impl Window {
    pub fn wire_panels(self: &Rc<Self>) {
        let edit = gio::SimpleAction::new("edit-task", Some(glib::VariantTy::STRING));
        let w = Rc::downgrade(self);
        edit.connect_activate(move |_, id| {
            if let (Some(w), Some(id)) = (w.upgrade(), id.and_then(|id| id.str())) {
                w.edit_task(id);
            }
        });
        self.window.add_action(&edit);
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
                w.contact_pressed(&contact);
            }
        });

        let w = Rc::downgrade(self);
        panels.contacts_books.connect_selected_notify(move |_| {
            if let Some(w) = w.upgrade() {
                w.book_chosen();
            }
        });
        panels.calendar_actions.append(&self.calendars_button());
        // Before the way back to the panel.
        let before = panels.restore.prev_sibling();
        panels
            .full_actions
            .insert_child_after(&self.calendars_button(), before.as_ref());
        for signal in [
            "day-selected",
            "next-month",
            "prev-month",
            "next-year",
            "prev-year",
        ] {
            let w = self.clone();
            panels.mini.connect_local(signal, false, move |_| {
                let panels = &w.panels;
                panels.mini_today.set(super::month::is_today(&panels.mini));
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
            w.show_month_of(Local::now().date_naive());
        });
        let w = self.clone();
        panels.previous.connect_clicked(move |_| {
            w.turn_calendar(-1);
        });
        let w = self.clone();
        panels.next.connect_clicked(move |_| {
            w.turn_calendar(1);
        });
        self.wire_month();
        self.wire_week();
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
            "contacts" => {
                // A note half written is gone back to.
                if !self.has_unsaved_note() {
                    self.leave_contact();
                }
                self.clone().load_contacts();
            }
            "calendar" => {
                self.follow_today();
                self.clone().load_calendar_panel();
            }
            _ => self.clone().load_tasks(),
        }
    }

    /// Keep which panel is open for the next launch, however it was opened
    /// or closed.
    pub fn keep_panel(self: &Rc<Self>) {
        let w = self.clone();
        self.panel_action.connect_state_notify(move |_| {
            if let Err(err) = w.here.set(SIDE_PANEL, json!(w.panel())) {
                eprintln!("meron-gnome: cannot save the open side panel: {err}");
            }
        });
    }

    /// Open the panel left open at the last launch, once the settings tell
    /// whether it is still offered. One opened or closed since the window
    /// came up was kept over it already.
    pub fn restore_panel(self: &Rc<Self>) {
        if self.panels.restored.replace(true) {
            return;
        }
        let kept = self.here.get(SIDE_PANEL);
        let offered = match kept.as_str() {
            Some("contacts") => true,
            Some("calendar") => self.prefs.calendar() && !self.on_calendar(),
            Some("tasks") => self.prefs.tasks(),
            _ => false,
        };
        if let Some(name) = kept
            .as_str()
            .filter(|name| offered && *name != self.panel())
        {
            self.set_panel(name);
        }
    }

    /// Tasks changed, here or elsewhere: the side panel shows them anew
    /// when it shows them at all, and conversations whether they have one.
    pub fn tasks_changed(self: &Rc<Self>) {
        self.task_watches.tell();
        if self.panel() == "tasks" {
            self.clone().load_tasks();
        }
    }

    /// Shows the contact at `address`.
    pub fn show_contact(self: &Rc<Self>, address: &str) {
        self.come_forward();
        self.set_panel("contacts");
        let address = address.to_string();
        self.after_contact(move |w| w.contact_card(&address, ""));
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

    /// Something opened from the side panel shows beside it: where it lies
    /// over the rest instead, it goes.
    pub fn uncover(self: &Rc<Self>) {
        if self.side.is_collapsed() {
            self.set_panel("");
        }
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
        self.views.set_visible_child_name("calendar");
        // It opens on the day picked in the panel.
        self.follow_today();
        self.show_month_of(date_of(&self.panels.mini.date()));
    }

    pub fn leave_full_calendar(self: &Rc<Self>) {
        let before = self.before_calendar.borrow().clone();
        self.views.set_visible_child_name(&before);
        // The board under it wasn't kept up meanwhile, or may be gone.
        if self.on_board() && self.board.stale.get() {
            if self.board.boards.borrow().is_empty() {
                self.show_board(false);
            } else {
                self.open_board();
            }
        }
    }

    /// Everything on the calendar from `from` up to `to`, tasks due included.
    pub async fn calendar_items(&self, from: NaiveDate, to: NaiveDate) -> Vec<Value> {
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
            self.panels.mark_days(&self.panels.mini, month, &items);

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
                let name = date(day, "%A, %-d %b");
                let heading = label(
                    &if day == today {
                        format!("{} · {name}", t("calendar.today"))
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
                    let free = label(t("calendar.nothingScheduled"), &["caption", "dim-label"]);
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

    /// Lists a day's events in the side panel.
    pub fn show_day(self: &Rc<Self>, day: NaiveDate) {
        super::month::pick_day(&self.panels.mini, &self.panels.mini_today, day);
        self.set_panel("calendar");
    }

    /// Shows a task in its list, opened to edit.
    pub fn show_task(self: &Rc<Self>, list: &str, task: &str) {
        self.finish_task(task);
        self.panels.picked_list.replace(list.to_string());
        self.panels.editing.replace(task.to_string());
        self.set_panel("tasks");
    }

    /// Saves and closes the task open for editing, unless it is `but`.
    pub fn finish_task(&self, but: &str) {
        let open = self
            .panels
            .editor
            .borrow()
            .as_ref()
            .filter(|(id, _, _)| id != but)
            .map(|(_, _, editor)| editor.finish.clone());
        if let Some(finish) = open {
            finish();
        }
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
                .unwrap_or(t("tasks.title").into());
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
                editor.finished.set(false);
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
                .set_label(Some(&format!("{} ({done})", t("tasks.completed"))));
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
        let toast = adw::Toast::new(err);
        toast.set_use_markup(false);
        toasts.add_toast(toast);
    }

    /// Shows a notice over My Tasks, with an Undo when the change can be
    /// taken back. Undone, the core's "tasks.changed" redraws the list.
    pub fn notify(self: &Rc<Self>, notice: Notice) {
        let toast = adw::Toast::new(&notice.text);
        toast.set_use_markup(false);
        if let Some((method, params)) = notice.undo {
            toast.set_button_label(Some(t("buttons.undo")));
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
    fn task_summary(self: &Rc<Self>, task: &Value, done: bool) -> gtk::Box {
        let title = label(&str_of(task, "title"), &[]);
        title.set_wrap(true);
        // A long address breaks anywhere, so the panel keeps its width.
        title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Its first line level with the box to tick, which is taller.
        text.set_valign(gtk::Align::Start);
        text.set_margin_top(4);
        text.set_hexpand(true);
        text.append(&title);
        let notes = str_of(task, "notes");
        if !notes.is_empty() {
            let notes = label(
                &notes_in_brief(&notes),
                &["caption", "dim-label", "task-brief"],
            );
            notes.set_wrap(true);
            notes.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            notes.set_lines(NOTES_LINES as i32);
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
                day if overdue => (date(day, "%a, %-d %b"), "error"),
                day if day == today => (t("calendar.today").to_string(), "accent"),
                day if day == today + Duration::days(1) => {
                    (t("scheduled.tomorrow").to_string(), "dim-label")
                }
                day => (date(day, "%a, %-d %b"), "dim-label"),
            };
            if let Some(time) = task_editor::due_time(due, has_time) {
                text_due.push_str(&format!(", {}", super::region::time(time)));
            }
            text.append(&label(&text_due, &["caption", class]));
        }
        if let Some(open) = self.task_mail(task) {
            text.append(&open);
        }
        text
    }

    /// Opens the mail a task was made from, as in Meron. None for a task that
    /// wasn't.
    fn task_mail(self: &Rc<Self>, task: &Value) -> Option<gtk::Button> {
        let thread = str_of(task, "thread_id");
        if thread.is_empty() {
            return None;
        }
        let open = gtk::Button::builder()
            .icon_name("mail-unread-symbolic")
            .tooltip_text(t("tasks.openMessage"))
            .halign(gtk::Align::Start)
            .css_classes(["task-mail"])
            .build();
        let w = Rc::downgrade(self);
        open.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            let thread = thread.clone();
            glib::spawn_future_local(async move {
                let params = json!({ "thread_id": thread, "limit": 1 });
                let read = match w.core.call("mail.threadRead", params).await {
                    Ok(read) => read,
                    Err(err) => return w.task_error(&err),
                };
                // Gone, or moved since.
                let messages = read["messages"].as_array();
                let Some(newest) = messages.and_then(|messages| messages.last()) else {
                    return w.notify(Notice {
                        text: t("tasks.mailNotFound").to_string(),
                        undo: None,
                    });
                };
                w.uncover();
                if w.on_calendar() {
                    w.leave_full_calendar();
                }
                let title = str_of(newest, "subject");
                let thread = json!({ "thread_id": thread, "subject": title, "from_name": title });
                w.open_thread(thread, Target::NewTab);
            });
        });
        Some(open)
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
                w.panels.saving_tasks.set(w.panels.saving_tasks.get() + 1);
                glib::spawn_future_local(async move {
                    if let Err(err) = w.core.call("tasks.update", params).await {
                        w.panels.unsaved_tasks.set(w.panels.unsaved_tasks.get() + 1);
                        w.task_error(&err);
                    }
                    w.panels.saving_tasks.set(w.panels.saving_tasks.get() - 1);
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
            self.task_mail(task),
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
            .valign(gtk::Align::Start)
            .build();
        check.set_sensitive(!read_only);
        let task_id = str_of(task, "id");
        let editing = *self.panels.editing.borrow() == task_id;
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row_box.append(&check);
        let editor = editing.then(|| {
            let editor = match previous.take() {
                Some(editor) => {
                    if let Some(parent) = editor.widget.parent().and_downcast::<gtk::Box>() {
                        parent.remove(&editor.widget);
                    }
                    editor
                }
                None => self.clone().task_editor(task),
            };
            // Its title where it is with the task closed.
            editor.widget.set_margin_top(2);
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
            .tooltip_text(t("tasks.deleteTask"))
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
        // Enter opens it too.
        if editor.is_none() && !read_only {
            row.set_detailed_action_name(&gio::Action::print_detailed_name(
                "win.edit-task",
                Some(&task_id.to_variant()),
            ));
            row.set_activatable(true);
        }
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
            let thread = str_of(task, "thread_id");
            move |_| {
                let (w, thread) = (w.clone(), thread.clone());
                let params = params.clone();
                // Deleted, the core's "tasks.changed" redraws the list.
                glib::spawn_future_local(async move {
                    match w.core.call("tasks.delete", params).await {
                        Ok(answer) => {
                            w.filing.withdraw(&thread);
                            w.notify(task_notice::after_delete(&answer));
                        }
                        Err(err) => w.task_error(&err),
                    }
                });
            }
        });
        let thread = str_of(task, "thread_id");
        check.connect_toggled(move |check| {
            let (w, thread) = (self.clone(), thread.clone());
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
                        if done {
                            w.filing.withdraw(&thread);
                        }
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
/// its header, and what it shows.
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
        .show_end_title_buttons(false)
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
        t("invite.allDay").to_string()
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

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button
}

/// "Name <addr>" for the To field.
pub fn address_line(contact: &Value) -> String {
    crate::compose::named_address(&str_of(contact, "name"), &str_of(contact, "addr"))
}

/// Whether a calendar item falls on `day`, in whole or in part.
/// All-day items carry calendar dates, as midnight UTC, as in Meron.
pub fn on_day(item: &Value, day: NaiveDate) -> bool {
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
    // Where the clocks go forward at midnight, the day starts after the gap.
    (0..=48)
        .find_map(|half_hours| {
            Local
                .from_local_datetime(&(naive + Duration::minutes(30 * half_hours)))
                .earliest()
        })
        .map(|when| when.timestamp())
        .unwrap_or_else(|| naive.and_utc().timestamp())
}

pub fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).expect("every month has a first")
}

pub fn date_of(date: &glib::DateTime) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month() as u32, date.day_of_month() as u32)
        .unwrap_or_else(|| Local::now().date_naive())
}

pub fn clock(unix: i64) -> String {
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| super::region::time(when.time()))
        .unwrap_or_default()
}

fn short_day(unix: i64) -> String {
    Local
        .timestamp_opt(unix, 0)
        .single()
        .map(|when| date(when, "%-d %b"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_one_paragraph_of_few_lines() {
        assert_eq!(notes_in_brief("a\r\n\nb\n\n"), "a\u{2028}\u{2028}b");
        assert_eq!(notes_in_brief("a\nb\nc\nd"), "a\u{2028}b\u{2028}c\u{2028}d");
        assert_eq!(
            notes_in_brief("a\nb\nc\nd\ne"),
            "a\u{2028}b\u{2028}c\u{2028}d…"
        );
        assert_eq!(notes_in_brief("\n"), "");
    }

    #[test]
    fn every_day_starts_after_the_one_before() {
        // Also where the clocks go forward at midnight, as with
        // TZ=America/Santiago.
        let first = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        for offset in 0..365 {
            let day = first + Duration::days(offset);
            let hours = (midnight(day + Duration::days(1)) - midnight(day)) / 3600;
            assert!((23..=25).contains(&hours), "{day} has {hours} hours");
        }
    }
}
