//! How an event repeats, as the core keeps it in the event's `repeat`: a
//! plain choice ("weekly"), or a rule in one fixed form, so a rule saved
//! without changes is the very one it was opened with. And the dialog a rule
//! of one's own is made in, as in Meron.

use super::when::When;
use adw::prelude::*;
use chrono::{Datelike, Duration, NaiveDate};
use std::rc::Rc;

const CODES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
/// The most a rule can count to, of weeks between or of times in all.
const MOST: u32 = 999;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

const FREQS: [(Freq, &str, &str); 4] = [
    (Freq::Daily, "daily", "day"),
    (Freq::Weekly, "weekly", "week"),
    (Freq::Monthly, "monthly", "month"),
    (Freq::Yearly, "yearly", "year"),
];

impl Freq {
    fn row(self) -> (Freq, &'static str, &'static str) {
        FREQS[self as usize]
    }
}

/// Which day of the month: its number, or the nth of a weekday (-1 the last).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MonthDay {
    Day(u32),
    Weekday { nth: i32, weekday: u32 },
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
    pub monthly: Option<MonthDay>,
    /// The day weeks start on, which picks the weeks a rule for every other
    /// week skips. Kept, not offered.
    pub week_start: Option<u32>,
    pub end: End,
}

/// The choices that need no rule, as the editor offers them.
pub const PLAIN: [(&str, &str); 5] = [
    ("", "Does Not Repeat"),
    ("daily", "Every Day"),
    ("weekly", "Every Week"),
    ("monthly", "Every Month"),
    ("yearly", "Every Year"),
];

pub fn is_plain(value: &str) -> bool {
    FREQS.iter().any(|(_, plain, _)| *plain == value)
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
        monthly: None,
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
        parts.insert(key, text);
    }
    let code = |text: &str| {
        CODES
            .iter()
            .position(|code| *code == text)
            .map(|at| at as u32)
    };
    rule.freq = freq_of(&parts.get("FREQ")?.to_lowercase())?;
    if let Some(interval) = parts.get("INTERVAL") {
        rule.interval = interval.parse().ok().filter(|n| *n >= 1)?;
    }
    match (rule.freq, parts.get("BYDAY"), parts.get("BYMONTHDAY")) {
        (Freq::Weekly, Some(days), _) => {
            rule.weekdays = days.split(',').map(code).collect::<Option<_>>()?;
            rule.weekdays.sort();
            rule.weekdays.dedup();
            if let Some(start) = parts.get("WKST") {
                rule.week_start = Some(code(start)?);
            }
        }
        (Freq::Monthly, Some(day), _) => {
            let (nth, weekday) = day.split_at_checked(day.len().checked_sub(2)?)?;
            let nth: i32 = nth.parse().ok().filter(|n| (-9..=9).contains(n))?;
            rule.monthly = Some(MonthDay::Weekday {
                nth,
                weekday: code(weekday)?,
            });
        }
        (Freq::Monthly, None, Some(day)) => {
            rule.monthly = Some(MonthDay::Day(day.parse().ok()?));
        }
        (_, None, None) => {}
        _ => return None,
    }
    if let Some(count) = parts.get("COUNT") {
        rule.end = End::Count(count.parse().ok()?);
    } else if let Some(until) = parts.get("UNTIL") {
        rule.end = End::Until(NaiveDate::parse_from_str(until, "%Y%m%d").ok()?);
    }
    Some(rule)
}

/// The rule as the core keeps it: a plain choice when it says no more.
pub fn format(rule: &Rule) -> String {
    let weekdays: &[u32] = match rule.freq {
        Freq::Weekly => &rule.weekdays,
        _ => &[],
    };
    let monthly = rule.monthly.filter(|_| rule.freq == Freq::Monthly);
    let plain = rule.freq.row().1;
    if rule.interval == 1 && weekdays.is_empty() && monthly.is_none() && rule.end == End::Never {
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
    match monthly {
        Some(MonthDay::Weekday { nth, weekday }) => {
            parts.push(format!("BYDAY={nth}{}", CODES[weekday as usize]));
        }
        Some(MonthDay::Day(day)) => parts.push(format!("BYMONTHDAY={day}")),
        None => {}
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

/// A stored repeat moved along with its series, from starting on `from` to
/// starting on `to`: weekly days move by as many days, a day of the month
/// becomes the new start's, as the core moves a series.
pub fn align(value: &str, from: NaiveDate, to: NaiveDate) -> String {
    let Some(mut rule) = parse(value).filter(|_| !is_plain(value)) else {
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
    rule.monthly = rule.monthly.map(|monthly| match monthly {
        MonthDay::Day(_) => MonthDay::Day(to.day()),
        MonthDay::Weekday { nth, .. } => {
            let (at, last) = place(to);
            MonthDay::Weekday {
                nth: if nth == -1 && last { -1 } else { at },
                weekday: weekday(to),
            }
        }
    });
    format(&rule)
}

/// A rule to start the dialog from: the one given, or every week, on the
/// day the event first falls on.
fn initial(value: &str, first: NaiveDate) -> Rule {
    let mut rule = parse(value)
        .or_else(|| parse("weekly"))
        .expect("a plain choice is a rule");
    if rule.freq == Freq::Weekly && !rule.weekdays.contains(&weekday(first)) {
        rule.weekdays.push(weekday(first));
        rule.weekdays.sort();
    }
    if rule.freq == Freq::Monthly && rule.monthly.is_none() {
        rule.monthly = Some(MonthDay::Day(first.day()));
    }
    rule
}

fn nth_name(nth: i32) -> &'static str {
    match nth {
        1 => "first",
        2 => "second",
        3 => "third",
        4 => "fourth",
        5 => "fifth",
        _ => "last",
    }
}

/// The rule in words: "Every 2 weeks on Mon, Wed, until 30 Jun 2027".
pub fn describe(rule: &Rule) -> String {
    let unit = rule.freq.row().2;
    let mut text = match rule.interval {
        1 => format!("Every {unit}"),
        many => format!("Every {many} {unit}s"),
    };
    if rule.freq == Freq::Weekly && !rule.weekdays.is_empty() {
        let mut days = rule.weekdays.clone();
        days.sort();
        let days: Vec<&str> = days.iter().map(|day| &DAYS[*day as usize][..3]).collect();
        text = format!("{text} on {}", days.join(", "));
    }
    match rule.monthly.filter(|_| rule.freq == Freq::Monthly) {
        Some(MonthDay::Day(day)) => text = format!("{text} on day {day}"),
        Some(MonthDay::Weekday { nth, weekday }) => {
            text = format!("{text} on the {} {}", nth_name(nth), DAYS[weekday as usize]);
        }
        None => {}
    }
    match rule.end {
        End::Never => text,
        End::Count(1) => format!("{text}, once"),
        End::Count(count) => format!("{text}, {count} times"),
        End::Until(day) => format!("{text}, until {}", day.format("%-d %b %Y")),
    }
}

/// The dialog to make a rule in, for an event that first falls on `first`.
/// `done` gets the rule as the core keeps it.
pub fn customize(
    parent: &impl IsA<gtk::Widget>,
    value: &str,
    first: NaiveDate,
    done: impl Fn(String) + 'static,
) {
    let rule = initial(value, first);
    let every = adw::SpinRow::builder()
        .title("Repeat Every")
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
        .title("Unit")
        .model(&gtk::StringList::new(&["Days", "Weeks", "Months", "Years"]))
        .selected(rule.freq as u32)
        .build();

    // The day the event starts on is always one of a weekly rule's.
    let own = weekday(first);
    let days = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    let toggles: Vec<gtk::ToggleButton> = (0..7)
        .map(|day| {
            let name = DAYS[day as usize];
            let toggle = gtk::ToggleButton::builder()
                .label(&name[..2])
                .tooltip_text(name)
                .active(day == own || rule.weekdays.contains(&day))
                .sensitive(day != own)
                .css_classes(["circular"])
                .build();
            days.append(&toggle);
            toggle
        })
        .collect();
    let on_days = adw::ActionRow::builder().title("On").build();
    on_days.add_suffix(&days);

    let (nth, last) = place(first);
    let mut month_days = vec![
        MonthDay::Day(first.day()),
        MonthDay::Weekday { nth, weekday: own },
    ];
    if last {
        month_days.push(MonthDay::Weekday {
            nth: -1,
            weekday: own,
        });
    }
    // One set elsewhere, from another day than this event's, stays offered.
    if let Some(monthly) = rule.monthly
        && !month_days.contains(&monthly)
    {
        month_days.push(monthly);
    }
    let names: Vec<String> = month_days
        .iter()
        .map(|day| match day {
            MonthDay::Day(day) => format!("Day {day}"),
            MonthDay::Weekday { nth, weekday } => {
                format!("The {} {}", nth_name(*nth), DAYS[*weekday as usize])
            }
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let on_month_day = adw::ComboRow::builder()
        .title("On")
        .model(&gtk::StringList::new(&names))
        .selected(
            rule.monthly
                .and_then(|monthly| month_days.iter().position(|day| *day == monthly))
                .unwrap_or(0) as u32,
        )
        .build();

    let ends = adw::ComboRow::builder()
        .title("Ends")
        .model(&gtk::StringList::new(&["Never", "On a Day", "After"]))
        .selected(match rule.end {
            End::Never => 0,
            End::Until(_) => 1,
            End::Count(_) => 2,
        })
        .build();
    let until = When::new(
        "Last Day",
        match rule.end {
            End::Until(day) => day,
            _ => first,
        }
        .and_time(Default::default()),
    );
    until.set_timed(false);
    let times = adw::SpinRow::builder()
        .title("Times")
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
    how.add(&on_month_day);
    how_long.add(&ends);
    how_long.add(until.row());
    how_long.add(&times);
    let summary = adw::PreferencesGroup::new();

    let made: Rc<dyn Fn() -> Rule> = {
        let (every, unit, ends, until, times, on_month_day) = (
            every.clone(),
            unit.clone(),
            ends.clone(),
            until.clone(),
            times.clone(),
            on_month_day.clone(),
        );
        let (toggles, week_start) = (toggles.clone(), rule.week_start);
        Rc::new(move || Rule {
            freq: FREQS[unit.selected().min(3) as usize].0,
            interval: every.value() as u32,
            weekdays: (0..7)
                .filter(|day| toggles[*day as usize].is_active())
                .collect(),
            monthly: month_days.get(on_month_day.selected() as usize).copied(),
            week_start,
            end: match ends.selected() {
                1 => End::Until(until.day().max(first)),
                2 => End::Count(times.value() as u32),
                _ => End::Never,
            },
        })
    };
    let (dialog, _) = super::feeds::form("Custom Repeat", "Done", &[&how, &how_long, &summary], {
        let made = made.clone();
        move || {
            done(format(&made()));
            async { Ok(()) }
        }
    });
    let show: Rc<dyn Fn()> = {
        let (on_days, on_month_day, until, times, summary) = (
            on_days.downgrade(),
            on_month_day.downgrade(),
            until.row().downgrade(),
            times.downgrade(),
            summary.downgrade(),
        );
        let made = Rc::downgrade(&made);
        Rc::new(move || {
            let (Some(made), Some(summary)) = (made.upgrade(), summary.upgrade()) else {
                return;
            };
            let rule = made();
            if let Some(row) = on_days.upgrade() {
                row.set_visible(rule.freq == Freq::Weekly);
            }
            if let Some(row) = on_month_day.upgrade() {
                row.set_visible(rule.freq == Freq::Monthly);
            }
            if let Some(row) = until.upgrade() {
                row.set_visible(matches!(rule.end, End::Until(_)));
            }
            if let Some(row) = times.upgrade() {
                row.set_visible(matches!(rule.end, End::Count(_)));
            }
            summary.set_description(Some(&describe(&rule)));
        })
    };
    for row in [&unit, &on_month_day, &ends] {
        let show = show.clone();
        row.connect_selected_notify(move |_| show());
    }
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
    show();
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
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
        ] {
            assert_eq!(parse(value), None, "{value}");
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
    }

    #[test]
    fn a_new_rule_starts_from_the_events_day() {
        let first = day("2026-03-04");
        assert_eq!(initial("", first).weekdays, [2]);
        assert_eq!(initial("FREQ=WEEKLY;BYDAY=MO", first).weekdays, [0, 2]);
        assert_eq!(initial("monthly", first).monthly, Some(MonthDay::Day(4)));
    }
}
