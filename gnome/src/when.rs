//! A row that holds a day and a time, for what happens at a moment: a
//! message to send later, an event.

use super::panels::date_of;
use super::task_editor::parse_time;
use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The moment a local day and time stand for. None for a time that a change
/// of the clocks skips.
pub fn unix_of(at: NaiveDateTime) -> Option<i64> {
    Local
        .from_local_datetime(&at)
        .earliest()
        .map(|at| at.timestamp())
}

/// A moment as a local day and time.
pub fn local_of(unix: i64) -> NaiveDateTime {
    Local
        .timestamp_opt(unix, 0)
        .single()
        .unwrap_or_else(Local::now)
        .naive_local()
}

/// The first half hour an hour or more from `now`.
pub fn next_slot(now: NaiveDateTime) -> NaiveDateTime {
    let later = now + Duration::minutes(60 + 29) + Duration::seconds(59);
    let minute = if later.minute() < 30 { 0 } else { 30 };
    later
        .date()
        .and_hms_opt(later.hour(), minute, 0)
        .unwrap_or(later)
}

struct Inner {
    row: adw::ActionRow,
    label: gtk::Label,
    calendar: gtk::Calendar,
    time: gtk::Entry,
    day: Cell<NaiveDate>,
    /// Set while a day is put in rather than picked.
    quiet: Cell<bool>,
    changed: RefCell<Option<Box<dyn Fn()>>>,
}

#[derive(Clone)]
pub struct When(Rc<Inner>);

impl When {
    pub fn new(title: &str, at: NaiveDateTime) -> When {
        let label = gtk::Label::new(None);
        let calendar = gtk::Calendar::new();
        let popover = gtk::Popover::builder().child(&calendar).build();
        let day = gtk::MenuButton::builder()
            .child(&label)
            .popover(&popover)
            .tooltip_text("Date")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let time = gtk::Entry::builder()
            .width_chars(5)
            .max_width_chars(5)
            .tooltip_text("Time")
            .valign(gtk::Align::Center)
            .activates_default(true)
            .build();
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&day);
        row.add_suffix(&time);
        let this = When(Rc::new(Inner {
            row,
            label,
            calendar: calendar.clone(),
            time: time.clone(),
            day: Cell::new(at.date()),
            quiet: Cell::new(false),
            changed: RefCell::default(),
        }));
        this.set(at);
        let weak = Rc::downgrade(&this.0);
        calendar.connect_day_selected(move |calendar| {
            let Some(this) = weak.upgrade().map(When) else {
                return;
            };
            if this.0.quiet.get() {
                return;
            }
            this.0.day.set(date_of(&calendar.date()));
            this.show_day();
            // Moving through the months picks a day too: it stays open.
            this.tell();
        });
        let weak = Rc::downgrade(&this.0);
        time.connect_changed(move |time| {
            let Some(this) = weak.upgrade().map(When) else {
                return;
            };
            if parse_time(&time.text()).is_some() {
                time.remove_css_class("error");
            } else {
                time.add_css_class("error");
            }
            if !this.0.quiet.get() {
                this.tell();
            }
        });
        this
    }

    pub fn row(&self) -> &adw::ActionRow {
        &self.0.row
    }

    pub fn day(&self) -> NaiveDate {
        self.0.day.get()
    }

    /// The day and time. None while the time isn't one.
    pub fn get(&self) -> Option<NaiveDateTime> {
        parse_time(&self.0.time.text()).map(|time| self.day().and_time(time))
    }

    pub fn set(&self, at: NaiveDateTime) {
        self.0.quiet.set(true);
        self.0.day.set(at.date());
        if let Ok(date) =
            glib::DateTime::from_local(at.year(), at.month() as i32, at.day() as i32, 0, 0, 0.0)
        {
            self.0.calendar.select_day(&date);
        }
        self.0.time.set_text(&at.format("%H:%M").to_string());
        self.0.quiet.set(false);
        self.show_day();
    }

    /// Whether it asks for the time too, or only the day.
    pub fn set_timed(&self, timed: bool) {
        self.0.time.set_visible(timed);
    }

    pub fn connect_changed(&self, then: impl Fn() + 'static) {
        self.0.changed.replace(Some(Box::new(then)));
    }

    fn tell(&self) {
        if let Some(changed) = &*self.0.changed.borrow() {
            changed();
        }
    }

    fn show_day(&self) {
        self.0
            .label
            .set_label(&self.day().format("%a, %-d %b %Y").to_string());
    }
}

/// `hour` o'clock, `days` after `day`.
pub fn on_day(day: NaiveDate, days: i64, hour: u32) -> NaiveDateTime {
    (day + Duration::days(days)).and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn the_next_slot_is_a_half_hour_an_hour_away() {
        assert_eq!(next_slot(at("2026-03-02 10:00")), at("2026-03-02 11:00"));
        assert_eq!(next_slot(at("2026-03-02 10:01")), at("2026-03-02 11:30"));
        assert_eq!(next_slot(at("2026-03-02 10:31")), at("2026-03-02 12:00"));
        assert_eq!(next_slot(at("2026-03-02 23:10")), at("2026-03-03 00:30"));
    }

    #[test]
    fn a_moment_goes_there_and_back() {
        let when = at("2026-07-01 08:30");
        assert_eq!(local_of(unix_of(when).unwrap()), when);
    }
}
