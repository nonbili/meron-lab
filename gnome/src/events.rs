//! Making and changing events: the form an event is written in, whether a
//! change to a repeating one is to a single date or to all, deleting with a
//! way back, and calendar files, as in Meron.

use super::guests::Guests;
use super::i18n::{Msg, because, date, msg, t, tf};
use super::when::{When, local_of, on_day, unix_of};
use super::{Target, Window, ask, forms, repeat, str_of};
use adw::prelude::*;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const DAY: i64 = 86_400;

/// Before a timed event, in minutes; before an all-day one, in days.
pub const ALERT_MINUTES: [i64; 9] = [0, 5, 10, 15, 30, 60, 120, 1440, 2880];
pub const ALERT_DAYS: [i64; 4] = [0, 1, 2, 7];
/// The default that turns alerts off.
pub const NO_ALERT: i64 = -1;

/// A repeat the core didn't put into words: the calendar server's own.
const SERVER_REPEAT: &str = "custom";

/// How long before an event an alert comes, in words.
pub fn alert_label(lead: i64, all_day: bool) -> String {
    let some = |count: i64, key: &str| tf(key, &[("count", &count)]);
    match (all_day, lead) {
        (_, NO_ALERT) => t("calendar.alert.none").to_string(),
        (true, 0) => t("calendar.alert.allDayOnDay").to_string(),
        (true, 7) => t("calendar.alert.allDayWeek").to_string(),
        (true, days) => some(days, "calendar.alert.allDayDays"),
        (false, 0) => t("calendar.alert.atStart").to_string(),
        (false, lead) if lead % 1440 == 0 => some(lead / 1440, "calendar.alert.days"),
        (false, lead) if lead % 60 == 0 => some(lead / 60, "calendar.alert.hours"),
        (false, lead) => some(lead, "calendar.alert.minutes"),
    }
}

pub fn alert_leads(all_day: bool) -> &'static [i64] {
    if all_day { &ALERT_DAYS } else { &ALERT_MINUTES }
}

/// A calendar as a list names it: with its account, since two accounts can
/// each have a "Personal".
pub fn calendar_label(calendar: &Value) -> String {
    let (name, account) = (str_of(calendar, "name"), str_of(calendar, "account_name"));
    if account.is_empty() || account == name {
        name
    } else {
        format!("{name} ({account})")
    }
}

/// An event's fields as the form holds them. The end of an all-day one is
/// its last day here, and the day after it in the core.
#[derive(Clone, Debug, PartialEq)]
struct Fields {
    title: String,
    notes: String,
    location: String,
    all_day: bool,
    start: NaiveDateTime,
    end: NaiveDateTime,
    repeat: String,
    /// None follows the app's default; empty is no alert.
    alerts: Option<Vec<i64>>,
    calendar: String,
}

fn utc_day(unix: i64) -> NaiveDate {
    DateTime::from_timestamp(unix, 0)
        .unwrap_or_default()
        .date_naive()
}

fn utc_midnight(day: NaiveDate) -> i64 {
    day.and_time(NaiveTime::MIN).and_utc().timestamp()
}

/// The moment a day and time stand for; an hour on where a change of the
/// clocks skips them.
pub fn moment(at: NaiveDateTime) -> i64 {
    unix_of(at)
        .or_else(|| unix_of(at + Duration::hours(1)))
        .unwrap_or_else(|| at.and_utc().timestamp())
}

impl Fields {
    /// A new event starts at nine for an hour.
    fn new(day: NaiveDate, calendar: String) -> Fields {
        let start = on_day(day, 0, 9);
        Fields {
            title: String::new(),
            notes: String::new(),
            location: String::new(),
            all_day: false,
            start,
            end: start + Duration::hours(1),
            repeat: String::new(),
            alerts: None,
            calendar,
        }
    }

    fn of(item: &Value) -> Fields {
        let all_day = item["all_day"] == true;
        let start = item["start"].as_i64().unwrap_or(0);
        let end = item["end"].as_i64().unwrap_or(0).max(start);
        let repeat = str_of(item, "repeat");
        let custom = item["source"] == "event" && item["recurring"] == true && repeat.is_empty();
        let (start, end) = if all_day {
            let last = utc_day((end - DAY).max(start));
            // The hours it gets if it stops being all-day.
            (on_day(utc_day(start), 0, 9), on_day(last, 0, 10))
        } else {
            // The form has no seconds: with them, a time left alone would
            // look changed.
            let minute = |at: NaiveDateTime| at.with_second(0).unwrap_or(at);
            (minute(local_of(start)), minute(local_of(end)))
        };
        Fields {
            title: str_of(item, "title"),
            notes: str_of(item, "notes"),
            location: str_of(item, "location"),
            all_day,
            start,
            end,
            repeat: if custom {
                SERVER_REPEAT.to_string()
            } else {
                repeat
            },
            alerts: item["alerts"]
                .as_array()
                .map(|leads| leads.iter().filter_map(Value::as_i64).collect()),
            calendar: str_of(item, "calendar"),
        }
    }

    /// What the core is given.
    fn input(&self) -> Value {
        let (start, end) = if self.all_day {
            let (first, last) = (self.start.date(), self.end.date());
            (utc_midnight(first), utc_midnight(last.max(first)) + DAY)
        } else {
            let start = moment(self.start);
            (start, moment(self.end).max(start))
        };
        json!({
            "title": self.title.trim(),
            "notes": self.notes,
            "location": self.location.trim(),
            "all_day": self.all_day,
            "start": start,
            "end": end,
            "repeat": self.repeat,
            "alerts": self.alerts,
            "calendar": self.calendar,
        })
    }

    /// Where the end goes when the start moves to `to`: as long after it as
    /// before.
    fn end_from(&self, to: NaiveDateTime) -> NaiveDateTime {
        if self.all_day {
            return self.end + (to.date() - self.start.date());
        }
        local_of(moment(self.end) + moment(to) - moment(self.start))
    }
}

/// A moment's day in the zone a series counts its dates in: an IANA name, or
/// this computer's when empty.
fn day_in(unix: i64, zone: &str) -> NaiveDate {
    let there = (!zone.is_empty())
        .then(|| glib::TimeZone::from_identifier(Some(zone)))
        .flatten()
        .and_then(|zone| {
            glib::DateTime::from_unix_utc(unix)
                .ok()?
                .to_timezone(&zone)
                .ok()
        });
    match there {
        Some(at) => super::panels::date_of(&at),
        None => local_of(unix).date(),
    }
}

/// The first day of the series an event belongs to, as it will be saved. It
/// moves by as many days as the date open in the form has.
fn series_day(item: &Value, opened: &Fields, now: &Fields) -> NaiveDate {
    let Ok(first) = str_of(item, "series_date").parse::<NaiveDate>() else {
        return now.start.date();
    };
    let zone = str_of(item, "series_zone");
    let day_of = |fields: &Fields| {
        if fields.all_day {
            fields.start.date()
        } else {
            day_in(moment(fields.start), &zone)
        }
    };
    first + (day_of(now) - day_of(opened))
}

/// Whether a change to `opened` can be for a single date: its repeat, guests,
/// calendar and alerts are the series'. `series_changed` is whether either of
/// the first two was.
fn can_be_one_date(opened: &Fields, now: &Fields, series_changed: bool) -> bool {
    !series_changed && opened.calendar == now.calendar && opened.alerts == now.alerts
}

/// The web addresses in a text, as an invitation's meeting link.
pub fn links(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "<>\"".contains(c)) {
        let Some(at) = word.find("https://").or_else(|| word.find("http://")) else {
            continue;
        };
        let link = word[at..].trim_end_matches(['.', ',', ';', ':', ')', ']', '!', '?', '\'']);
        if link.len() > "https://".len() && !found.iter().any(|known| known == link) {
            found.push(link.to_string());
        }
    }
    found
}

/// Add a row to open, or copy, each of the first links in an event's text.
pub fn link_rows(w: &Rc<Window>, group: &adw::PreferencesGroup, text: &str) {
    for link in links(text).into_iter().take(3) {
        let row = adw::ActionRow::builder()
            .title(t("chat.actions.openLink"))
            .subtitle(&link)
            .use_markup(false)
            .subtitle_lines(1)
            .activatable(true)
            .build();
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(t("chat.actions.copyLinkAddress"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let (shown, copied) = (Rc::downgrade(w), link.clone());
        copy.connect_clicked(move |copy| {
            copy.clipboard().set_text(&copied);
            if let Some(w) = shown.upgrade() {
                w.say(t("common.copied"));
            }
        });
        row.add_suffix(&copy);
        row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        let w = w.clone();
        row.connect_activated(move |_| super::open_uri(&w.window, &link));
        group.add(&row);
    }
}

/// When an event is, in one line.
pub fn span(start: i64, end: i64, all_day: bool) -> String {
    if all_day {
        let (first, last) = (utc_day(start), utc_day((end - DAY).max(start)));
        let first_text = date(first, "%a, %-d %b %Y");
        return if last > first {
            format!("{first_text} – {}", date(last, "%a, %-d %b %Y"))
        } else {
            first_text.to_string()
        };
    }
    let (from, to) = (local_of(start), local_of(end));
    let from_text = date(from, "%a, %-d %b %Y, %H:%M");
    if to <= from {
        from_text.to_string()
    } else if to.date() == from.date() {
        format!("{from_text} – {}", super::region::time(to.time()))
    } else {
        format!("{from_text} – {}", date(to, "%a, %-d %b %Y, %H:%M"))
    }
}

/// The two rows choosing an event's alerts.
struct Alerts {
    first: adw::ComboRow,
    second: adw::ComboRow,
    /// The defaults, for timed and for all-day events.
    defaults: (i64, i64),
    all_day: Cell<bool>,
    firsts: RefCell<Vec<Option<i64>>>,
    seconds: RefCell<Vec<i64>>,
    quiet: Cell<bool>,
}

impl Alerts {
    fn new(defaults: (i64, i64), all_day: bool, now: &Option<Vec<i64>>) -> Rc<Alerts> {
        let this = Rc::new(Alerts {
            first: adw::ComboRow::builder()
                .title(t("calendar.alert.label"))
                .use_subtitle(true)
                .build(),
            second: adw::ComboRow::builder()
                .title(t("calendar.alert.second"))
                .use_subtitle(true)
                .build(),
            defaults,
            all_day: Cell::new(all_day),
            firsts: RefCell::default(),
            seconds: RefCell::default(),
            quiet: Cell::new(false),
        });
        this.set(all_day, now);
        let weak = Rc::downgrade(&this);
        this.first.connect_selected_notify(move |_| {
            if let Some(this) = weak.upgrade().filter(|this| !this.quiet.get()) {
                let second = this.second_lead();
                this.offer_seconds(second);
            }
        });
        this
    }

    /// Offer the leads of an event of this kind, with `now` picked.
    fn set(&self, all_day: bool, now: &Option<Vec<i64>>) {
        self.quiet.set(true);
        self.all_day.set(all_day);
        let default = if all_day {
            self.defaults.1
        } else {
            self.defaults.0
        };
        let picked = now
            .as_ref()
            .map(|leads| leads.first().copied().unwrap_or(NO_ALERT));
        let mut firsts = vec![None, Some(NO_ALERT)];
        firsts.extend(alert_leads(all_day).iter().copied().map(Some));
        // One set elsewhere may be any number.
        if !firsts.contains(&picked) {
            firsts.push(picked);
        }
        let names: Vec<String> = firsts
            .iter()
            .map(|lead| match lead {
                None => tf(
                    "calendar.alert.default",
                    &[("value", &alert_label(default, all_day))],
                ),
                Some(lead) => alert_label(*lead, all_day),
            })
            .collect();
        show_choices(&self.first, &names);
        self.first
            .set_selected(firsts.iter().position(|lead| *lead == picked).unwrap_or(0) as u32);
        self.firsts.replace(firsts);
        let second = now.as_ref().and_then(|leads| leads.get(1).copied());
        self.offer_seconds(second.unwrap_or(NO_ALERT));
        self.quiet.set(false);
    }

    fn offer_seconds(&self, picked: i64) {
        let all_day = self.all_day.get();
        let first = self.first_lead();
        let mut leads = vec![NO_ALERT];
        leads.extend(
            alert_leads(all_day)
                .iter()
                .filter(|lead| Some(**lead) != first),
        );
        if !leads.contains(&picked) && Some(picked) != first {
            leads.push(picked);
        }
        let names: Vec<String> = leads
            .iter()
            .map(|lead| alert_label(*lead, all_day))
            .collect();
        show_choices(&self.second, &names);
        self.second
            .set_selected(leads.iter().position(|lead| *lead == picked).unwrap_or(0) as u32);
        self.seconds.replace(leads);
        self.second
            .set_visible(first.is_some_and(|lead| lead != NO_ALERT));
    }

    fn first_lead(&self) -> Option<i64> {
        self.firsts
            .borrow()
            .get(self.first.selected() as usize)
            .copied()
            .flatten()
    }

    fn second_lead(&self) -> i64 {
        self.seconds
            .borrow()
            .get(self.second.selected() as usize)
            .copied()
            .unwrap_or(NO_ALERT)
    }

    fn get(&self) -> Option<Vec<i64>> {
        let first = self.first_lead()?;
        let mut leads = vec![first, self.second_lead()];
        if first == NO_ALERT {
            leads.clear();
        }
        leads.retain(|lead| *lead != NO_ALERT);
        Some(leads)
    }
}

fn show_choices(row: &adw::ComboRow, names: &[String]) {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&names)));
}

/// An open form: its rows, and what it was opened on.
struct Form {
    w: Rc<Window>,
    dialog: glib::WeakRef<adw::Dialog>,
    /// Null for a new event.
    item: Value,
    opened: Fields,
    title: adw::EntryRow,
    calendar: adw::ComboRow,
    calendars: Vec<String>,
    /// None where whom it invites is not the user's to choose.
    guests: Option<Rc<Guests>>,
    all_day: adw::SwitchRow,
    start: When,
    end: When,
    repeat: adw::ComboRow,
    repeats: RefCell<Vec<String>>,
    /// What a repeat chosen here comes to, below it.
    comes_to: adw::ActionRow,
    /// The repeat last chosen, and the first day it was chosen for: a move
    /// of the start moves that one, so moving back restores it exactly.
    chosen: RefCell<(String, NaiveDate)>,
    /// How many days the repeat chosen moved the start to a date of its own,
    /// and where to: that is undone when another is chosen, unless the start
    /// was moved since.
    placed: Cell<(i64, NaiveDate)>,
    alerts: Rc<Alerts>,
    location: adw::EntryRow,
    notes: gtk::TextBuffer,
    /// The start as last seen, which the end keeps its distance from.
    started: Cell<NaiveDateTime>,
    /// The end was put on the next day for its time.
    past_midnight: Cell<bool>,
    quiet: Cell<bool>,
}

impl Form {
    /// The fields as they stand. None while a time isn't one.
    fn fields(&self) -> Option<Fields> {
        let all_day = self.all_day.is_active();
        // An all-day event has no use for the hours, right or wrong.
        let at = |when: &When, hour| match when.get() {
            Some(at) => Some(at),
            None if all_day => Some(on_day(when.day(), 0, hour)),
            None => None,
        };
        Some(Fields {
            title: self.title.text().to_string(),
            notes: self
                .notes
                .text(&self.notes.start_iter(), &self.notes.end_iter(), false)
                .to_string(),
            location: self.location.text().to_string(),
            all_day,
            start: at(&self.start, 9)?,
            end: at(&self.end, 10)?,
            repeat: self.picked_repeat(),
            alerts: self.alerts.get(),
            calendar: self
                .calendars
                .get(self.calendar.selected() as usize)
                .cloned()
                .unwrap_or_else(|| self.opened.calendar.clone()),
        })
    }

    fn picked_repeat(&self) -> String {
        let repeats = self.repeats.borrow();
        let picked = repeats.get(self.repeat.selected() as usize);
        picked.cloned().unwrap_or_default()
    }

    fn first_day(&self) -> NaiveDate {
        match self.fields() {
            Some(now) => series_day(&self.item, &self.opened, &now),
            None => self.start.day(),
        }
    }

    /// Offer the plain repeats, the event's own, the one picked, and making
    /// another.
    fn offer_repeats(&self, picked: &str) {
        let mut values: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for (value, name) in repeat::PLAIN {
            values.push(value.to_string());
            names.push(name.to_string());
        }
        if repeat::is_beyond(&self.opened.repeat) {
            values.push(self.opened.repeat.clone());
            names.push(
                if self.opened.calendar.is_empty() {
                    t("calendar.repeat.custom")
                } else {
                    t("calendar.repeat.serverRule")
                }
                .to_string(),
            );
        }
        // As picked before, unless the start has left its days since.
        let (chosen, from) = self.chosen.borrow().clone();
        let fits = repeat::align(&chosen, from, self.first_day()) == chosen;
        for value in [fits.then_some(chosen.as_str()), Some(picked)]
            .into_iter()
            .flatten()
        {
            if !values.iter().any(|known| known == value)
                && let Some(rule) = repeat::parse(value)
            {
                values.push(value.to_string());
                names.push(repeat::describe(&rule));
            }
        }
        names.push(t("calendar.repeat.custom").to_string());
        let at = values.iter().position(|value| value == picked).unwrap_or(0);
        self.quiet.set(true);
        self.repeats.replace(values);
        show_choices(&self.repeat, &names);
        self.repeat.set_selected(at as u32);
        self.quiet.set(false);
        self.show_repeat();
    }

    /// Say what the repeat comes to. A saved one's dates are in the calendar
    /// already, without those skipped or moved on their own.
    fn show_repeat(&self) {
        let picked = self.picked_repeat();
        let rule = Some(&picked)
            .filter(|picked| self.item.is_null() || **picked != self.opened.repeat)
            .and_then(|picked| repeat::parse(picked));
        self.comes_to.set_visible(rule.is_some());
        if let Some(rule) = rule {
            self.comes_to
                .set_subtitle(&repeat::preview(&rule, self.first_day()));
        }
    }

    /// The first day without what the repeat chosen moved it by.
    fn own_first_day(&self) -> NaiveDate {
        let (days, to) = self.placed.get();
        let moved = if self.start.day() == to { days } else { 0 };
        self.first_day() - Duration::days(moved)
    }

    /// Choose a repeat for a series that starts on `starts`, which the start
    /// moves to.
    fn choose_repeat(&self, value: &str, starts: NaiveDate) {
        let days = (starts - self.own_first_day()).num_days();
        let moves = starts - self.first_day();
        self.chosen.replace((value.to_string(), starts));
        let day = self.start.day() + moves;
        self.placed.set((days, day));
        if moves != Duration::zero() {
            self.start.set_day(day);
            self.start_moved();
        }
    }

    /// Choose one of the repeats offered, from its first date on.
    fn pick_repeat(&self, value: &str) {
        let own = self.own_first_day();
        // The event's own stays where it is, whatever its rule says.
        let starts = repeat::parse(value)
            .filter(|_| value != self.opened.repeat)
            .and_then(|rule| rule.first_date(own));
        self.choose_repeat(value, starts.unwrap_or(own));
        self.show_repeat();
    }

    fn customize_repeat(self: &Rc<Self>) {
        // Moved along with the start, as the row shows it.
        let (chosen, from) = self.chosen.borrow().clone();
        let before = repeat::align(&chosen, from, self.first_day());
        self.offer_repeats(&before);
        let Some(dialog) = self.dialog.upgrade() else {
            return;
        };
        // The server's own can't be opened: one is made afresh.
        let from = if before == SERVER_REPEAT { "" } else { &before };
        let weak = Rc::downgrade(self);
        repeat::customize(&dialog, from, self.own_first_day(), move |made, starts| {
            if let Some(form) = weak.upgrade() {
                form.choose_repeat(&made, starts);
                form.offer_repeats(&made);
            }
        });
    }

    /// The end changed: one earlier in the day than the start is of the next
    /// day, as of a party from 22:00 to 01:00, until it is later again.
    fn end_moved(&self) {
        if self.quiet.get() {
            return;
        }
        let Some(now) = self.fields().filter(|now| !now.all_day) else {
            return;
        };
        let (start, end) = (now.start, now.end);
        let next = start.date() + chrono::Duration::days(1);
        if end.date() == start.date() && end < start {
            self.past_midnight.set(true);
            self.end.set_day(next);
        } else if self.past_midnight.get() && end.date() == next && end.time() >= start.time() {
            // On the way to another time, as "1:00" is to "11:00".
            self.past_midnight.set(false);
            self.end.set_day(start.date());
        }
    }

    /// The start changed: the end goes along, and so does the repeat.
    fn start_moved(&self) {
        let Some(now) = self.fields() else { return };
        if now.start != self.started.get() {
            let before = Fields {
                start: self.started.replace(now.start),
                ..now.clone()
            };
            self.quiet.set(true);
            self.end.set(before.end_from(now.start));
            self.quiet.set(false);
        }
        let (chosen, from) = self.chosen.borrow().clone();
        let to = series_day(&self.item, &self.opened, &now);
        if !chosen.is_empty() && !repeat::is_plain(&chosen) && chosen != SERVER_REPEAT {
            let moved = repeat::align(&chosen, from, to);
            if moved != self.picked_repeat() {
                self.offer_repeats(&moved);
            }
        }
        self.show_repeat();
    }

    async fn save(self: Rc<Self>) -> Result<(), String> {
        let now = self.fields().ok_or(t("calendar.timeFormat"))?;
        let mut params = now.input();
        // Left out unless they were changed: a saved list is one to mail.
        let guests = self.guests.as_ref().and_then(|guests| guests.to_save());
        let invites = guests.is_some();
        if let Some((guests, send_from)) = guests {
            params["guests"] = json!(guests);
            params["send_from"] = json!(send_from);
        }
        if self.item.is_null() {
            if !self.w.takes_new_events(&now.calendar) {
                return Err(t("calendar.defaultUnavailable").to_string());
            }
            self.w.core.call("calendar.create", params).await?;
            self.w.remember_calendar(now.calendar).await;
            self.w.calendar_changed();
            return Ok(());
        }
        let chosen = self.chosen.borrow().0 != self.opened.repeat;
        let one = if can_be_one_date(&self.opened, &now, chosen || invites) {
            let Some(dialog) = self.dialog.upgrade() else {
                return Ok(());
            };
            match only_this_date(&dialog, &self.item, msg("calendar.scope.change")).await {
                Some(one) => one,
                // Backed out: the form stays as it is.
                None => return Err(String::new()),
            }
        } else {
            false
        };
        params["event_id"] = self.item["id"].clone();
        if one {
            params["recurrence_id"] = self.item["occurrence"].clone();
        } else {
            let mut original = self.opened.input();
            if self.item["recurring"] == true {
                // Counted from where the rule puts this date, even if this
                // one was moved on its own.
                // A repeat chosen here was placed by the date shown.
                let from = match &self.item["occurrence"] {
                    Value::Null => &self.item["start"],
                    _ if chosen => &self.item["start"],
                    occurrence => occurrence,
                };
                params["occurrence_start"] = from.clone();
                original["occurrence_start"] = from.clone();
            }
            params["original"] = original;
        }
        self.w.core.call("calendar.update", params).await?;
        self.w.calendar_changed();
        Ok(())
    }
}

/// Whether a change is to one date of a repeating event alone (true) or to
/// all of them. None when backed out of. An event with no dates of its own is
/// changed as a whole, unasked.
pub async fn only_this_date(
    parent: &impl IsA<gtk::Widget>,
    item: &Value,
    asked: Msg,
) -> Option<bool> {
    let own = item["source"] == "event" && item["recurring"] == true;
    if !own || !item["occurrence"].is_i64() {
        return Some(false);
    }
    let ask = adw::AlertDialog::new(Some(t("calendar.scope.title")), Some(asked.t()));
    ask.add_responses(&[
        ("cancel", t("buttons.cancel")),
        ("all", t("calendar.scope.all")),
        ("one", t("calendar.scope.this")),
    ]);
    ask.set_close_response("cancel");
    match ask.choose_future(Some(parent)).await.as_str() {
        "one" => Some(true),
        "all" => Some(false),
        _ => None,
    }
}

impl Window {
    /// Events changed, here or elsewhere: whichever calendar is shown reads
    /// them again.
    pub fn calendar_changed(self: &Rc<Self>) {
        if self.on_calendar() {
            self.load_full_calendar();
        } else if self.panel() == "calendar" {
            self.clone().load_calendar_panel();
        }
    }

    /// What pressing something on the calendar does: a task shows in its
    /// list, an event its details.
    pub fn open_calendar_item(self: &Rc<Self>, item: &Value) {
        if item["source"] == "task" {
            self.show_task(&str_of(item, "list_id"), &str_of(item, "id"));
        } else {
            self.show_event(item.clone());
        }
    }

    /// A new event, on the day picked in the calendar shown.
    pub fn new_event(self: &Rc<Self>, day: Option<NaiveDate>) {
        let day = day.unwrap_or_else(|| self.picked_day());
        self.start_event(move |calendar| Fields::new(day, calendar));
    }

    /// A new event on `day` from `hour`, or for the whole day.
    pub fn new_event_at(self: &Rc<Self>, day: NaiveDate, hour: Option<u32>) {
        self.start_event(move |calendar| {
            let mut fields = Fields::new(day, calendar);
            match hour {
                Some(hour) => {
                    // Past an hour that a change of the clocks skips.
                    fields.start = local_of(moment(on_day(day, 0, hour)));
                    fields.end = fields.start + Duration::hours(1);
                }
                None => fields.all_day = true,
            }
            fields
        });
    }

    fn start_event(self: &Rc<Self>, fields: impl FnOnce(String) -> Fields + 'static) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_calendars().await;
            let calendar = w.calendar_for_new();
            w.event_form(Value::Null, fields(calendar)).await;
        });
    }

    pub fn edit_event(self: &Rc<Self>, item: Value) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_calendars().await;
            let fields = Fields::of(&item);
            w.event_form(item, fields).await;
        });
    }

    /// How long before an event the usual alert comes: a timed one, and one
    /// for the whole day.
    pub async fn alert_defaults(&self) -> (i64, i64) {
        let wanted = json!({ "keys": ["reminder_lead_minutes", "reminder_all_day_days"] });
        let prefs = self.core.call("app.prefsGet", wanted).await;
        let prefs = prefs.unwrap_or_default();
        let default = |key: &str, usual: i64| prefs["prefs"][key].as_i64().unwrap_or(usual);
        (
            default("reminder_lead_minutes", 10),
            default("reminder_all_day_days", 0),
        )
    }

    async fn event_form(self: Rc<Self>, item: Value, opened: Fields) {
        let defaults = self.alert_defaults().await;
        // An invitation is its organizer's: only its notes, alerts and
        // calendar are the user's to change.
        let invite = item["source"] == "invite";
        let calendars = self.panels.calendars.borrow().clone();
        let synced = calendars
            .iter()
            .find(|calendar| str_of(calendar, "id") == opened.calendar);
        let read_only =
            !item.is_null() && synced.is_some_and(|calendar| calendar["writable"] != true);

        let title = adw::EntryRow::builder()
            .title(t("calendar.fields.title"))
            .text(&opened.title)
            .activates_default(true)
            .build();
        let location = adw::EntryRow::builder()
            .title(t("calendar.fields.location"))
            .text(&opened.location)
            .build();

        // The server's own repeat can't be kept on this computer.
        let stays = !invite && !opened.calendar.is_empty() && opened.repeat == SERVER_REPEAT;
        let mut ids = Vec::new();
        let mut names = Vec::new();
        // The default calendar was removed or made read-only since: another is
        // asked for, not picked unseen.
        let gone = item.is_null() && !self.takes_new_events(&opened.calendar);
        if gone {
            ids.push(opened.calendar.clone());
            names.push(t("calendar.chooseCalendar").to_string());
        }
        // Turned off, this computer's is offered only to an event in it.
        let local = self.uses_local_calendar() || (!item.is_null() && opened.calendar.is_empty());
        if local && !stays {
            ids.push(String::new());
            names.push(self.kept_here().to_string());
        }
        for calendar in &calendars {
            if calendar["writable"] == true || (!gone && str_of(calendar, "id") == opened.calendar)
            {
                ids.push(str_of(calendar, "id"));
                names.push(calendar_label(calendar));
            }
        }
        let calendar = adw::ComboRow::builder().title(t("calendar.title")).build();
        if gone {
            calendar.set_subtitle(t("calendar.defaultUnavailable"));
            calendar.connect_selected_notify(|row| {
                row.set_subtitle(match row.selected() {
                    0 => t("calendar.defaultUnavailable"),
                    _ => "",
                });
            });
        }
        show_choices(&calendar, &names);
        let at = ids.iter().position(|id| *id == opened.calendar);
        calendar.set_selected(at.unwrap_or(0) as u32);
        // One date of an invitation's series stays on this computer, and so
        // does an invitation not answered yet: answering files it.
        calendar.set_visible(
            (ids.len() > 1 || gone)
                && item["invite_occurrence"] != true
                && item["response"] != "needs-action",
        );

        let all_day = adw::SwitchRow::builder()
            .title(t("invite.allDay"))
            .active(opened.all_day)
            .build();
        let (start, end) = (
            When::new(t("calendar.fields.starts"), opened.start),
            When::new(t("calendar.fields.ends"), opened.end),
        );
        start.set_timed(!opened.all_day);
        end.set_timed(!opened.all_day);
        let repeat = adw::ComboRow::builder()
            .title(t("calendar.fields.repeat"))
            .use_subtitle(true)
            .build();
        let comes_to = adw::ActionRow::builder()
            .use_markup(false)
            .activatable(false)
            .visible(false)
            .build();
        let alerts_all_day = match item["alerts_all_day"].as_bool() {
            Some(all_day) if invite => all_day,
            _ => opened.all_day,
        };
        let alerts = Alerts::new(defaults, alerts_all_day, &opened.alerts);
        let notes = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(12)
            .bottom_margin(12)
            .left_margin(12)
            .right_margin(12)
            .accepts_tab(false)
            .editable(!read_only)
            .build();
        notes.add_css_class("compose-body");
        notes.buffer().set_text(&opened.notes);
        notes.update_property(&[gtk::accessible::Property::Label(t("contacts.notes"))]);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(90)
            .max_content_height(220)
            .propagate_natural_height(true)
            .child(&notes)
            .css_classes(["card"])
            .build();

        let what = adw::PreferencesGroup::new();
        let when = adw::PreferencesGroup::new();
        if invite {
            let (from, to) = (item["start"].as_i64(), item["end"].as_i64());
            let mut lines = vec![span(from.unwrap_or(0), to.unwrap_or(0), opened.all_day)];
            if !opened.location.is_empty() {
                lines.push(opened.location.clone());
            }
            lines.extend(
                match str_of(&item, "response").as_str() {
                    "accepted" => Some(t("invite.youAccepted")),
                    "tentative" => Some(t("invite.youTentative")),
                    "needs-action" => Some(t("invite.notAnswered")),
                    _ => None,
                }
                .map(String::from),
            );
            what.add(
                &adw::ActionRow::builder()
                    .title(&opened.title)
                    .subtitle(lines.join("\n"))
                    .use_markup(false)
                    .subtitle_selectable(true)
                    .build(),
            );
            what.add(&calendar);
        } else {
            what.add(&title);
            what.add(&location);
            what.add(&calendar);
            when.add(&all_day);
            when.add(start.row());
            when.add(end.row());
            when.add(&repeat);
            when.add(&comes_to);
        }
        link_rows(
            &self,
            &what,
            &format!("{} {}", opened.location, opened.notes),
        );
        when.add(&alerts.first);
        when.add(&alerts.second);
        let guests = if read_only {
            None
        } else {
            Guests::read(&self, &item, &opened.calendar).await
        };
        let noted = adw::PreferencesGroup::builder()
            .title(t("contacts.notes"))
            .build();
        noted.add(&scroll);
        let more = adw::PreferencesGroup::new();
        for (row, editable) in [
            (title.upcast_ref::<gtk::Widget>(), true),
            (location.upcast_ref(), true),
            (calendar.upcast_ref(), true),
            (when.upcast_ref(), true),
        ] {
            row.set_sensitive(editable && !read_only);
        }

        let mut groups = vec![&what, &when];
        groups.extend(guests.as_ref().map(|guests| &guests.group));
        groups.extend([&noted, &more]);

        let form: Rc<RefCell<Option<Rc<Form>>>> = Rc::default();
        let saving = form.clone();
        let (dialog, done) = super::feeds::form(
            if item.is_null() {
                t("calendar.newEvent")
            } else if invite || read_only {
                t("calendar.scope.this")
            } else {
                t("calendar.editEvent")
            },
            t("buttons.save"),
            &groups,
            move || {
                let form = saving.borrow().clone();
                async move {
                    match form {
                        Some(form) => form.save().await,
                        None => Ok(()),
                    }
                }
            },
        );
        done.set_visible(!read_only);
        dialog.set_content_height(640);
        forms::submit_on_shortcut(&dialog, &done);
        dialog.set_default_widget(Some(&done));
        let opened_day = opened.start.date();
        let first = str_of(&item, "series_date").parse().unwrap_or(opened_day);
        let this = Rc::new(Form {
            w: self.clone(),
            dialog: dialog.downgrade(),
            chosen: RefCell::new((opened.repeat.clone(), first)),
            started: Cell::new(opened.start),
            past_midnight: Cell::new(false),
            item: item.clone(),
            opened,
            title: title.clone(),
            calendar,
            calendars: ids,
            guests,
            all_day: all_day.clone(),
            start: start.clone(),
            end: end.clone(),
            repeat: repeat.clone(),
            repeats: RefCell::default(),
            comes_to,
            placed: Cell::new((0, opened_day)),
            alerts,
            location,
            notes: notes.buffer(),
            quiet: Cell::new(false),
        });
        this.offer_repeats(&this.opened.repeat);
        form.replace(Some(this.clone()));

        let weak = Rc::downgrade(&this);
        // Whether the end was a midnight, before it stood for a whole day.
        let midnight = Cell::new(false);
        all_day.connect_active_notify(move |row| {
            let Some(form) = weak.upgrade() else { return };
            let all_day = row.is_active();
            let minute = Duration::minutes(1);
            // One up to midnight has nothing of the day that starts then.
            let end = if all_day {
                let last = form.start.get().zip(form.end.get());
                let last = last
                    .filter(|(start, end)| end.time() == NaiveTime::MIN && end > start)
                    .map(|(_, end)| end - minute);
                midnight.set(last.is_some());
                last
            } else if midnight.take() {
                // The one after the last day, which may be another by now.
                let end = form.end.get().map(|end| end + minute);
                end.filter(|end| end.time() == NaiveTime::MIN)
            } else {
                None
            };
            if let Some(end) = end {
                form.quiet.set(true);
                form.end.set(end);
                form.quiet.set(false);
            }
            form.start.set_timed(!all_day);
            form.end.set_timed(!all_day);
            // Leads count minutes for one kind and days for the other, so
            // they start over.
            form.alerts.set(all_day, &None);
            form.start_moved();
        });
        let weak = Rc::downgrade(&this);
        this.calendar.connect_selected_notify(move |calendar| {
            let Some(form) = weak.upgrade() else { return };
            let picked = form.calendars.get(calendar.selected() as usize);
            if let (Some(guests), Some(picked)) = (&form.guests, picked) {
                guests.set_calendar(picked);
            }
        });
        let weak = Rc::downgrade(&this);
        start.connect_changed(move || {
            if let Some(form) = weak.upgrade() {
                form.start_moved();
            }
        });
        let weak = Rc::downgrade(&this);
        end.connect_changed(move || {
            if let Some(form) = weak.upgrade() {
                form.end_moved();
            }
        });
        let weak = Rc::downgrade(&this);
        repeat.connect_selected_notify(move |row| {
            let Some(form) = weak.upgrade().filter(|form| !form.quiet.get()) else {
                return;
            };
            let value = form.repeats.borrow().get(row.selected() as usize).cloned();
            if let Some(value) = value {
                form.pick_repeat(&value);
                return;
            }
            // "Custom…": the rule before stays until another is made. The
            // list is still taking the click, and crashes if its choices are
            // replaced under it.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(form) = weak.upgrade() {
                    form.customize_repeat();
                }
            });
        });

        self.event_actions(&more, &item, read_only, &dialog);
        // The form goes with its dialog.
        dialog.connect_closed(move |_| {
            form.take();
        });
        dialog.present(Some(&self.window));
        if item.is_null() {
            title.grab_focus();
        }
    }

    /// What else can be done with an event: its mail, a file of it, and
    /// deleting it.
    pub fn event_actions(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        item: &Value,
        read_only: bool,
        dialog: &adw::Dialog,
    ) {
        if item.is_null() {
            group.set_visible(false);
            return;
        }
        let row = |title: &str| {
            let row = adw::ButtonRow::builder().title(title).build();
            group.add(&row);
            row
        };
        let thread = str_of(item, "thread_id");
        if !thread.is_empty() {
            let (w, title, dialog) = (self.clone(), str_of(item, "title"), dialog.downgrade());
            row(t("calendar.openMail")).connect_activated(move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
                if w.on_calendar() {
                    w.leave_full_calendar();
                }
                let thread = json!({ "thread_id": thread, "subject": title, "from_name": title });
                w.clone().open_thread(thread, Target::NewTab);
            });
        }
        if self.core.offers("calendar.exportIcs") {
            let (w, id, title) = (self.clone(), str_of(item, "id"), str_of(item, "title"));
            row(if item["recurring"] == true {
                t("calendar.file.exportSeries")
            } else {
                t("calendar.file.exportEvent")
            })
            .connect_activated(move |_| {
                w.export_calendar(json!({ "event_id": id }), title.clone());
            });
        }
        if read_only {
            return;
        }
        let delete = row(if item["source"] == "invite" {
            t("calendar.removeFromCalendar")
        } else {
            t("buttons.delete")
        });
        delete.add_css_class("destructive-action");
        let (w, item, dialog) = (self.clone(), item.clone(), dialog.downgrade());
        delete.connect_activated(move |_| {
            let (w, item, dialog) = (w.clone(), item.clone(), dialog.clone());
            glib::spawn_future_local(async move {
                let Some(dialog) = dialog.upgrade() else {
                    return;
                };
                let Some(one) = only_this_date(&dialog, &item, msg("calendar.scope.delete")).await
                else {
                    return;
                };
                dialog.force_close();
                w.delete_event(&item, one).await;
            });
        });
    }

    async fn delete_event(self: &Rc<Self>, item: &Value, only_this: bool) {
        let mut params = json!({ "event_id": item["id"] });
        if only_this {
            params["recurrence_id"] = item["occurrence"].clone();
        }
        let gone = match self.core.call("calendar.delete", params).await {
            Ok(gone) => gone,
            Err(err) => {
                self.say(&because(t("notification.deleteFailed"), &err));
                return;
            }
        };
        self.calendar_changed();
        let toast = adw::Toast::new(t("calendar.eventDeleted"));
        let restore = gone["restore"].clone();
        if !restore.is_null() {
            toast.set_button_label(Some(t("buttons.undo")));
            let w = self.clone();
            toast.connect_button_clicked(move |_| {
                let (w, restore) = (w.clone(), restore.clone());
                glib::spawn_future_local(async move {
                    let params = json!({ "restore": restore });
                    if let Err(err) = w.core.call("calendar.restore", params).await {
                        w.say(&because(t("notification.undoFailed"), &err));
                    }
                    w.calendar_changed();
                });
            });
        }
        self.toasts.add_toast(toast);
    }

    /// Save a calendar, or an event of one, as a file.
    fn export_calendar(self: &Rc<Self>, params: Value, name: String) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let made = match w.core.call("calendar.exportIcs", params).await {
                Ok(made) => made,
                Err(err) => {
                    w.say(&because(t("calendar.file.failed"), &err));
                    return;
                }
            };
            let name = ask::file_name(&name, "ics");
            let Some(path) = ask::save_as(&w.window, t("calendar.file.exportTitle"), &name).await
            else {
                return;
            };
            let data = str_of(&made, "ics").into_bytes();
            match ask::write_file(&path, data, false).await {
                Ok(()) => w.say(t("calendar.file.exported")),
                Err(err) => w.say(&because(t("calendar.file.failed"), &err)),
            }
        });
    }

    /// Pick a calendar and save it as a file.
    pub fn export_some_calendar(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            w.read_calendars().await;
            let mut ids = Vec::new();
            let mut names = Vec::new();
            if w.uses_local_calendar() {
                ids.push(String::new());
                names.push(w.kept_here().to_string());
            }
            for calendar in w.panels.calendars.borrow().iter() {
                ids.push(str_of(calendar, "id"));
                names.push(calendar_label(calendar));
            }
            let picked = if ids.len() == 1 {
                Some(0)
            } else {
                ask::choose(
                    &w.front(),
                    t("calendar.file.exportTitle"),
                    "",
                    &names,
                    Some(0),
                    t("common.export"),
                )
                .await
            };
            if let Some(at) = picked {
                w.export_calendar(json!({ "calendar": ids[at] }), names[at].clone());
            }
        });
    }

    /// Read a calendar file, say what is in it, and add it.
    pub fn import_calendar(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let picked = ask::open_file(
                &w.window,
                t("calendar.file.importTitle"),
                t("calendar.calendars"),
                &["ics", "ical"],
            )
            .await;
            if let Some(path) = picked
                && let Err(err) = w.import_ics(&path).await
            {
                w.say(&because(t("calendar.file.failed"), &err));
            }
        });
    }

    async fn import_ics(self: &Rc<Self>, path: &std::path::Path) -> Result<(), String> {
        let ics = ask::read_text(path).await?;
        self.read_calendars().await;
        let (ids, names) = self.calendars_to_write();
        let usual = self.calendar_for_new();
        let usual = ids.iter().position(|id| *id == usual).unwrap_or(0);
        let into = if ids.len() < 2 {
            usual
        } else {
            let front = self.front();
            let picked = ask::choose(
                &front,
                t("calendar.file.importTitle"),
                "",
                &names,
                Some(usual),
                t("profiles.continue"),
            );
            match picked.await {
                Some(picked) => picked,
                None => return Ok(()),
            }
        };
        let params = json!({ "ics": ics, "calendar": ids[into] });
        let found = self
            .core
            .call("calendar.previewImport", params.clone())
            .await?;
        let count = |answer: &Value, key: &str| answer[key].as_i64().unwrap_or(0);
        let said = |answer: &Value, key: &str| {
            tf(
                key,
                &[
                    ("imported", &count(answer, "imported")),
                    ("calendar", &names[into]),
                    ("duplicates", &count(answer, "duplicates")),
                    ("skipped", &count(answer, "skipped")),
                ],
            )
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if count(&found, "imported") == 0 {
            self.say(&said(&found, "calendar.file.imported"));
            return Ok(());
        }
        let body = format!(
            "{name}

{}",
            said(&found, "calendar.file.preview")
        );
        if !ask::confirm(
            &self.front(),
            t("calendar.file.importTitle"),
            &body,
            t("common.import"),
            false,
        )
        .await
        {
            return Ok(());
        }
        let done = self.core.call("calendar.importIcs", params).await?;
        self.calendar_changed();
        self.say(&said(&done, "calendar.file.imported"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn a_whole_days_event_ends_the_day_after_its_last() {
        let start = utc_midnight(at("2026-05-04 00:00").date());
        let item = json!({
            "source": "event", "all_day": true, "start": start, "end": start + 2 * DAY,
            "title": "Trip", "notes": "", "location": "", "repeat": "", "alerts": [1],
        });
        let fields = Fields::of(&item);
        assert_eq!(fields.end.date(), at("2026-05-05 00:00").date());
        let input = fields.input();
        assert_eq!(input["start"], json!(start));
        assert_eq!(input["end"], json!(start + 2 * DAY));
        assert_eq!(input["alerts"], json!([1]));
    }

    #[test]
    fn a_moved_start_keeps_the_length() {
        let mut fields = Fields::new(at("2026-05-04 00:00").date(), String::new());
        assert_eq!(fields.end, at("2026-05-04 10:00"));
        assert_eq!(
            fields.end_from(at("2026-05-06 23:30")),
            at("2026-05-07 00:30")
        );
        fields.all_day = true;
        fields.end += Duration::days(1);
        assert_eq!(
            fields.end_from(at("2026-05-01 09:00")).date(),
            at("2026-05-02 00:00").date()
        );
        // An end before the start is no end at all.
        fields.all_day = false;
        fields.end = at("2026-05-01 00:00");
        assert_eq!(fields.input()["end"], fields.input()["start"]);
    }

    #[test]
    fn the_servers_repeat_is_told_apart() {
        let item =
            json!({ "source": "event", "recurring": true, "repeat": "", "start": 0, "end": 0 });
        assert_eq!(Fields::of(&item).repeat, SERVER_REPEAT);
        let item =
            json!({ "source": "invite", "recurring": true, "repeat": "", "start": 0, "end": 0 });
        assert_eq!(Fields::of(&item).repeat, "");
    }

    #[test]
    fn a_series_moves_with_the_date_open() {
        let item = json!({ "series_date": "2026-05-04", "series_zone": "" });
        let opened = Fields::new(at("2026-05-18 00:00").date(), String::new());
        let mut now = opened.clone();
        assert_eq!(
            series_day(&item, &opened, &now),
            at("2026-05-04 00:00").date()
        );
        now.start += Duration::days(2);
        assert_eq!(
            series_day(&item, &opened, &now),
            at("2026-05-06 00:00").date()
        );
        assert_eq!(series_day(&Value::Null, &opened, &now), now.start.date());
    }

    #[test]
    fn the_series_own_fields_are_not_one_dates() {
        let opened = Fields::new(at("2026-05-18 00:00").date(), String::new());
        let mut now = opened.clone();
        now.title = "Changed".into();
        assert!(can_be_one_date(&opened, &now, false));
        assert!(!can_be_one_date(&opened, &now, true));
        now.alerts = Some(vec![]);
        assert!(!can_be_one_date(&opened, &now, false));
    }

    #[test]
    fn alerts_are_told_in_words() {
        assert_eq!(alert_label(0, false), "At time of event");
        assert_eq!(alert_label(60, false), "1 hour before");
        assert_eq!(alert_label(2880, false), "2 days before");
        assert_eq!(alert_label(1, true), "1 day before (9 a.m.)");
        assert_eq!(alert_label(NO_ALERT, true), "None");
    }

    #[test]
    fn links_are_found_in_a_text() {
        assert_eq!(
            links("Join (https://meet.example.org/a). Or https://meet.example.org/a, http://"),
            ["https://meet.example.org/a"]
        );
    }
}
