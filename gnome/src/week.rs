//! The full calendar's week: its days side by side against the hours, where
//! an event is moved by dragging it and made longer or shorter by its edges,
//! as in Meron. Whole days go above, in a row as in the month.

use super::i18n::{date, msg, t, year_first};
use super::month::{day_label, on_click};
use super::panels::{clock, date_of, on_day};
use super::reschedule::{
    Edge, can_move, column_at, moved_by, resized, scroll_along, scroll_steadily,
};
use super::when::local_of;
use super::{Window, label, scrolled, str_of};
use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, Timelike};
use gtk::{gdk, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// An hour's height.
const HOUR: f64 = 48.0;
/// The hours' own column, on the left.
const HOURS_WIDTH: i32 = 56;
/// The first hour in view when the week is first shown.
const MORNING: f64 = 8.0;
/// An event is drawn no shorter than this, so its title has room.
const SHORTEST: i64 = 30;
/// How close to an event's edge the pointer takes hold of it.
const EDGE: f64 = 6.0;
const DAY_MINUTES: i64 = 24 * 60;

/// Where a timed event goes on one day: from and to which minute, and which
/// of the columns it shares the day with others in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    day: usize,
    top: i64,
    bottom: i64,
    column: usize,
    columns: usize,
}

/// Lays out the timed events of the `day`th day of the week from `start`.
/// Those that overlap, one another or through others, share its width.
fn day_slots<'a>(items: &[&'a Value], start: NaiveDate, day: usize) -> Vec<(&'a Value, Slot)> {
    let date = start + Duration::days(day as i64);
    let mut slots: Vec<(&Value, Slot)> = items
        .iter()
        .filter(|item| item["all_day"] != true && on_day(item, date))
        .map(|item| {
            let from = local_of(item["start"].as_i64().unwrap_or(0));
            let to = local_of(item["end"].as_i64().unwrap_or(0)).max(from);
            let minute = |at: chrono::NaiveDateTime| i64::from(at.hour() * 60 + at.minute());
            let top = if from.date() == date { minute(from) } else { 0 };
            // A late one is drawn up from midnight.
            let top = top.min(DAY_MINUTES - SHORTEST);
            let bottom = if to.date() == date {
                minute(to)
            } else {
                DAY_MINUTES
            };
            let slot = Slot {
                day,
                top,
                bottom: bottom.max(top + SHORTEST),
                column: 0,
                columns: 1,
            };
            (*item, slot)
        })
        .collect();
    slots.sort_by_key(|(_, slot)| (slot.top, -slot.bottom));
    let mut group = 0;
    // Where each column of the group ends.
    let mut ends: Vec<i64> = Vec::new();
    for at in 0..=slots.len() {
        let top = slots.get(at).map(|(_, slot)| slot.top);
        if top.is_none_or(|top| ends.iter().all(|end| *end <= top)) {
            for (_, slot) in &mut slots[group..at] {
                slot.columns = ends.len();
            }
            group = at;
            ends.clear();
        }
        let Some((_, slot)) = slots.get_mut(at) else {
            break;
        };
        slot.column = ends
            .iter()
            .position(|end| *end <= slot.top)
            .unwrap_or(ends.len());
        if slot.column == ends.len() {
            ends.push(0);
        }
        ends[slot.column] = slot.bottom;
    }
    slots
}

/// The days of the week from `start`, in short.
fn week_title(start: NaiveDate) -> String {
    let end = start + Duration::days(6);
    if super::region::formats().order.is_some() {
        // Of dates in numbers, none of a part left out would be read alone.
        let whole = "%-d %b %Y";
        return format!("{} – {}", date(start, whole), date(end, whole));
    }
    if year_first() && start.year() == end.year() {
        // The year is said once, where it is read first.
        let rest = match start.month() == end.month() {
            true => "%-d",
            false => "%-d %b",
        };
        format!("{} – {}", date(start, "%-d %b %Y"), date(end, rest))
    } else if start.year() != end.year() {
        format!("{} – {}", date(start, "%-d %b %Y"), date(end, "%-d %b %Y"))
    } else if start.month() != end.month() {
        format!("{} – {}", date(start, "%-d %b"), date(end, "%-d %b %Y"))
    } else {
        format!("{} – {}", start.format("%-d"), date(end, "%-d %B %Y"))
    }
}

/// Something drawn against the hours: an event, or where one dragged goes.
struct Block {
    widget: gtk::Widget,
    slot: Slot,
    item: Value,
}

/// An event held by the pointer, and the times it has there.
struct Held {
    widget: gtk::Widget,
    item: Value,
    /// The edge dragged; none when the whole event is.
    edge: Option<Edge>,
    day: usize,
    /// Where in the grid it was taken, and how far down what is in view.
    from: (f64, f64),
    height: f64,
    /// Where the pointer is: across the grid, and down what is in view.
    at: (f64, f64),
    start: i64,
    end: i64,
    /// Whether the pointer has gone far enough for a drag.
    moved: bool,
    /// The drag's own, for what goes on while it does.
    going: Rc<()>,
}

pub struct Week {
    pub root: gtk::Box,
    corner: gtk::Label,
    names: gtk::Box,
    /// The names of the hours, beside the grid.
    hours: gtk::Box,
    /// Holds the row of whole-day events.
    all_day: gtk::Box,
    grid: gtk::Overlay,
    /// The hours' lines, below the events.
    lines: gtk::DrawingArea,
    scroller: gtk::ScrolledWindow,
    blocks: Rc<RefCell<Vec<Block>>>,
    landing: RefCell<Vec<gtk::Widget>>,
    held: RefCell<Option<Held>>,
    /// The first day shown.
    start: Cell<NaiveDate>,
}

impl Week {
    pub fn new() -> Week {
        let corner = gtk::Label::builder()
            .width_request(HOURS_WIDTH)
            .css_classes(["caption", "dim-label"])
            .build();
        let names = gtk::Box::builder().homogeneous(true).hexpand(true).build();
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.append(&corner);
        head.append(&names);
        let whole = gtk::Label::builder()
            .label(t("invite.allDay"))
            .width_request(HOURS_WIDTH)
            .css_classes(["caption", "dim-label"])
            .build();
        let all_day = gtk::Box::builder()
            .hexpand(true)
            .css_classes(["month-grid", "week-all-day"])
            .build();
        let above = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        above.append(&whole);
        above.append(&all_day);

        let hours = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for _ in 0..24 {
            hours.append(
                &gtk::Label::builder()
                    .width_request(HOURS_WIDTH)
                    .height_request(HOUR as i32)
                    .yalign(0.0)
                    .css_classes(["caption", "dim-label", "week-hour"])
                    .build(),
            );
        }
        let lines = gtk::DrawingArea::builder()
            .content_height((HOUR * 24.0) as i32)
            .hexpand(true)
            .build();
        lines.set_draw_func(|area, cr, width, height| {
            let color = area.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                0.12,
            );
            cr.set_line_width(1.0);
            let (width, height) = (f64::from(width), f64::from(height));
            for hour in 0..24 {
                let y = (f64::from(hour) * HOUR).floor() + 0.5;
                cr.move_to(0.0, y);
                cr.line_to(width, y);
            }
            for day in 0..7 {
                let x = (width * f64::from(day) / 7.0).floor() + 0.5;
                cr.move_to(x, 0.0);
                cr.line_to(x, height);
            }
            // A failed stroke only leaves the lines out.
            let _ = cr.stroke();
        });
        let grid = gtk::Overlay::builder().child(&lines).hexpand(true).build();
        let blocks: Rc<RefCell<Vec<Block>>> = Rc::default();
        let placed = blocks.clone();
        grid.connect_get_child_position(move |grid, child| {
            let blocks = placed.borrow();
            let block = blocks.iter().find(|block| block.widget == *child)?;
            Some(place(grid, child, &block.slot))
        });
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&hours);
        body.append(&grid);
        let scroller = scrolled(&body);
        // It opens on the morning, and stays where it is scrolled to since.
        let opened = Cell::new(false);
        scroller.vadjustment().connect_changed(move |adjustment| {
            if adjustment.page_size() > 0.0 && !opened.replace(true) {
                let adjustment = adjustment.clone();
                glib::idle_add_local_once(move || adjustment.set_value(MORNING * HOUR));
            }
        });

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .visible(false)
            .build();
        root.append(&head);
        root.append(&above);
        root.append(&scroller);
        let week = Week {
            root,
            corner,
            names,
            hours,
            all_day,
            grid,
            lines,
            scroller,
            blocks,
            landing: RefCell::default(),
            held: RefCell::default(),
            start: Cell::new(super::region::week_start(Local::now().date_naive())),
        };
        week.name_hours();
        week
    }

    /// Name the hours by the clock as it is now, of 12 hours or 24.
    pub fn name_hours(&self) {
        let mut name = self.hours.first_child();
        for hour in 0..24 {
            let Some(label) = name.and_downcast::<gtk::Label>() else {
                return;
            };
            label.set_label(&super::region::hour(hour));
            name = label.next_sibling();
        }
    }

    fn put(&self, widget: &impl IsA<gtk::Widget>, slot: Slot, item: Value) {
        self.blocks.borrow_mut().push(Block {
            widget: widget.clone().upcast(),
            slot,
            item,
        });
        self.grid.add_overlay(widget);
    }

    fn clear_landing(&self) {
        let landing = self.landing.take();
        self.blocks
            .borrow_mut()
            .retain(|block| !landing.contains(&block.widget));
        for widget in landing {
            self.grid.remove_overlay(&widget);
        }
    }

    fn clear(&self) {
        self.landing.take();
        for block in self.blocks.take() {
            self.grid.remove_overlay(&block.widget);
        }
    }

    /// Draws where `item` would go, from `start` to `end`.
    fn show_landing(&self, item: &Value, start: i64, end: i64) {
        self.clear_landing();
        let mut landing = item.clone();
        landing["start"] = start.into();
        landing["end"] = end.into();
        for day in 0..7 {
            for (_, slot) in day_slots(&[&landing], self.start.get(), day) {
                let shown = label(
                    &format!("{} – {}", clock(start), clock(end)),
                    &["week-landing", "caption"],
                );
                shown.set_yalign(0.0);
                shown.set_can_target(false);
                self.put(&shown, slot, Value::Null);
                self.landing.borrow_mut().push(shown.upcast());
            }
        }
    }

    /// The event at a point, the day it was taken on, and the edge if it is
    /// at one that falls on that day.
    fn at(&self, x: f64, y: f64) -> Option<(gtk::Widget, Value, usize, Option<Edge>)> {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let blocks = self.blocks.borrow();
        let (block, bounds) = blocks
            .iter()
            .rev()
            .filter(|block| !block.item.is_null())
            .find_map(|block| {
                let bounds = block.widget.compute_bounds(&self.grid)?;
                bounds.contains_point(&point).then_some((block, bounds))
            })?;
        let day = block.slot.day;
        let date = self.start.get() + Duration::days(day as i64);
        let (top, bottom) = (
            f64::from(bounds.y()),
            f64::from(bounds.y() + bounds.height()),
        );
        let edge = if bottom - y <= EDGE && Edge::End.minute(&block.item, date).is_some() {
            Some(Edge::End)
        } else if y - top <= EDGE && Edge::Start.minute(&block.item, date).is_some() {
            Some(Edge::Start)
        } else {
            None
        };
        Some((block.widget.clone(), block.item.clone(), day, edge))
    }

    /// How far below the top of what is in view a height in the grid is.
    fn in_view(&self, y: f64) -> f64 {
        let point = gtk::graphene::Point::new(0.0, y as f32);
        self.grid
            .compute_point(&self.scroller, &point)
            .map_or(y, |point| f64::from(point.y()))
    }

    /// Whether a point, its height that in what is in view, is over the days.
    /// An edge follows the pointer beside them as well.
    fn is_over(&self, (x, y): (f64, f64), edge: bool) -> bool {
        let page = self.scroller.vadjustment().page_size();
        let across = 0.0..=f64::from(self.grid.width());
        (0.0..=page).contains(&y) && (edge || across.contains(&x))
    }
}

/// Where in the grid a slot is. No smaller than the widget can be, for a day
/// shared by many.
fn place(grid: &gtk::Overlay, child: &gtk::Widget, slot: &Slot) -> gdk::Rectangle {
    let whole = f64::from(grid.width());
    let (day, share) = (whole / 7.0, whole / 7.0 / slot.columns as f64);
    let x = slot.day as f64 * day + slot.column as f64 * share + 2.0;
    let (least_width, ..) = child.measure(gtk::Orientation::Horizontal, -1);
    let width = ((share - 3.0) as i32).max(least_width);
    let (least_height, ..) = child.measure(gtk::Orientation::Vertical, width);
    let height = (slot.bottom - slot.top) as f64 / 60.0 * HOUR - 2.0;
    let x = if grid.direction() == gtk::TextDirection::Rtl {
        whole - x - f64::from(width)
    } else {
        x
    };
    gdk::Rectangle::new(
        x as i32,
        (slot.top as f64 / 60.0 * HOUR) as i32 + 1,
        width,
        (height as i32).max(least_height),
    )
}

impl Window {
    pub fn wire_week(self: &Rc<Self>) {
        let week = &self.panels.week;
        let w = Rc::downgrade(self);
        on_click(&week.lines, move |x, y| {
            if let Some(w) = w.upgrade() {
                let week = &w.panels.week;
                let day = week.start.get()
                    + Duration::days(column_at(week.lines.upcast_ref(), x, 7) as i64);
                let hour = ((y / HOUR).max(0.0) as u32).min(23);
                w.new_event_at(day, Some(hour));
            }
        });

        let motion = gtk::EventControllerMotion::new();
        let w = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(w) = w.upgrade() else { return };
            let week = &w.panels.week;
            if week.held.borrow().is_some() {
                return;
            }
            let at_edge = week.at(x, y).is_some_and(|(_, item, _, edge)| {
                edge.is_some() && can_move(&item, &w.panels.calendars.borrow())
            });
            week.grid
                .set_cursor_from_name(at_edge.then_some("ns-resize"));
        });
        week.grid.add_controller(motion);

        // It sees the press before the event under it, which keeps its click
        // until the pointer has gone far enough for a drag.
        let drag = gtk::GestureDrag::builder()
            .button(gdk::BUTTON_PRIMARY)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let w = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(w) = w.upgrade() else { return };
            let week = &w.panels.week;
            let taken = week.at(x, y).filter(|(_, item, ..)| {
                !w.is_moving_event() && can_move(item, &w.panels.calendars.borrow())
            });
            let Some((widget, item, day, edge)) = taken else {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            let start = item["start"].as_i64().unwrap_or(0);
            week.held.replace(Some(Held {
                widget,
                edge,
                day,
                from: (x, y),
                height: week.in_view(y),
                at: (x, week.in_view(y)),
                start,
                end: item["end"].as_i64().unwrap_or(0).max(start),
                item,
                moved: false,
                going: Rc::default(),
            }));
        });
        let w = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, by_x, by_y| {
            if let (Some(w), Some((x, y))) = (w.upgrade(), drag.start_point()) {
                w.drag_in_week(drag, (x + by_x, y + by_y));
            }
        });
        let w = Rc::downgrade(self);
        // Called off, as by a touch that scrolls: nothing is held at the end.
        drag.connect_cancel(move |_, _| {
            if let Some(w) = w.upgrade() {
                w.let_go_in_week();
            }
        });
        let w = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            let Some(w) = w.upgrade() else { return };
            if w.panels
                .week
                .held
                .borrow()
                .as_ref()
                .is_some_and(|held| held.moved)
            {
                // It may have been scrolled under the pointer just now.
                w.land_in_week();
            }
            if let Some(held) = w.panels.week.held.take().filter(|held| held.moved) {
                w.drop_in_week(held);
            }
        });
        // Escape calls a drag off.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (w, dragged) = (Rc::downgrade(self), drag.downgrade());
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(w) = w.upgrade()
                && w.let_go_in_week()
            {
                if let Some(drag) = dragged.upgrade() {
                    drag.reset();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(keys);
        week.grid.add_controller(drag);
    }

    /// Calls off a drag in the week. Whether there was one.
    fn let_go_in_week(self: &Rc<Self>) -> bool {
        let week = &self.panels.week;
        let Some(held) = week.held.take().filter(|held| held.moved) else {
            return false;
        };
        held.widget.remove_css_class("dragging");
        week.clear_landing();
        self.put_down();
        true
    }

    fn drag_in_week(self: &Rc<Self>, drag: &gtk::GestureDrag, to: (f64, f64)) {
        let week = &self.panels.week;
        if let Some(held) = week.held.borrow_mut().as_mut() {
            held.at = (to.0, week.in_view(to.1));
            if !held.moved {
                let (from, to) = (held.from, (to.0 as i32, to.1 as i32));
                if !week
                    .grid
                    .drag_check_threshold(from.0 as i32, from.1 as i32, to.0, to.1)
                {
                    return;
                }
                held.moved = true;
                drag.set_state(gtk::EventSequenceState::Claimed);
                held.widget.add_css_class("dragging");
                let day = week.start.get() + Duration::days(held.day as i64);
                self.pick_up(held.item.clone(), day);
                self.scroll_week_along(Rc::downgrade(&held.going));
            }
        }
        self.land_in_week();
    }

    /// Scrolls on while the drag `going` is at the edge of what is in view,
    /// the pointer moving or not.
    fn scroll_week_along(self: &Rc<Self>, going: Weak<()>) {
        let w = Rc::downgrade(self);
        // The wheel scrolls during a drag as well, between the frames.
        let landed = Cell::new(self.panels.week.scroller.vadjustment().value());
        scroll_steadily(&self.panels.week.scroller, move |scroller, by| {
            let (Some(w), Some(going)) = (w.upgrade(), going.upgrade()) else {
                return false;
            };
            let week = &w.panels.week;
            {
                let held = week.held.borrow();
                let Some(held) = held.as_ref().filter(|held| Rc::ptr_eq(&held.going, &going))
                else {
                    return false;
                };
                if week.is_over(held.at, held.edge.is_some()) {
                    scroll_along(scroller, held.height, held.at.1, by);
                }
            }
            let value = scroller.vadjustment().value();
            if landed.replace(value) != value {
                w.land_in_week();
            }
            true
        });
    }

    /// Works out where the event held goes, and draws it there.
    fn land_in_week(&self) {
        let week = &self.panels.week;
        let mut held = week.held.borrow_mut();
        let Some(held) = held.as_mut() else { return };
        if !week.is_over(held.at, held.edge.is_some()) {
            // Let go here, it stays as it was.
            let start = held.item["start"].as_i64().unwrap_or(0);
            held.start = start;
            held.end = held.item["end"].as_i64().unwrap_or(0).max(start);
            week.clear_landing();
            return;
        }
        let y = (held.at.1 + week.scroller.vadjustment().value()).clamp(0.0, HOUR * 24.0);
        let minutes = (y - held.from.1) / HOUR * 60.0;
        let day = week.start.get() + Duration::days(held.day as i64);
        let (start, end) = match held.edge {
            Some(edge) => resized(&held.item, day, edge, minutes),
            None => {
                let column = |x| column_at(week.grid.upcast_ref(), x, 7) as i64;
                let days = column(held.at.0) - column(held.from.0);
                moved_by(&held.item, day, days, minutes)
            }
        };
        if (start, end) != (held.start, held.end) || week.landing.borrow().is_empty() {
            (held.start, held.end) = (start, end);
            week.show_landing(&held.item, start, end);
        }
    }

    fn drop_in_week(self: &Rc<Self>, held: Held) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let asked = if held.edge.is_some() {
                msg("calendar.scope.change")
            } else {
                msg("calendar.scope.move")
            };
            let saving = w.reschedule(&held.item, held.start, held.end, asked);
            // Where it was dropped stays marked until it is drawn there.
            if !saving.await {
                held.widget.remove_css_class("dragging");
                w.panels.week.clear_landing();
            }
        });
        self.put_down();
    }

    /// The week the full calendar shows.
    pub fn full_week(&self) -> NaiveDate {
        super::region::week_start(date_of(&self.panels.full_mini.date()))
    }

    pub fn full_week_title(&self) -> String {
        week_title(self.full_week())
    }

    /// Draws `items` in the week the day picked is in.
    pub fn draw_week(self: &Rc<Self>, items: &[Value]) {
        let week = &self.panels.week;
        // An event pressed, not yet dragged, is drawn anew, or gone.
        week.held.take();
        let start = self.full_week();
        week.start.set(start);
        week.corner.set_label(&if self.prefs.week_numbers() {
            format!("W{}", start.iso_week().week())
        } else {
            String::new()
        });
        let picked = date_of(&self.panels.full_mini.date());
        while let Some(name) = week.names.first_child() {
            week.names.remove(&name);
        }
        for offset in 0..7 {
            let day = start + Duration::days(offset);
            // One above the other, to fit a narrow window.
            let name = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .halign(gtk::Align::Center)
                .css_classes(["week-name"])
                .build();
            name.append(&label(&date(day, "%a"), &["caption-heading", "dim-label"]));
            let number = day_label(day, picked);
            number.set_halign(gtk::Align::Center);
            name.append(&number);
            week.names.append(&name);
        }
        let whole: Vec<Value> = items
            .iter()
            .filter(|item| item["all_day"] == true)
            .cloned()
            .collect();
        while let Some(row) = week.all_day.first_child() {
            week.all_day.remove(&row);
        }
        week.all_day.append(&self.week_row(&whole, start, None));
        week.clear();
        let items: Vec<&Value> = items.iter().collect();
        for day in 0..7 {
            for (item, slot) in day_slots(&items, start, day) {
                let block = self.event_block(item, &slot);
                self.keep_chip(&block, item, start + Duration::days(day as i64));
                week.put(&block, slot, item.clone());
            }
        }
    }

    fn event_block(self: &Rc<Self>, item: &Value, slot: &Slot) -> gtk::Button {
        let title = str_of(item, "title");
        let (start, end) = (
            item["start"].as_i64().unwrap_or(0),
            item["end"].as_i64().unwrap_or(0),
        );
        let task = item["source"] == "task";
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Start)
            .build();
        text.append(&label(&title, &[]));
        // Where there is room for a second line.
        if !task && slot.bottom - slot.top >= 45 {
            let time = if end > start {
                format!("{} – {}", clock(start), clock(end))
            } else {
                clock(start)
            };
            text.append(&label(&time, &["dim-label"]));
        }
        let block = gtk::Button::builder()
            .child(&text)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["flat", "event-chip", "event-block"])
            // Focused, one half in view scrolls: under a press, that would
            // drag it.
            .focus_on_click(false)
            .tooltip_text(format!(
                "{title}\n{}",
                super::events::span(start, end, false)
            ))
            .build();
        block.add_css_class(if task { "task-chip" } else { "filled" });
        self.color_chip(&block, item);
        let (w, item) = (Rc::downgrade(self), item.clone());
        block.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.open_calendar_item(&item);
            }
        });
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::when::unix_of;
    use serde_json::json;

    fn event(from: &str, to: &str) -> Value {
        let unix = |text: &str| {
            unix_of(chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()).unwrap()
        };
        json!({ "all_day": false, "start": unix(from), "end": unix(to) })
    }

    fn slots(items: &[Value], day: usize) -> Vec<(i64, i64, usize, usize)> {
        let monday = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        day_slots(&items.iter().collect::<Vec<_>>(), monday, day)
            .iter()
            .map(|(_, slot)| (slot.top, slot.bottom, slot.column, slot.columns))
            .collect()
    }

    #[test]
    fn events_that_overlap_share_the_day() {
        let items = [
            event("2026-12-28 09:00", "2026-12-28 11:00"),
            event("2026-12-28 10:00", "2026-12-28 12:00"),
            event("2026-12-28 11:00", "2026-12-28 13:00"),
            event("2026-12-28 13:00", "2026-12-28 14:00"),
        ];
        assert_eq!(
            slots(&items, 0),
            [
                (540, 660, 0, 2),
                (600, 720, 1, 2),
                (660, 780, 0, 2),
                (780, 840, 0, 1),
            ]
        );
        assert!(slots(&items, 1).is_empty());
    }

    #[test]
    fn an_event_past_midnight_is_on_both_days() {
        let items = [event("2026-12-28 22:00", "2026-12-29 02:00")];
        assert_eq!(slots(&items, 0), [(1320, 1440, 0, 1)]);
        assert_eq!(slots(&items, 1), [(0, 120, 0, 1)]);
        // A short one just before it still has room.
        let items = [event("2026-12-28 23:50", "2026-12-28 23:55")];
        assert_eq!(slots(&items, 0), [(1410, 1440, 0, 1)]);
    }

    #[test]
    fn a_week_is_named_by_its_days() {
        let title = |y, m, d| week_title(NaiveDate::from_ymd_opt(y, m, d).unwrap());
        assert_eq!(title(2026, 12, 21), "21 – 27 December 2026");
        assert_eq!(title(2026, 11, 30), "30 Nov – 6 Dec 2026");
        assert_eq!(title(2026, 12, 28), "28 Dec 2026 – 3 Jan 2027");
    }
}
