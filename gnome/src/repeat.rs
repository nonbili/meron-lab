//! How an event repeats, as the core keeps it in the event's `repeat`: a
//! plain choice ("weekly"), or a rule in one fixed form, so a rule saved
//! without changes is the very one it was opened with. And the dialog a rule
//! of one's own is made in, as in Meron.

use super::i18n::{Msg, date, msg, t, tf};
use super::region;
use super::when::When;
use adw::prelude::*;
use chrono::{Datelike, Duration, NaiveDate};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const CODES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
/// The most a rule can count to, of weeks between or of times in all.
const MOST: u32 = 999;
/// The days of a week a business day can be.
const BUSINESS_DAYS: &str = "MO,TU,WE,TH,FR";
/// Which of its weekday in the month a day can be, -1 the last.
const NTHS: [i32; 6] = [1, 2, 3, 4, 5, -1];
/// As many weekdays as a rule said in words needs.
const MOST_PLACES: usize = 6;
/// How far ahead a rule's dates are looked for: a fifth weekday in February
/// can be 28 years off.
const LOOK_AHEAD_DAYS: i64 = 366 * 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

const FREQS: [(Freq, &str, &str); 4] = [
    (Freq::Daily, "daily", "calendar.repeat.everyDays"),
    (Freq::Weekly, "weekly", "calendar.repeat.everyWeeks"),
    (Freq::Monthly, "monthly", "calendar.repeat.everyMonths"),
    (Freq::Yearly, "yearly", "calendar.repeat.everyYears"),
];

impl Freq {
    fn row(self) -> (Freq, &'static str, &'static str) {
        FREQS[self as usize]
    }
}

/// Where in its month a monthly or yearly rule falls. A month without such a
/// date is skipped.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// Its number, or -1 for the last.
    Day(i32),
    /// One or more nth weekdays (-1 the last), Monday 0.
    Weekdays(Vec<(i32, u32)>),
    /// The first (1) or last (-1) from Monday to Friday.
    Business(i32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Never,
    Count(u32),
    /// The last day.
    Until(NaiveDate),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    /// A weekly rule's days, Monday 0.
    pub weekdays: Vec<u32>,
    /// None for the date the series starts on.
    pub place: Option<Place>,
    /// A yearly rule's month, always with a place in it.
    pub month: Option<u32>,
    /// The day weeks start on, which picks the weeks a rule for every other
    /// week skips. Kept, not offered.
    pub week_start: Option<u32>,
    pub end: End,
}

impl Rule {
    /// Where in the month it falls, and for a yearly one in which, if it says.
    fn place(&self) -> Option<(&Place, Option<u32>)> {
        let place = self.place.as_ref()?;
        match self.freq {
            Freq::Monthly => Some((place, None)),
            Freq::Yearly => Some((place, Some(self.month?))),
            _ => None,
        }
    }

    /// Whether a series starting on `first` falls on `day`, its end aside.
    fn falls_on(&self, first: NaiveDate, day: NaiveDate) -> bool {
        let every = i64::from(self.interval.max(1));
        let months = i64::from(day.year() - first.year()) * 12 + i64::from(day.month())
            - i64::from(first.month());
        let own = Place::Day(first.day() as i32);
        match self.freq {
            Freq::Daily => (day - first).num_days() % every == 0,
            Freq::Weekly => {
                // The first day there is, in the year 1, was a Monday.
                let start = i64::from(self.week_start.unwrap_or(0));
                let week =
                    |day: NaiveDate| (i64::from(day.num_days_from_ce()) - 1 - start).div_euclid(7);
                let on = if self.weekdays.is_empty() {
                    weekday(day) == weekday(first)
                } else {
                    self.weekdays.contains(&weekday(day))
                };
                on && (week(day) - week(first)) % every == 0
            }
            Freq::Monthly => months % every == 0 && self.place.as_ref().unwrap_or(&own).holds(day),
            Freq::Yearly => {
                let (place, month) = self.place().unwrap_or((&own, Some(first.month())));
                i64::from(day.year() - first.year()) % every == 0
                    && month == Some(day.month())
                    && place.holds(day)
            }
        }
    }

    /// The first day from `from` on that the rule can start on. None for one
    /// no month has, as 31 April.
    pub fn first_date(&self, from: NaiveDate) -> Option<NaiveDate> {
        // Any other rule goes by the day it starts on.
        let Some((place, month)) = self.place() else {
            return Some(from);
        };
        (0..=LOOK_AHEAD_DAYS)
            .map(|days| from + Duration::days(days))
            .find(|day| month.is_none_or(|month| month == day.month()) && place.holds(*day))
    }

    /// The next dates, at most `most`, of a series starting on `first`, from
    /// `after` on.
    fn upcoming(&self, first: NaiveDate, after: NaiveDate, most: usize) -> Vec<NaiveDate> {
        let days = (after - first).num_days().max(0) + LOOK_AHEAD_DAYS;
        let times = match self.end {
            End::Count(count) => count as usize,
            _ => usize::MAX,
        };
        (0..=days)
            .map(|days| first + Duration::days(days))
            .take_while(|day| !matches!(self.end, End::Until(last) if *day > last))
            .filter(|day| self.falls_on(first, *day))
            .take(times)
            .filter(|day| *day >= after)
            .take(most)
            .collect()
    }

    /// Whether some months or years have no such date, and so are skipped.
    fn skips(&self, first: NaiveDate) -> bool {
        let own = Place::Day(first.day() as i32);
        let (place, month) = match self.freq {
            Freq::Monthly => (self.place.as_ref().unwrap_or(&own), None),
            Freq::Yearly => self.place().unwrap_or((&own, Some(first.month()))),
            _ => return false,
        };
        match place {
            Place::Day(day) => match month {
                Some(month) => (month, *day) == (2, 29),
                None => *day > 28,
            },
            Place::Weekdays(days) => days.iter().any(|(nth, _)| *nth == 5),
            Place::Business(_) => false,
        }
    }

    /// With what it leaves to the day it starts on said: "every month" from
    /// the 20th is every month on day 20.
    fn spelled_out(&self, first: NaiveDate) -> Rule {
        let mut rule = self.clone();
        match rule.freq {
            Freq::Weekly if rule.weekdays.is_empty() => rule.weekdays = vec![weekday(first)],
            Freq::Monthly | Freq::Yearly if rule.place().is_none() => {
                rule.place = Some(Place::Day(first.day() as i32));
                rule.month = (rule.freq == Freq::Yearly).then(|| first.month());
            }
            _ => {}
        }
        rule
    }

    /// Repeating by another unit, from the day it starts on. A place chosen in
    /// the month is kept between months and years.
    fn change_freq(&mut self, freq: Freq, first: NaiveDate) {
        self.freq = freq;
        if freq == Freq::Yearly {
            // Every year on its own date needs no saying, and another day may
            // be one its month doesn't have.
            self.place = self
                .place
                .take()
                .filter(|place| !matches!(place, Place::Day(day) if *day != -1));
            self.month = self.place.as_ref().map(|_| first.month());
        } else {
            self.month = None;
            if freq == Freq::Monthly && self.place.is_none() {
                self.place = Some(Place::Day(first.day() as i32));
            }
        }
    }
}

/// The choices that need no rule, as the editor offers them.
pub const PLAIN: [(&str, Msg); 5] = [
    ("", msg("calendar.repeat.none")),
    ("daily", msg("calendar.repeat.daily")),
    ("weekly", msg("calendar.repeat.weekly")),
    ("monthly", msg("calendar.repeat.monthly")),
    ("yearly", msg("calendar.repeat.yearly")),
];

pub fn is_plain(value: &str) -> bool {
    FREQS.iter().any(|(_, plain, _)| *plain == value)
}

/// A weekday by its code, Monday 0.
fn code(text: &str) -> Option<u32> {
    let at = CODES.iter().position(|code| *code == text)?;
    Some(at as u32)
}

/// A BYDAY within a month: nth weekdays, or a business day by its position.
fn parse_days(days: &str, position: Option<&str>) -> Option<Place> {
    match position {
        Some("1") if days == BUSINESS_DAYS => return Some(Place::Business(1)),
        Some("-1") if days == BUSINESS_DAYS => return Some(Place::Business(-1)),
        Some(_) => return None,
        None => {}
    }
    let days = days.split(',').map(|day| {
        let (nth, weekday) = day.split_at_checked(day.len().checked_sub(2)?)?;
        let nth = nth.parse().ok().filter(|nth| NTHS.contains(nth))?;
        Some((nth, code(weekday)?))
    });
    Some(Place::Weekdays(sorted(days.collect::<Option<_>>()?)))
}

/// Nth weekdays as the core keeps them: first to last, each Monday first, and
/// none twice.
fn sorted(mut days: Vec<(i32, u32)>) -> Vec<(i32, u32)> {
    days.sort_by_key(|(nth, weekday)| (week_of(*nth, 6), *weekday));
    days.dedup();
    days
}

/// The week an nth weekday is in, with `last` for the last.
fn week_of(nth: i32, last: i32) -> i32 {
    if nth == -1 { last } else { nth }
}

/// A stored repeat as a rule. None for none, or for one that says more than
/// the dialog can.
pub fn parse(value: &str) -> Option<Rule> {
    let freq_of = |name: &str| {
        FREQS
            .iter()
            .find(|(_, plain, _)| *plain == name)
            .map(|(freq, ..)| *freq)
    };
    let mut rule = Rule {
        freq: Freq::Weekly,
        interval: 1,
        weekdays: Vec::new(),
        place: None,
        month: None,
        week_start: None,
        end: End::Never,
    };
    if let Some(freq) = freq_of(value) {
        rule.freq = freq;
        return Some(rule);
    }
    let value = value.to_uppercase();
    let mut parts = std::collections::HashMap::new();
    for part in value.split(';').filter(|part| !part.is_empty()) {
        let (key, text) = part.split_once('=')?;
        let known = [
            "FREQ",
            "INTERVAL",
            "BYDAY",
            "BYMONTHDAY",
            "BYMONTH",
            "BYSETPOS",
            "WKST",
            "COUNT",
            "UNTIL",
        ];
        if !known.contains(&key) {
            return None;
        }
        parts.insert(key, text);
    }
    rule.freq = freq_of(&parts.get("FREQ")?.to_lowercase())?;
    if let Some(interval) = parts.get("INTERVAL") {
        rule.interval = interval.parse().ok().filter(|n| *n >= 1)?;
    }
    let (days, day) = (parts.get("BYDAY"), parts.get("BYMONTHDAY"));
    let (month, position) = (parts.get("BYMONTH"), parts.get("BYSETPOS"));
    match (rule.freq, days, day) {
        (Freq::Weekly, Some(days), None) if month.is_none() && position.is_none() => {
            rule.weekdays = days.split(',').map(code).collect::<Option<_>>()?;
            rule.weekdays.sort();
            rule.weekdays.dedup();
            if let Some(start) = parts.get("WKST") {
                rule.week_start = Some(code(start)?);
            }
        }
        (Freq::Monthly | Freq::Yearly, days, day) if days.is_some() || day.is_some() => {
            rule.place = Some(match (days, day) {
                (Some(days), None) => parse_days(days, position.copied())?,
                (None, Some(day)) if position.is_none() => {
                    let day = day.parse().ok();
                    Place::Day(day.filter(|day| *day == -1 || (1..=31).contains(day))?)
                }
                _ => return None,
            });
            // Without a month, a yearly rule's nth weekday is of the year.
            if (rule.freq == Freq::Yearly) != month.is_some() {
                return None;
            }
            if let Some(month) = month {
                let month = month.parse().ok();
                rule.month = Some(month.filter(|month| (1..=12).contains(month))?);
            }
        }
        (_, None, None) if month.is_none() && position.is_none() => {}
        _ => return None,
    }
    if let Some(count) = parts.get("COUNT") {
        rule.end = End::Count(count.parse().ok()?);
    } else if let Some(until) = parts.get("UNTIL") {
        rule.end = End::Until(NaiveDate::parse_from_str(until, "%Y%m%d").ok()?);
    }
    Some(rule)
}

/// Whether a stored repeat says more than the dialog can, so that it is only
/// kept as it is: a server's own, or one on the last business day.
pub fn is_beyond(value: &str) -> bool {
    !value.is_empty() && parse(value).is_none()
}

/// The rule as the core keeps it: a plain choice when it says no more.
pub fn format(rule: &Rule) -> String {
    let weekdays: &[u32] = match rule.freq {
        Freq::Weekly => &rule.weekdays,
        _ => &[],
    };
    let place = rule.place();
    let plain = rule.freq.row().1;
    if rule.interval == 1 && weekdays.is_empty() && place.is_none() && rule.end == End::Never {
        return plain.to_string();
    }
    let mut parts = vec![format!("FREQ={}", plain.to_uppercase())];
    if rule.interval != 1 {
        parts.push(format!("INTERVAL={}", rule.interval));
    }
    if !weekdays.is_empty() {
        let mut days = weekdays.to_vec();
        days.sort();
        let days: Vec<&str> = days.iter().map(|day| CODES[*day as usize]).collect();
        parts.push(format!("BYDAY={}", days.join(",")));
    }
    if let Some((place, month)) = place {
        if let Some(month) = month {
            parts.push(format!("BYMONTH={month}"));
        }
        match place {
            Place::Day(day) => parts.push(format!("BYMONTHDAY={day}")),
            Place::Weekdays(days) => {
                let days: Vec<String> = sorted(days.clone())
                    .iter()
                    .map(|(nth, weekday)| format!("{nth}{}", CODES[*weekday as usize]))
                    .collect();
                parts.push(format!("BYDAY={}", days.join(",")));
            }
            Place::Business(nth) => parts.push(format!("BYDAY={BUSINESS_DAYS};BYSETPOS={nth}")),
        }
    }
    // Written only where it picks the weeks, as the core keeps it.
    if let Some(start) = rule.week_start.filter(|start| *start > 0)
        && rule.interval > 1
        && weekdays.len() > 1
    {
        parts.push(format!("WKST={}", CODES[start as usize]));
    }
    match rule.end {
        End::Never => {}
        End::Count(count) => parts.push(format!("COUNT={count}")),
        End::Until(day) => parts.push(format!("UNTIL={}", day.format("%Y%m%d"))),
    }
    parts.join(";")
}

fn weekday(day: NaiveDate) -> u32 {
    day.weekday().num_days_from_monday()
}

/// Which of its weekday in the month a day is, and whether it is the last.
fn place(day: NaiveDate) -> (i32, bool) {
    let last = (day + Duration::days(7)).month() != day.month();
    (day.day().div_ceil(7) as i32, last)
}

fn last_of_month(day: NaiveDate) -> bool {
    (day + Duration::days(1)).month() != day.month()
}

/// Whether a day is the nth, or the last, of a weekday in its month.
fn is_nth(day: NaiveDate, (nth, own): (i32, u32)) -> bool {
    let (at, last) = place(day);
    own == weekday(day) && if nth == -1 { last } else { at == nth }
}

/// `nth` of a weekday, or the nearest week free if `taken` has that weekday
/// there already, so that a series keeps as many dates. A fifth is also the
/// last.
fn free_place((nth, weekday): (i32, u32), taken: &[(i32, u32)]) -> (i32, u32) {
    let free = |nth: i32| {
        !taken
            .iter()
            .any(|(other, day)| *day == weekday && week_of(*other, 5) == week_of(nth, 5))
    };
    if free(nth) {
        return (nth, weekday);
    }
    let nearest = [1, 2, 3, 4, -1]
        .into_iter()
        .filter(|other| free(*other))
        .min_by_key(|other| (week_of(*other, 5) - week_of(nth, 5)).abs());
    (nearest.unwrap_or(nth), weekday)
}

impl Place {
    /// Whether a day is there in its month.
    fn holds(&self, day: NaiveDate) -> bool {
        match self {
            Place::Day(-1) => last_of_month(day),
            Place::Day(number) => day.day() as i32 == *number,
            Place::Weekdays(days) => days.iter().any(|place| is_nth(day, *place)),
            // The month's first or last day, or the nearest to it over a
            // weekend.
            Place::Business(1) => {
                weekday(day) < 5 && (day.day() == 1 || (weekday(day) == 0 && day.day() <= 3))
            }
            Place::Business(_) => {
                let over_weekend = weekday(day) == 4 && last_of_month(day + Duration::days(2));
                let over_sunday = weekday(day) == 4 && last_of_month(day + Duration::days(1));
                weekday(day) < 5 && (last_of_month(day) || over_weekend || over_sunday)
            }
        }
    }

    /// Moved with its series, from starting on `from` to `to`, as the core
    /// moves it. One that holds the new start already stays.
    fn moved(&self, from: NaiveDate, to: NaiveDate) -> Place {
        if self.holds(to) {
            return self.clone();
        }
        let Place::Weekdays(days) = self else {
            return Place::Day(to.day() as i32);
        };
        let (nth, last) = place(to);
        let start = (nth, weekday(to));
        // A lone one is where the series starts, whatever it said.
        if days.len() == 1 && !is_nth(from, days[0]) {
            return Place::Weekdays(vec![start]);
        }
        // All of them move as far as the start does. Into another month, by
        // the weeks between if that is less: the last Thursday is one week
        // back from the first.
        let within = nth - place(from).0;
        let across = ((to - from).num_days() / 7) as i32;
        let same_month = (to.year(), to.month()) == (from.year(), from.month());
        let weeks = if same_month || within.abs() <= across.abs() {
            within
        } else {
            across
        };
        let shift = weekday(to) + 7 - weekday(from);
        // The one it starts on goes first, to where the start is.
        let (at_start, others): (Vec<_>, Vec<_>) =
            days.iter().partition(|place| is_nth(from, **place));
        let mut moved: Vec<(i32, u32)> = Vec::new();
        for (nth, _) in at_start {
            let nth = if nth == -1 && last { -1 } else { start.0 };
            moved.push(free_place((nth, start.1), &moved));
        }
        for (nth, day) in others {
            let nth = match nth {
                -1 => -1,
                nth if nth + weeks > 5 => -1,
                nth => (nth + weeks).max(1),
            };
            moved.push(free_place((nth, (day + shift) % 7), &moved));
        }
        if !moved.iter().any(|place| is_nth(to, *place)) {
            moved.push(start);
        }
        Place::Weekdays(sorted(moved))
    }
}

/// A stored repeat moved along with its series, from starting on `from` to
/// starting on `to`: weekly days move by as many days, a place in the month
/// becomes the new start's, as the core moves a series. One that hasn't moved
/// stays as it is, even if it leaves its start out.
pub fn align(value: &str, from: NaiveDate, to: NaiveDate) -> String {
    let rule = parse(value).filter(|_| !is_plain(value) && from != to);
    let Some(mut rule) = rule else {
        return value.to_string();
    };
    if rule.freq == Freq::Weekly && !rule.weekdays.is_empty() {
        let shift = (to - from).num_days().rem_euclid(7) as u32;
        if rule.interval > 1 && rule.weekdays.len() > 1 {
            rule.week_start = Some((rule.week_start.unwrap_or(0) + shift) % 7);
        }
        for day in &mut rule.weekdays {
            *day = (*day + shift) % 7;
        }
        rule.weekdays.push(weekday(to));
        rule.weekdays.sort();
        rule.weekdays.dedup();
    }
    rule.place = rule.place.map(|place| place.moved(from, to));
    rule.month = rule.month.map(|_| to.month());
    format(&rule)
}

/// A rule to start the dialog from: the one given, or every week, on the
/// day the event first falls on.
fn initial(value: &str, first: NaiveDate) -> Rule {
    let mut rule = parse(value)
        .or_else(|| parse("weekly"))
        .expect("a plain choice is a rule");
    if rule.weekdays.is_empty() {
        // One made here skips the weeks as calendars show them.
        rule.week_start = Some(week_order()[0]);
    }
    if rule.freq == Freq::Weekly && !rule.weekdays.contains(&weekday(first)) {
        rule.weekdays.push(weekday(first));
        rule.weekdays.sort();
    }
    if rule.freq == Freq::Monthly && rule.place.is_none() {
        rule.place = Some(Place::Day(first.day() as i32));
    }
    rule
}

/// The days of the week, Monday 0, from the one calendars begin with.
fn week_order() -> [u32; 7] {
    let monday = NaiveDate::from_ymd_opt(2024, 1, 1).expect("valid date");
    let first = weekday(region::week_start(monday));
    std::array::from_fn(|day| (first + day as u32) % 7)
}

fn nth_name(nth: i32) -> &'static str {
    t(match nth {
        1 => "calendar.repeat.nth1",
        2 => "calendar.repeat.nth2",
        3 => "calendar.repeat.nth3",
        4 => "calendar.repeat.nth4",
        5 => "calendar.repeat.nth5",
        _ => "calendar.repeat.nthLast",
    })
}

fn nth_weekday((nth, weekday): (i32, u32)) -> String {
    tf(
        "calendar.repeat.nthWeekday",
        &[
            ("nth", &nth_name(nth)),
            ("weekday", &day_name(weekday, "%A")),
        ],
    )
}

/// A day of the week, Monday 0, in full or in short.
fn day_name(day: u32, format: &str) -> String {
    let monday = NaiveDate::from_ymd_opt(2024, 1, 1).expect("valid date");
    date(monday + chrono::Duration::days(day.into()), format)
}

/// The start of each day's name, for a small button: two letters, or as many
/// as it takes for no two days to read the same.
fn told_apart(names: &[String]) -> Vec<String> {
    // Arabic's all start with the article.
    let names: Vec<&str> = names
        .iter()
        .map(|name| name.strip_prefix("ال").unwrap_or(name).trim())
        .collect();
    let most = names.iter().map(|name| name.chars().count()).max();
    let cut = |many| -> Vec<String> {
        let start = |name: &&str| name.chars().take(many).collect();
        names.iter().map(start).collect()
    };
    (2..=most.unwrap_or(2))
        .map(cut)
        .find(|cut| {
            let apart: std::collections::HashSet<&String> = cut.iter().collect();
            apart.len() == cut.len()
        })
        .unwrap_or_else(|| names.iter().map(|name| name.to_string()).collect())
}

/// A day of a month of no year in particular, a leap one.
fn in_month(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2028, month, day)
        .or_else(|| NaiveDate::from_ymd_opt(2028, month, 1))
        .unwrap_or_default()
}

/// How many days a month can have; none in particular, as many as any.
fn days_in(month: Option<u32>) -> u32 {
    let Some(month) = month else { return 31 };
    (29..=31)
        .rev()
        .find(|day| NaiveDate::from_ymd_opt(2028, month, *day).is_some())
        .unwrap_or(28)
}

/// A rule's words with where in the month: "Every year on the fourth Thursday
/// of November".
fn at_place(rule: &str, place: &Place, month: Option<u32>) -> String {
    let text = match (place, month) {
        (Place::Day(-1), _) => tf("calendar.repeat.summaryLastDay", &[("rule", &rule)]),
        (Place::Day(day), None) => {
            return tf(
                "calendar.repeat.summaryOnMonthDay",
                &[("rule", &rule), ("day", day)],
            );
        }
        (Place::Day(day), Some(month)) => {
            let day = date(in_month(month, *day as u32), "%-d %B");
            return tf(
                "calendar.repeat.summaryOnDate",
                &[("rule", &rule), ("date", &day)],
            );
        }
        (Place::Business(1), _) => tf(
            "calendar.repeat.summaryFirstBusinessDay",
            &[("rule", &rule)],
        ),
        (Place::Business(_), _) => tf("calendar.repeat.summaryLastBusinessDay", &[("rule", &rule)]),
        (Place::Weekdays(days), _) => {
            let days: Vec<String> = sorted(days.clone()).into_iter().map(nth_weekday).collect();
            tf(
                "calendar.repeat.summaryOnNthWeekdays",
                &[("rule", &rule), ("days", &days.join(", "))],
            )
        }
    };
    match month {
        Some(month) => tf(
            "calendar.repeat.summaryInMonth",
            &[("rule", &text), ("month", &date(in_month(month, 1), "%B"))],
        ),
        None => text,
    }
}

/// The rule in words: "Every 2 weeks on Mon, Wed, until 30 Jun 2027".
pub fn describe(rule: &Rule) -> String {
    let mut text = tf(rule.freq.row().2, &[("count", &rule.interval)]);
    if rule.freq == Freq::Weekly && !rule.weekdays.is_empty() {
        let mut days = rule.weekdays.clone();
        days.sort();
        let days: Vec<String> = days.iter().map(|day| day_name(*day, "%a")).collect();
        text = tf(
            "calendar.repeat.summaryOnDays",
            &[("rule", &text), ("days", &days.join(", "))],
        );
    }
    if let Some((place, month)) = rule.place() {
        text = at_place(&text, place, month);
    }
    match rule.end {
        End::Never => text,
        End::Count(count) => tf(
            "calendar.repeat.summaryCount",
            &[("rule", &text), ("count", &count)],
        ),
        End::Until(day) => tf(
            "calendar.repeat.summaryUntil",
            &[("rule", &text), ("date", &date(day, "%-d %b %Y"))],
        ),
    }
}

/// What a repeat comes to for a series starting on `first`: the rule in words,
/// its next dates, and whether some months or years are left out.
pub fn preview(rule: &Rule, first: NaiveDate) -> String {
    let today = chrono::Local::now().date_naive();
    let mut lines = vec![describe(&rule.spelled_out(first))];
    let dates: Vec<String> = rule
        .upcoming(first, today.max(first), 4)
        .into_iter()
        .map(|day| date(day, "%-d %b %Y"))
        .collect();
    if !dates.is_empty() {
        lines.push(tf(
            "calendar.repeat.upcoming",
            &[("dates", &dates.join(" · "))],
        ));
    }
    if rule.skips(first) {
        lines.push(t("calendar.repeat.skipsDates").to_string());
    }
    lines.join("\n")
}

/// A list of `names` to pick from.
fn drop_down(names: &[String], at: usize, tip: &str) -> gtk::DropDown {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    gtk::DropDown::builder()
        .model(&gtk::StringList::new(&names))
        .selected(at as u32)
        .tooltip_text(tip)
        .valign(gtk::Align::Center)
        .build()
}

fn choice(title: &str, names: &[String]) -> adw::ComboRow {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&names))
        .build()
}

/// The rows saying where in the month a monthly or yearly rule falls, and in
/// which month a yearly one. Any place will do, whatever day the event is on:
/// it moves to the first that the rule has.
struct Places {
    /// The rule as far as these rows and its unit go.
    rule: RefCell<Rule>,
    first: NaiveDate,
    group: adw::PreferencesGroup,
    month: adw::ComboRow,
    kind: adw::ComboRow,
    day: adw::ComboRow,
    /// The button for one more nth weekday, apart from their rows, which are
    /// made anew as it is pressed.
    add: adw::PreferencesGroup,
    /// A row for each nth weekday.
    days: RefCell<Vec<adw::ActionRow>>,
    /// Set while the rows are brought up to date.
    quiet: Cell<bool>,
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Places {
    fn new(rule: Rule, first: NaiveDate) -> Rc<Places> {
        let months: Vec<String> = (1..=12)
            .map(|month| date(in_month(month, 1), "%B"))
            .collect();
        let kinds = [
            t("calendar.repeat.dayOfMonth"),
            t("calendar.repeat.weekdayOfMonth"),
            t("calendar.repeat.firstBusinessDay"),
            t("calendar.repeat.lastBusinessDay"),
        ];
        let add = adw::ButtonRow::builder()
            .title(t("calendar.repeat.addWeekday"))
            .start_icon_name("list-add-symbolic")
            .build();
        let this = Rc::new(Places {
            rule: RefCell::new(rule),
            first,
            group: adw::PreferencesGroup::new(),
            month: choice(t("calendar.month"), &months),
            kind: choice(t("calendar.repeat.repeatOn"), &kinds.map(String::from)),
            day: choice(t("calendar.repeat.dayOfMonth"), &[]),
            add: adw::PreferencesGroup::new(),
            days: RefCell::default(),
            quiet: Cell::new(false),
            changed: RefCell::default(),
        });
        this.group.add(&this.month);
        this.group.add(&this.kind);
        this.group.add(&this.day);
        this.add.add(&add);
        let on_pick = |row: &adw::ComboRow, pick: fn(&Places, u32)| {
            let weak = Rc::downgrade(&this);
            row.connect_selected_notify(move |row| {
                if let Some(this) = weak.upgrade()
                    && !this.quiet.get()
                    && row.selected() != gtk::INVALID_LIST_POSITION
                {
                    pick(&this, row.selected());
                    this.show();
                }
            });
        };
        on_pick(&this.month, |this, at| {
            let (mut place, _) = this.shown();
            let month = at + 1;
            if let Place::Day(day) = &mut place {
                *day = (*day).min(days_in(Some(month)) as i32);
            }
            this.put(place, Some(month));
        });
        on_pick(&this.kind, |this, at| {
            let (_, month) = this.shown();
            let first = this.first;
            let place = match at {
                0 => Place::Day(first.day().min(days_in(month)) as i32),
                1 => Place::Weekdays(vec![(place(first).0, weekday(first))]),
                2 => Place::Business(1),
                _ => Place::Business(-1),
            };
            this.put(place, month);
        });
        on_pick(&this.day, |this, at| {
            let (_, month) = this.shown();
            let day = if at < days_in(month) {
                at as i32 + 1
            } else {
                -1
            };
            this.put(Place::Day(day), month);
        });
        let weak = Rc::downgrade(&this);
        add.connect_activated(move |_| {
            if let Some(this) = weak.upgrade() {
                this.change_days(|days| {
                    let another = another(days);
                    days.push(another);
                });
            }
        });
        this
    }

    /// The place and month the rows show, which the rule may leave to the day
    /// it starts on.
    fn shown(&self) -> (Place, Option<u32>) {
        let rule = self.rule.borrow().spelled_out(self.first);
        let place = rule.place.unwrap_or(Place::Day(self.first.day() as i32));
        (place, rule.month)
    }

    fn put(&self, place: Place, month: Option<u32>) {
        let mut rule = self.rule.borrow_mut();
        rule.place = Some(place);
        rule.month = month;
    }

    fn change_days(self: &Rc<Self>, change: impl FnOnce(&mut Vec<(i32, u32)>)) {
        if let (Place::Weekdays(mut days), month) = self.shown() {
            change(&mut days);
            self.put(Place::Weekdays(days), month);
            self.show();
        }
    }

    fn change_freq(self: &Rc<Self>, freq: Freq) {
        self.rule.borrow_mut().change_freq(freq, self.first);
        self.show();
    }

    /// Bring the rows up to date with the rule.
    fn show(self: &Rc<Self>) {
        let freq = self.rule.borrow().freq;
        let (place, month) = self.shown();
        self.quiet.set(true);
        self.group
            .set_visible(matches!(freq, Freq::Monthly | Freq::Yearly));
        self.month.set_visible(freq == Freq::Yearly);
        self.month.set_selected(month.unwrap_or(1) - 1);
        self.kind.set_selected(match place {
            Place::Day(_) => 0,
            Place::Weekdays(_) => 1,
            Place::Business(1) => 2,
            Place::Business(_) => 3,
        });
        self.day.set_visible(matches!(place, Place::Day(_)));
        let many = days_in(month);
        if let Place::Day(day) = place {
            let listed = self.day.model().map_or(0, |model| model.n_items());
            if listed != many + 1 {
                let mut names: Vec<String> = (1..=many).map(|day| day.to_string()).collect();
                names.push(t("calendar.repeat.lastDay").to_string());
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                self.day.set_model(Some(&gtk::StringList::new(&names)));
            }
            self.day.set_selected(match day {
                -1 => many,
                day => day as u32 - 1,
            });
        }
        let days = match place {
            Place::Weekdays(days) => days,
            _ => Vec::new(),
        };
        self.add
            .set_visible(self.group.is_visible() && !days.is_empty() && days.len() < MOST_PLACES);
        // Made anew only when there are more or fewer: one picked in shows
        // its pick already.
        if self.days.borrow().len() != days.len() {
            for row in self.days.take() {
                self.group.remove(&row);
            }
            let rows: Vec<_> = (0..days.len()).map(|at| self.day_row(&days, at)).collect();
            for row in &rows {
                self.group.add(row);
            }
            self.days.replace(rows);
        }
        self.quiet.set(false);
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// The row of the `at`th of a rule's nth weekdays.
    fn day_row(self: &Rc<Self>, days: &[(i32, u32)], at: usize) -> adw::ActionRow {
        let (nth, weekday) = days[at];
        let row = adw::ActionRow::builder()
            .title(t("calendar.repeat.repeatOn"))
            .build();
        let order = week_order();
        let nths = drop_down(
            &NTHS.map(|nth| nth_name(nth).to_string()),
            NTHS.iter().position(|known| *known == nth).unwrap_or(0),
            t("calendar.repeat.repeatOn"),
        );
        let weekdays = drop_down(
            &order.map(|day| day_name(day, "%A")),
            order.iter().position(|day| *day == weekday).unwrap_or(0),
            t("calendar.repeat.weekdayOfMonth"),
        );
        let weak = Rc::downgrade(self);
        nths.connect_selected_notify(move |list| {
            if let Some(this) = weak.upgrade() {
                let picked = NTHS[list.selected().min(5) as usize];
                this.change_days(|days| days[at].0 = picked);
            }
        });
        let weak = Rc::downgrade(self);
        weekdays.connect_selected_notify(move |list| {
            if let Some(this) = weak.upgrade() {
                let picked = order[list.selected().min(6) as usize];
                this.change_days(|days| days[at].1 = picked);
            }
        });
        row.add_suffix(&nths);
        row.add_suffix(&weekdays);
        if days.len() > 1 {
            let remove = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(t("buttons.delete"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let weak = Rc::downgrade(self);
            remove.connect_clicked(move |_| {
                let weak = weak.clone();
                // The button goes with its row, so not while it is clicked.
                gtk::glib::idle_add_local_once(move || {
                    if let Some(this) = weak.upgrade() {
                        this.change_days(|days| {
                            if at < days.len() && days.len() > 1 {
                                days.remove(at);
                            }
                        });
                    }
                });
            });
            row.add_suffix(&remove);
        }
        row
    }
}

/// One more nth weekday: the last one's again, in a week not taken yet.
fn another(days: &[(i32, u32)]) -> (i32, u32) {
    let weekday = days.last().map_or(0, |(_, weekday)| *weekday);
    let nth = NTHS
        .into_iter()
        .find(|nth| !days.contains(&(*nth, weekday)))
        .unwrap_or(1);
    (nth, weekday)
}

/// The dialog to make a rule in, for an event that first falls on `first`.
/// `done` gets the rule as the core keeps it, and the day it starts on:
/// `first`, or the next the rule has.
pub fn customize(
    parent: &impl IsA<gtk::Widget>,
    value: &str,
    first: NaiveDate,
    done: impl Fn(String, NaiveDate) + 'static,
) {
    let rule = initial(value, first);
    let every = adw::SpinRow::builder()
        .title(t("calendar.repeat.repeatEvery"))
        .adjustment(&gtk::Adjustment::new(
            rule.interval.into(),
            1.0,
            MOST.into(),
            1.0,
            5.0,
            0.0,
        ))
        .build();
    let unit = adw::ComboRow::builder()
        .title(t("rules.unit"))
        .model(&gtk::StringList::new(&[
            &tf("calendar.repeat.unitDays", &[("count", &2)]),
            &tf("calendar.repeat.unitWeeks", &[("count", &2)]),
            &tf("calendar.repeat.unitMonths", &[("count", &2)]),
            &tf("calendar.repeat.unitYears", &[("count", &2)]),
        ]))
        .selected(rule.freq as u32)
        .build();

    // The day the event starts on is always one of a weekly rule's.
    let own = weekday(first);
    let days = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let short = told_apart(&(0..7).map(|day| day_name(day, "%a")).collect::<Vec<_>>());
    let toggles: Vec<gtk::ToggleButton> = (0..7)
        .map(|day| {
            gtk::ToggleButton::builder()
                .label(&short[day as usize])
                .tooltip_text(day_name(day, "%A"))
                .active(day == own || rule.weekdays.contains(&day))
                .sensitive(day != own)
                .css_classes(["circular"])
                .build()
        })
        .collect();
    for day in week_order() {
        days.append(&toggles[day as usize]);
    }
    let on_days = adw::ActionRow::builder()
        .title(t("calendar.repeat.endOn"))
        .build();
    on_days.add_suffix(&days);

    let ends = adw::ComboRow::builder()
        .title(t("calendar.fields.ends"))
        .model(&gtk::StringList::new(&[
            t("calendar.repeat.endNever"),
            t("calendar.repeat.endOn"),
            t("calendar.repeat.endAfter"),
        ]))
        .selected(match rule.end {
            End::Never => 0,
            End::Until(_) => 1,
            End::Count(_) => 2,
        })
        .build();
    let until = When::new(
        t("calendar.repeat.endOn"),
        match rule.end {
            End::Until(day) => day,
            _ => first,
        }
        .and_time(Default::default()),
    );
    until.set_timed(false);
    let times = adw::SpinRow::builder()
        .title(t("calendar.repeat.endAfter"))
        .adjustment(&gtk::Adjustment::new(
            match rule.end {
                End::Count(count) => count.into(),
                _ => 10.0,
            },
            1.0,
            MOST.into(),
            1.0,
            5.0,
            0.0,
        ))
        .build();

    let how = adw::PreferencesGroup::new();
    let how_long = adw::PreferencesGroup::new();
    how.add(&every);
    how.add(&unit);
    how.add(&on_days);
    how_long.add(&ends);
    how_long.add(until.row());
    how_long.add(&times);
    let summary = adw::PreferencesGroup::new();
    let places = Places::new(rule, first);

    // The rule, and the day it starts on, if there is one.
    let made: Rc<dyn Fn() -> (Rule, Option<NaiveDate>)> = {
        let (every, ends, until, times) =
            (every.clone(), ends.clone(), until.clone(), times.clone());
        let (toggles, places) = (toggles.clone(), places.clone());
        Rc::new(move || {
            let mut rule = places.rule.borrow().clone();
            rule.interval = every.value() as u32;
            rule.weekdays = (0..7)
                .filter(|day| toggles[*day as usize].is_active())
                .collect();
            let starts = rule.first_date(first);
            rule.end = match ends.selected() {
                1 => End::Until(until.day().max(starts.unwrap_or(first))),
                2 => End::Count(times.value() as u32),
                _ => End::Never,
            };
            (rule, starts)
        })
    };
    let (dialog, button) = super::feeds::form(
        t("calendar.repeat.customTitle"),
        t("buttons.done"),
        &[&how, &places.group, &places.add, &how_long, &summary],
        {
            let made = made.clone();
            move || {
                if let (rule, Some(starts)) = made() {
                    done(format(&rule), starts);
                }
                async { Ok(()) }
            }
        },
    );
    let show: Rc<dyn Fn()> = {
        let (on_days, until, times, summary, button) = (
            on_days.downgrade(),
            until.row().downgrade(),
            times.downgrade(),
            summary.downgrade(),
            button.downgrade(),
        );
        let made = Rc::downgrade(&made);
        Rc::new(move || {
            let (Some(made), Some(summary)) = (made.upgrade(), summary.upgrade()) else {
                return;
            };
            let (rule, starts) = made();
            if let Some(row) = on_days.upgrade() {
                row.set_visible(rule.freq == Freq::Weekly);
            }
            if let Some(row) = until.upgrade() {
                row.set_visible(matches!(rule.end, End::Until(_)));
            }
            if let Some(row) = times.upgrade() {
                row.set_visible(matches!(rule.end, End::Count(_)));
            }
            if let Some(button) = button.upgrade() {
                button.set_sensitive(starts.is_some());
            }
            let mut text = preview(&rule, starts.unwrap_or(first));
            if let Some(day) = starts.filter(|day| *day != first) {
                let day = date(day, "%a, %-d %b %Y");
                text.push('\n');
                text.push_str(&tf("calendar.repeat.startsOn", &[("date", &day)]));
            }
            summary.set_description(Some(&text));
        })
    };
    places.changed.replace(Some(show.clone()));
    let weak = Rc::downgrade(&places);
    unit.connect_selected_notify(move |row| {
        if let Some(places) = weak.upgrade() {
            places.change_freq(FREQS[row.selected().min(3) as usize].0);
        }
    });
    ends.connect_selected_notify({
        let show = show.clone();
        move |_| show()
    });
    for row in [&every, &times] {
        let show = show.clone();
        row.connect_value_notify(move |_| show());
    }
    for toggle in &toggles {
        let show = show.clone();
        toggle.connect_toggled(move |_| show());
    }
    until.connect_changed({
        let show = show.clone();
        move || show()
    });
    places.show();
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn no_two_days_have_the_same_button() {
        use crate::i18n::{LANGUAGES, dates_of};
        let monday = day("2024-01-01").and_time(chrono::NaiveTime::MIN).and_utc();
        for (language, _) in LANGUAGES {
            let format = if language == "ar" { "%A" } else { "%a" };
            let names: Vec<String> = (0..7)
                .map(|day| monday + Duration::days(day))
                .map(|day| day.format_localized(format, dates_of(language)).to_string())
                .collect();
            let short = told_apart(&names);
            let apart: std::collections::HashSet<&String> = short.iter().collect();
            assert_eq!(apart.len(), 7, "{language}: {short:?}");
            let most = short.iter().map(|name| name.chars().count()).max();
            assert!(most <= Some(3), "{language}: {short:?}");
        }
    }

    #[test]
    fn a_rule_is_kept_as_it_was() {
        for value in [
            "daily",
            "yearly",
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;WKST=SU",
            "FREQ=MONTHLY;BYDAY=-1FR;COUNT=3",
            "FREQ=MONTHLY;BYDAY=2TU",
            "FREQ=MONTHLY;BYMONTHDAY=31;UNTIL=20270630",
            "FREQ=MONTHLY;BYMONTHDAY=-1",
            "FREQ=MONTHLY;BYDAY=1TH,3TH,-1FR",
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH;COUNT=3",
            "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
        ] {
            assert_eq!(format(&parse(value).unwrap()), value);
        }
        for value in [
            "",
            "custom",
            "FREQ=HOURLY",
            "FREQ=YEARLY;BYDAY=MO",
            "FREQ=MONTHLY;BYDAY=é",
            "FREQ=WEEKLY;INTERVAL=0",
            "FREQ=WEEKLY;BYMONTHDAY=3",
            "FREQ=MONTHLY;BYDAY=6TU",
            "FREQ=MONTHLY;BYMONTHDAY=32",
            "FREQ=MONTHLY;BYMONTH=3;BYDAY=2TU",
            "FREQ=YEARLY;BYMONTH=3",
        ] {
            assert_eq!(parse(value), None, "{value}");
        }
    }

    #[test]
    fn a_rule_beyond_the_dialog_is_known() {
        for value in [
            "custom",
            "FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=-1",
            "FREQ=YEARLY;BYDAY=20MO",
            "FREQ=YEARLY;BYWEEKNO=20",
        ] {
            assert!(is_beyond(value), "{value}");
            let (from, to) = (day("2026-03-02"), day("2026-03-04"));
            assert_eq!(align(value, from, to), value);
        }
        for value in ["", "monthly", "FREQ=MONTHLY;BYMONTHDAY=-1"] {
            assert!(!is_beyond(value), "{value}");
        }
    }

    #[test]
    fn a_rule_moves_with_its_series() {
        // A Monday to a Wednesday.
        let (from, to) = (day("2026-03-02"), day("2026-03-04"));
        assert_eq!(align("weekly", from, to), "weekly");
        assert_eq!(
            align("FREQ=WEEKLY;BYDAY=MO,SA", from, to),
            "FREQ=WEEKLY;BYDAY=MO,WE"
        );
        assert_eq!(
            align("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TU", from, to),
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=WE,TH;WKST=WE"
        );
        assert_eq!(
            align("FREQ=MONTHLY;BYMONTHDAY=2", from, to),
            "FREQ=MONTHLY;BYMONTHDAY=4"
        );
        // The last Friday, moved to the last Tuesday, is still the last.
        assert_eq!(
            align(
                "FREQ=MONTHLY;BYDAY=-1FR",
                day("2026-03-27"),
                day("2026-03-31")
            ),
            "FREQ=MONTHLY;BYDAY=-1TU"
        );
        assert_eq!(align("", from, to), "");
        for (rule, from, to, moved) in [
            // One that holds the new start, and one that hasn't moved.
            ("BYMONTHDAY=-1", "2026-03-31", "2026-04-30", "BYMONTHDAY=-1"),
            ("BYMONTHDAY=9", "2026-03-02", "2026-03-02", "BYMONTHDAY=9"),
            (
                "BYDAY=MO,TU,WE,TH,FR;BYSETPOS=1",
                "2026-03-02",
                "2026-03-05",
                "BYMONTHDAY=5",
            ),
            // All of them move as far as the start does.
            ("BYDAY=1TH,3TH", "2026-03-05", "2026-03-13", "BYDAY=2FR,4FR"),
        ] {
            assert_eq!(
                align(&format!("FREQ=MONTHLY;{rule}"), day(from), day(to)),
                format!("FREQ=MONTHLY;{moved}")
            );
        }
        assert_eq!(
            align(
                "FREQ=YEARLY;BYMONTH=11;BYDAY=1TH",
                day("2026-11-05"),
                day("2026-12-10")
            ),
            "FREQ=YEARLY;BYMONTH=12;BYDAY=2TH"
        );
    }

    #[test]
    fn a_rule_is_told_in_words() {
        let told = |value: &str| describe(&parse(value).unwrap());
        assert_eq!(told("daily"), "Every day");
        assert_eq!(
            told("FREQ=WEEKLY;INTERVAL=2;BYDAY=WE,MO;UNTIL=20270630"),
            "Every 2 weeks on Mon, Wed, until 30 Jun 2027"
        );
        assert_eq!(
            told("FREQ=MONTHLY;BYDAY=-1FR;COUNT=1"),
            "Every month on the last Friday, once"
        );
        assert_eq!(
            told("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=5"),
            "Every 2 months on day 5"
        );
        for (value, words) in [
            ("FREQ=MONTHLY;BYMONTHDAY=-1", "Every month on the last day"),
            (
                "FREQ=MONTHLY;BYDAY=1TH,3TH",
                "Every month on the first Thursday, third Thursday",
            ),
            (
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
                "Every month on the last business day",
            ),
            (
                "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH",
                "Every year on the fourth Thursday of November",
            ),
            (
                "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
                "Every year on 29 February",
            ),
        ] {
            assert_eq!(told(value), words);
        }
    }

    #[test]
    fn a_new_rule_starts_from_the_events_day() {
        let first = day("2026-03-04");
        assert_eq!(initial("", first).weekdays, [2]);
        assert_eq!(initial("FREQ=WEEKLY;BYDAY=MO", first).weekdays, [0, 2]);
        assert_eq!(initial("monthly", first).place, Some(Place::Day(4)));
    }

    #[test]
    fn a_rule_tells_its_dates() {
        let dates = |value: &str, first: &str, after: &str| -> Vec<String> {
            let rule = parse(value).unwrap();
            let dates = rule.upcoming(day(first), day(after), 3);
            dates.iter().map(NaiveDate::to_string).collect()
        };
        let same = |value: &str, first: &str| dates(value, first, first);
        assert_eq!(
            same("FREQ=MONTHLY;BYMONTHDAY=-1", "2028-01-31"),
            ["2028-01-31", "2028-02-29", "2028-03-31"]
        );
        // The 31st is a Sunday in May, the 30th a Saturday: both end on the
        // Friday before.
        assert_eq!(
            same(
                "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
                "2026-04-30"
            ),
            ["2026-04-30", "2026-05-29", "2026-06-30"]
        );
        assert_eq!(
            same("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=1", "2026-08-03"),
            ["2026-08-03", "2026-09-01", "2026-10-01"]
        );
        assert_eq!(
            same("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29", "2028-02-29"),
            ["2028-02-29", "2032-02-29", "2036-02-29"]
        );
        // The days of a week skipped with it go by the day it starts on.
        assert_eq!(
            same("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,SU", "2026-03-02"),
            ["2026-03-02", "2026-03-08", "2026-03-16"]
        );
        assert_eq!(
            same("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,SU;WKST=SU", "2026-03-02"),
            ["2026-03-02", "2026-03-15", "2026-03-16"]
        );
        // Times are counted from the first, and an end is the last day.
        assert_eq!(
            dates("FREQ=DAILY;COUNT=5", "2026-03-02", "2026-03-05"),
            ["2026-03-05", "2026-03-06"]
        );
        assert_eq!(
            same("FREQ=DAILY;UNTIL=20260303", "2026-03-02"),
            ["2026-03-02", "2026-03-03"]
        );
        let skips = |value: &str| parse(value).unwrap().skips(day("2026-01-31"));
        assert!(skips("monthly"));
        assert!(!skips("yearly"));
        assert!(skips("FREQ=MONTHLY;BYDAY=5MO"));
        assert!(!skips("FREQ=MONTHLY;BYMONTHDAY=-1"));
    }

    #[test]
    fn a_rule_starts_on_a_day_it_has() {
        let first = |value: &str| parse(value).unwrap().first_date(day("2026-03-10"));
        assert_eq!(first("monthly"), Some(day("2026-03-10")));
        assert_eq!(first("FREQ=MONTHLY;BYDAY=1TH,3TH"), Some(day("2026-03-19")));
        assert_eq!(
            first("FREQ=YEARLY;BYMONTH=2;BYDAY=5SU"),
            Some(day("2032-02-29"))
        );
        assert_eq!(first("FREQ=YEARLY;BYMONTH=4;BYMONTHDAY=31"), None);
    }

    #[test]
    fn a_place_is_kept_between_months_and_years() {
        let first = day("2026-11-26");
        let changed = |value: &str, freq| {
            let mut rule = parse(value).unwrap();
            rule.change_freq(freq, first);
            format(&rule)
        };
        assert_eq!(changed("weekly", Freq::Yearly), "yearly");
        assert_eq!(
            changed("FREQ=MONTHLY;BYDAY=4TH", Freq::Yearly),
            "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH"
        );
        assert_eq!(
            changed("FREQ=MONTHLY;BYMONTHDAY=26", Freq::Yearly),
            "yearly"
        );
        assert_eq!(
            changed("FREQ=YEARLY;BYMONTH=11;BYMONTHDAY=-1", Freq::Monthly),
            "FREQ=MONTHLY;BYMONTHDAY=-1"
        );
        assert_eq!(
            changed("yearly", Freq::Monthly),
            "FREQ=MONTHLY;BYMONTHDAY=26"
        );
    }
}
