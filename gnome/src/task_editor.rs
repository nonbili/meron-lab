//! A task opened in place in My Tasks, as in Meron: its title, a field for
//! details, and below them its due date, with a time if wanted, and Done.
//! Title and details save when the editor closes; a due date or time saves at
//! once, taking along whatever was typed so far.

use adw::prelude::*;
use chrono::{Datelike, Local, NaiveDate, NaiveTime, TimeZone};
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What the editor saves of a task.
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    pub title: String,
    pub notes: String,
    /// Unix seconds, local midnight unless `due_has_time`; 0 for none.
    pub due_at: i64,
    pub due_has_time: bool,
}

/// The day a due time falls on, in local time.
pub fn due_day(due_at: i64) -> Option<NaiveDate> {
    (due_at > 0)
        .then(|| Local.timestamp_opt(due_at, 0).single())
        .flatten()
        .map(|when| when.date_naive())
}

/// The time of day a task is due at, if it has one.
pub fn due_time(due_at: i64, has_time: bool) -> Option<NaiveTime> {
    (has_time && due_at > 0)
        .then(|| Local.timestamp_opt(due_at, 0).single())
        .flatten()
        .map(|when| when.time())
}

/// A day and, optionally, a time as the core stores them: local midnight of
/// the day, or the time on it. A time a clock change skips, as 02:30 is
/// where summer time starts at 02:00, moves to the first one after it.
pub fn due_at(day: NaiveDate, time: Option<NaiveTime>) -> i64 {
    let at = day.and_time(time.unwrap_or(NaiveTime::MIN));
    // Clock changes skip at most two hours.
    (0..=8)
        .find_map(|quarter| {
            Local
                .from_local_datetime(&(at + chrono::Duration::minutes(quarter * 15)))
                .earliest()
        })
        .map_or(0, |when| when.timestamp())
}

/// A time typed as "9:30" or "09:30".
pub fn parse_time(text: &str) -> Option<NaiveTime> {
    let (hour, minute) = text.trim().split_once(':')?;
    if minute.len() != 2 {
        return None;
    }
    NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)
}

/// The editor for `fields`. `save` stores changed fields, `close` ends editing
/// (after `finish` saved what changed), and `date_only` leaves out the time
/// for lists that keep only days.
pub fn editor(
    fields: Fields,
    date_only: bool,
    save: Rc<dyn Fn(Fields)>,
    close: Rc<dyn Fn()>,
) -> Editor {
    let saved = Rc::new(RefCell::new(fields.clone()));
    let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
    root.add_css_class("task-editor");
    root.set_hexpand(true);

    let title = gtk::Entry::builder()
        .text(&fields.title)
        .placeholder_text("What needs doing?")
        .hexpand(true)
        // Narrow at least, so the panel keeps its width.
        .width_chars(4)
        // Room for the delete button floating at the row's end.
        .margin_end(30)
        .build();
    title.add_css_class("flat");
    title.add_css_class("task-title");
    root.append(&title);

    let notes = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .build();
    notes.add_css_class("task-notes");
    // Filled once shown: a text view measures text set before it has a width
    // as if each letter were a line of its own. Until then the field holds
    // nothing typed, and the saved details stand.
    let notes_filled = Rc::new(Cell::new(fields.notes.is_empty()));
    notes.connect_map({
        let text = fields.notes.clone();
        let filled = notes_filled.clone();
        move |notes| {
            if !filled.replace(true) {
                notes.buffer().set_text(&text);
            }
        }
    });
    // Grows with its text up to eight lines, as in Meron, then scrolls. The
    // scrolled window also gives the field its width before it is measured.
    let notes_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(128)
        .child(&notes)
        .build();
    notes_scroll.add_css_class("task-notes-scroll");
    let hint = gtk::Label::builder()
        .label("Add details")
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .can_target(false)
        .build();
    hint.add_css_class("dim-label");
    hint.add_css_class("caption");
    hint.set_visible(fields.notes.is_empty());
    notes.buffer().connect_changed({
        let hint = hint.clone();
        move |buffer| hint.set_visible(buffer.char_count() == 0)
    });
    let notes_box = gtk::Overlay::builder().child(&notes_scroll).build();
    notes_box.add_overlay(&hint);
    root.append(&notes_box);

    // Whatever is typed so far, with the due date and time as last saved.
    let typed = {
        let (title, notes, saved) = (title.clone(), notes.clone(), saved.clone());
        let filled = notes_filled.clone();
        move || {
            let mut fields = saved.borrow().clone();
            let text = title.text().trim().to_string();
            if !text.is_empty() {
                fields.title = text;
            }
            if filled.get() {
                let buffer = notes.buffer();
                fields.notes = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
            }
            fields
        }
    };
    let store = {
        let (saved, save) = (saved.clone(), save.clone());
        move |fields: Fields| {
            if *saved.borrow() != fields {
                *saved.borrow_mut() = fields.clone();
                save(fields);
            }
        }
    };
    // The due time, shown once there is one; a time typed but not yet
    // entered saves along when the editor finishes.
    let time = gtk::Entry::builder()
        .width_chars(5)
        .max_width_chars(5)
        .tooltip_text("Due Time")
        .build();
    time.add_css_class("flat");
    let finished = Rc::new(Cell::new(false));
    let finish: Rc<dyn Fn()> = {
        let done = finished.clone();
        let (typed, store, close) = (typed.clone(), store.clone(), close.clone());
        let time = time.clone();
        Rc::new(move || {
            if !done.replace(true) {
                let mut fields = typed();
                let shown = WidgetExt::is_visible(&time);
                if let (true, Some(day), Some(at)) =
                    (shown, due_day(fields.due_at), parse_time(&time.text()))
                {
                    fields.due_at = due_at(day, Some(at));
                    fields.due_has_time = true;
                }
                store(fields);
                close();
            }
        })
    };

    // The due date: a button to add one, or the date, its time, and a clear.
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.set_margin_top(4);
    let add = gtk::Button::builder()
        .icon_name("x-office-calendar-symbolic")
        .tooltip_text("Due Date")
        .build();
    add.add_css_class("flat");
    let due = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    due.add_css_class("task-due");
    due.append(&gtk::Image::from_icon_name("x-office-calendar-symbolic"));
    let calendar = gtk::Calendar::new();
    let popover = gtk::Popover::builder().child(&calendar).build();
    // A label of its own, so the button shows no arrow, as Meron's field doesn't.
    let day_label = gtk::Label::new(None);
    let day = gtk::MenuButton::builder()
        .popover(&popover)
        .child(&day_label)
        .build();
    day.add_css_class("flat");
    due.append(&day);
    let add_time = gtk::Button::builder()
        .icon_name("alarm-symbolic")
        .tooltip_text("Due Time")
        .build();
    add_time.add_css_class("flat");
    add_time.add_css_class("circular");
    let clear = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .build();
    clear.add_css_class("flat");
    clear.add_css_class("circular");
    due.append(&time);
    due.append(&add_time);
    due.append(&clear);
    bar.append(&add);
    bar.append(&due);

    // Set while the calendar is shown on a day, which it reports as picked.
    let quiet = Rc::new(Cell::new(false));
    let show = {
        let quiet = quiet.clone();
        let (saved, add, due, day, time, add_time, clear, calendar) = (
            saved.clone(),
            add.clone(),
            due.clone(),
            day_label.clone(),
            time.clone(),
            add_time.clone(),
            clear.clone(),
            calendar.clone(),
        );
        move |adding: bool| {
            let fields = saved.borrow().clone();
            let shown = due_day(fields.due_at);
            add.set_visible(shown.is_none() && !adding);
            due.set_visible(shown.is_some() || adding);
            day.set_label(&shown.map_or("Pick a Day".into(), |when| {
                when.format("%-d %b %Y").to_string()
            }));
            let at = due_time(fields.due_at, fields.due_has_time);
            time.set_visible(at.is_some());
            time.set_text(
                &at.map(|at| at.format("%H:%M").to_string())
                    .unwrap_or_default(),
            );
            add_time.set_visible(at.is_none() && shown.is_some() && !date_only);
            // With a time set, the first clear drops just the time.
            clear.set_tooltip_text(Some(if at.is_some() {
                "Clear Due Time"
            } else {
                "Clear Due Date"
            }));
            let pick = shown.unwrap_or_else(|| Local::now().date_naive());
            if let Ok(date) = glib::DateTime::from_local(
                pick.year(),
                pick.month() as i32,
                pick.day() as i32,
                0,
                0,
                0.0,
            ) {
                quiet.set(true);
                calendar.select_day(&date);
                quiet.set(false);
            }
        }
    };
    show(false);

    // A new due date or time saves at once, with what was typed so far.
    let set_due = {
        let (typed, store, show) = (typed.clone(), store.clone(), show.clone());
        move |at: i64, has_time: bool| {
            let mut fields = typed();
            fields.due_at = at;
            fields.due_has_time = has_time && at > 0;
            store(fields);
            show(false);
        }
    };
    add.connect_clicked({
        let (show, day) = (show.clone(), day.clone());
        move |_| {
            show(true);
            day.popup();
        }
    });
    popover.connect_closed({
        let show = show.clone();
        // Closed without a day picked, an added date goes away again.
        move |_| show(false)
    });
    let pick = {
        let (saved, set_due, popover) = (saved.clone(), set_due.clone(), popover.clone());
        move |calendar: &gtk::Calendar| {
            let date = calendar.date();
            let Some(picked) = NaiveDate::from_ymd_opt(
                date.year(),
                date.month() as u32,
                date.day_of_month() as u32,
            ) else {
                return;
            };
            let (at, has_time) = {
                let fields = saved.borrow();
                let time = due_time(fields.due_at, fields.due_has_time);
                (due_at(picked, time), time.is_some())
            };
            set_due(at, has_time);
            popover.popdown();
        }
    };
    calendar.connect_day_selected({
        let pick = pick.clone();
        move |calendar| {
            if !quiet.get() {
                pick(calendar)
            }
        }
    });
    // The calendar says nothing when the day it shows picked is clicked, as
    // today is when there is no due date yet: such a click picks it here.
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(move |click, _, x, y| {
        let Some(calendar) = click.widget().and_downcast::<gtk::Calendar>() else {
            return;
        };
        let selected = calendar
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|day| {
                day.has_css_class("day-number")
                    && !day.has_css_class("other-month")
                    && day.state_flags().contains(gtk::StateFlags::SELECTED)
            });
        if selected {
            let pick = pick.clone();
            glib::idle_add_local_once(move || pick(&calendar));
        }
    });
    calendar.add_controller(click);
    let save_time = {
        let (saved, set_due, show, time) =
            (saved.clone(), set_due.clone(), show.clone(), time.clone());
        move || {
            let (day, at) = {
                let fields = saved.borrow();
                (
                    due_day(fields.due_at),
                    due_time(fields.due_at, fields.due_has_time),
                )
            };
            match (day, parse_time(&time.text())) {
                (Some(day), Some(typed)) if Some(typed) != at => {
                    set_due(due_at(day, Some(typed)), true)
                }
                // A half-typed time goes back to the saved one.
                _ => show(false),
            }
        }
    };
    time.connect_activate({
        let save_time = save_time.clone();
        move |_| save_time()
    });
    // Set while a redraw moves the editor to a new row, which takes focus
    // from the time but is not the user leaving it.
    let moving = Rc::new(Cell::new(false));
    let leave = gtk::EventControllerFocus::new();
    leave.connect_leave({
        let (save_time, moving) = (save_time.clone(), moving.clone());
        move |_| {
            if !moving.get() {
                save_time()
            }
        }
    });
    time.add_controller(leave);
    add_time.connect_clicked({
        let (saved, set_due) = (saved.clone(), set_due.clone());
        move |_| {
            let day = due_day(saved.borrow().due_at);
            if let Some(day) = day {
                set_due(due_at(day, NaiveTime::from_hms_opt(9, 0, 0)), true);
            }
        }
    });
    clear.connect_clicked({
        let (saved, set_due, show) = (saved.clone(), set_due.clone(), show.clone());
        move |_| {
            let (day, has_time) = {
                let fields = saved.borrow();
                (due_day(fields.due_at), fields.due_has_time)
            };
            match day {
                Some(day) if has_time => set_due(due_at(day, None), false),
                Some(_) => set_due(0, false),
                None => show(false),
            }
        }
    });

    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bar.append(&spacer);
    let done = gtk::Button::with_label("Done");
    done.add_css_class("flat");
    done.add_css_class("task-done-button");
    done.connect_clicked({
        let finish = finish.clone();
        move |_| finish()
    });
    bar.append(&done);
    root.append(&bar);

    // Enter in the title, Esc anywhere, and Ctrl+Enter anywhere (through the
    // forms' shared handling, so Done is never made insensitive) finish, as
    // Done does; plain Enter in the details is a new line, as in Meron.
    crate::forms::submit_on_shortcut(&root, &done);
    title.connect_activate({
        let finish = finish.clone();
        move |_| finish()
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let finish = finish.clone();
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                finish();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    root.add_controller(keys);
    // Focused when first shown, not again when a redraw moves the editor.
    let shown = Cell::new(false);
    title.connect_map(move |title| {
        if shown.replace(true) {
            return;
        }
        let title = title.clone();
        glib::idle_add_local_once(move || {
            title.grab_focus_without_selecting();
            title.set_position(-1);
        });
    });
    Editor {
        widget: root,
        finish,
        finished,
        picker: popover,
        moving,
    }
}

/// An open editor: its widget, `finish` to save and close it, and the date
/// picker, which shows outside the row while open.
pub struct Editor {
    pub widget: gtk::Box,
    pub finish: Rc<dyn Fn()>,
    /// Set once `finish` has run, which it does once. Cleared, the editor is
    /// open again, for its task opened anew before a redraw took it away.
    pub finished: Rc<Cell<bool>>,
    pub picker: gtk::Popover,
    /// Set while a redraw moves the editor to the task's new row.
    pub moving: Rc<Cell<bool>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_typed_with_two_digit_minutes() {
        assert_eq!(parse_time("9:30"), NaiveTime::from_hms_opt(9, 30, 0));
        assert_eq!(parse_time(" 09:05 "), NaiveTime::from_hms_opt(9, 5, 0));
        assert_eq!(parse_time("23:59"), NaiveTime::from_hms_opt(23, 59, 0));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("9:5"), None);
        assert_eq!(parse_time("9"), None);
        assert_eq!(parse_time(""), None);
    }

    #[test]
    fn a_due_date_is_local_midnight_and_keeps_its_time() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let midnight = due_at(day, None);
        assert_eq!(due_day(midnight), Some(day));
        assert_eq!(due_time(midnight, false), None);
        let nine = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        let at = due_at(day, Some(nine));
        assert_eq!(due_day(at), Some(day));
        assert_eq!(due_time(at, true), Some(nine));
        // Without a time, a stored time of day is not shown.
        assert_eq!(due_time(at, false), None);
        assert_eq!(due_day(0), None);
    }
}
