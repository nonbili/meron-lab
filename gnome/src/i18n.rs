//! What the app says, in the reader's language, from the locale files every
//! Meron app is built with. Texts that only this app has are there too, under
//! `gnome.`, and those Meron doesn't have yet in this app's own `texts.json`.
//! Read once, as the app starts; another language chosen in Settings
//! is there from the next start on.

use gtk::{gio, glib};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Display;
use std::path::Path;
use std::sync::OnceLock;

/// Meron's setting for it: one of `LANGUAGES`, or null for the system's.
pub const LANGUAGE: &str = "language";

/// The languages Meron is in, by its names for them, and their own.
pub const LANGUAGES: [(&str, &str); 25] = [
    ("ar", "العربية"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("en", "English"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("fr", "Français"),
    ("hu", "Magyar"),
    ("id", "Bahasa Indonesia"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("lv", "Latviešu"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("pt_BR", "Português (Brasil)"),
    ("ru", "Русский"),
    ("sv", "Svenska"),
    ("th", "ไทย"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("vi", "Tiếng Việt"),
    ("zh_Hans", "简体中文"),
    ("zh_Hant", "繁體中文"),
];

struct Texts {
    language: &'static str,
    /// In the language, and in English what it lacks, each with the language
    /// it is in: its plurals follow that one.
    texts: HashMap<String, (&'static str, String)>,
}

static TEXTS: OnceLock<Texts> = OnceLock::new();

fn texts() -> &'static Texts {
    // Not told of one, as in a test: English.
    TEXTS.get_or_init(|| Texts::read("en"))
}

impl Texts {
    fn read(language: &'static str) -> Texts {
        static BUNDLED: OnceLock<()> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            gio::resources_register_include!("locales.gresource")
                .expect("bundled resources register");
        });
        let own: HashMap<String, HashMap<String, String>> =
            serde_json::from_str(include_str!("../data/texts.json"))
                .expect("texts by their keys, by language");
        let mut texts = HashMap::new();
        for from in ["en", language] {
            let path = format!("/jp/nonbili/meron/locales/{from}.json");
            let file = gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE)
                .expect("every language is bundled");
            let mut read: HashMap<String, String> =
                serde_json::from_slice(&file).expect("a locale file has texts by their keys");
            // Meron's own come first, once it has them.
            for (key, text) in own.get(from).into_iter().flatten() {
                read.entry(key.clone()).or_insert_with(|| text.clone());
            }
            texts.extend(read.into_iter().map(|(key, text)| {
                // Quoted as ICU has it. Those with values are read later.
                let plain = !text.contains('{') || text.contains("'{");
                let text = match plain && text.contains('\'') {
                    true => fill(&text, from, &[]),
                    false => text,
                };
                (key, (from, text))
            }));
        }
        Texts { language, texts }
    }

    fn get(&self, key: &str) -> Option<&(&'static str, String)> {
        self.texts.get(key)
    }
}

/// Says everything in the language last chosen in this profile (kept in the
/// file `kept`), or else in the system's. Before anything is said.
pub fn start(kept: &Path) {
    let _ = SYSTEMS_VARIABLE.set(std::env::var_os("LANGUAGE"));
    let chosen = std::fs::read_to_string(kept).ok();
    let chosen = chosen.and_then(|name| known(name.trim()));
    let system = systems();
    let language = chosen.unwrap_or(system);
    if chosen.is_some() {
        // GTK's own texts too, such as the names of its dialogs' buttons.
        let language = match language {
            "zh_Hans" => "zh_CN",
            "zh_Hant" => "zh_TW",
            language => language,
        };
        // SAFETY: still single-threaded; nothing else reads the environment yet.
        unsafe { std::env::set_var("LANGUAGE", language) };
    }
    let _ = TEXTS.set(Texts::read(language));
}

/// What LANGUAGE was before `start` set it, for the app to start again with.
static SYSTEMS_VARIABLE: OnceLock<Option<OsString>> = OnceLock::new();

pub fn systems_variable() -> Option<OsString> {
    let now = || std::env::var_os("LANGUAGE");
    SYSTEMS_VARIABLE.get().cloned().unwrap_or_else(now)
}

/// Lays windows out the way the language runs. Once GTK is up, before any
/// window is.
pub fn lay_out() {
    gtk::Widget::set_default_direction(match texts().language {
        "ar" => gtk::TextDirection::Rtl,
        _ => gtk::TextDirection::Ltr,
    });
    if texts().language != systems() {
        // GTK's calendar names days and months as the C library does. Where
        // that doesn't know the language, they stay in the system's.
        let name = std::ffi::CString::new(format!("{:?}.UTF-8", dates())).unwrap_or_default();
        // SAFETY: on the main thread, before anything else runs.
        unsafe { libc::setlocale(libc::LC_TIME, name.as_ptr()) };
    }
}

/// Keeps the language `set` in Meron's settings for the next start. Whether
/// that one differs from what is shown now.
pub fn keep(kept: &Path, set: &Value) -> bool {
    let chosen = set.as_str().and_then(known);
    let before = std::fs::read_to_string(kept).ok();
    if before.as_deref().and_then(|name| known(name.trim())) != chosen {
        let done = match chosen {
            Some(name) => std::fs::write(kept, format!("{name}\n")),
            None => std::fs::remove_file(kept),
        };
        if let Err(err) = done {
            eprintln!("meron-gnome: cannot keep the language: {err}");
        }
    }
    chosen.unwrap_or_else(systems) != texts().language
}

fn known(name: &str) -> Option<&'static str> {
    let mut names = LANGUAGES.iter().map(|(name, _)| *name);
    names.find(|known| *known == name)
}

fn systems() -> &'static str {
    // Asked before `start` sets what these names are read from.
    static SYSTEMS: OnceLock<&str> = OnceLock::new();
    SYSTEMS.get_or_init(|| {
        let wanted = glib::language_names();
        // The first is the one asked for; those after are what it falls back
        // on, or the next of several.
        wanted
            .iter()
            .find_map(|name| from_system(name))
            .unwrap_or("en")
    })
}

/// Meron's language for one as the system names it, such as "pt_BR.UTF-8".
fn from_system(name: &str) -> Option<&'static str> {
    let (name, script) = name.split_once('@').unwrap_or((name, ""));
    let name = name.split('.').next().unwrap_or_default();
    if matches!(name, "C" | "POSIX") {
        return Some("en");
    }
    let mut parts = name.split(['_', '-']);
    let language = parts.next().unwrap_or_default().to_lowercase();
    let rest: Vec<&str> = parts.collect();
    let has = |one: &str| script.eq_ignore_ascii_case(one) || rest.contains(&one);
    match language.as_str() {
        "zh" if has("Hans") => Some("zh_Hans"),
        "zh" if ["Hant", "TW", "HK", "MO"].into_iter().any(has) => Some("zh_Hant"),
        "zh" => Some("zh_Hans"),
        "pt" if has("BR") => Some("pt_BR"),
        _ => known(&language),
    }
}

/// A text kept by its key, in a constant, to say later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Msg(&'static str);

pub const fn msg(key: &'static str) -> Msg {
    Msg(key)
}

impl Msg {
    pub fn t(self) -> &'static str {
        t(self.0)
    }
}

impl Display for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.t())
    }
}

/// The text of `key`.
pub fn t(key: &str) -> &'static str {
    match texts().get(key) {
        Some((_, text)) => text,
        None => {
            eprintln!("meron-gnome: no text for {key}");
            debug_assert!(false, "no text for {key}");
            ""
        }
    }
}

/// The text of `key` with `values` in it.
pub fn tf(key: &str, values: &[(&str, &dyn Display)]) -> String {
    let values: Vec<(&str, String)> = values
        .iter()
        .map(|(name, value)| (*name, value.to_string()))
        .collect();
    match texts().get(key) {
        Some((language, text)) => fill(text, language, &values),
        None => t(key).to_string(),
    }
}

/// The usual ways a connection to a server fails, as the core and the servers
/// word them: the first that `error` is, as in Meron.
fn reason(error: &str) -> Option<&'static str> {
    let error = error.to_ascii_lowercase();
    let says = |ways: &[&str]| ways.iter().any(|way| error.contains(way));
    if says(&[
        "network unreachable",
        "network is unreachable",
        "network down",
        "network is down",
        "no route to host",
        "host is down",
        "host is unreachable",
    ]) {
        Some(t("errors.offline"))
    } else if says(&[
        "dns lookup",
        "failed to lookup address",
        "name or service not known",
        "no such host",
    ]) {
        Some(t("errors.serverNotFound"))
    } else if says(&["connection refused"]) {
        Some(t("errors.refused"))
    } else if says(&[
        "authenticationfailed",
        "authentication failed",
        "authentication failure",
        "authentication unsuccessful",
        "login failed",
        "invalid login",
        "invalid credentials",
        "username and password not accepted",
    ]) {
        Some(t("errors.signIn"))
    } else if says(&["timed out", "time out", "timeout"]) {
        Some(t("errors.timeout"))
    } else {
        None
    }
}

/// What went wrong in plain words, where it is a failure people meet, and
/// otherwise as it came. The log keeps the rest.
pub fn plain(error: &str) -> String {
    match reason(error) {
        Some(reason) => {
            eprintln!("meron-gnome: {error}");
            reason.to_string()
        }
        None => error.to_string(),
    }
}

/// Whether `error` is of a server that can't be reached.
pub fn is_unreachable(error: &str) -> bool {
    reason(error).is_some_and(|reason| reason != t("errors.signIn"))
}

/// "Couldn't do it: why", of a text and what went wrong.
pub fn because(message: &str, error: &dyn Display) -> String {
    let error = plain(&error.to_string());
    // Some of Meron's end as a sentence.
    let message = message.trim_end_matches(['.', '。']);
    tf(
        "common.errorWithReason",
        &[("message", &message), ("error", &error)],
    )
}

/// "Send (Enter)", for the button that sends what `keys` do too.
pub fn send_with(keys: &str) -> String {
    tf("composer.actions.sendWithShortcut", &[("shortcut", &keys)])
}

/// "Bold (Ctrl+B)": what a button does, and the keys for it.
pub fn with_keys(key: &str, keys: &str) -> String {
    format!("{} ({keys})", t(key))
}

/// What to say of a `field` left empty.
pub fn fill_in(field: &str) -> String {
    tf("common.fillIn", &[("field", &t(field))])
}

/// Puts `values` into an ICU message: `{name}`, `{name, number}`,
/// `{name, plural, one {…} other {…}}` and `{name, select, …}`.
fn fill(text: &str, language: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['{', '\'']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix('\'') {
            rest = after;
            if let Some(after) = rest.strip_prefix('\'') {
                out.push('\'');
                rest = after;
            } else if rest.starts_with(['{', '}']) {
                // As it stands, up to the next quote.
                let end = rest.find('\'').unwrap_or(rest.len());
                out.push_str(&rest[..end]);
                rest = rest.get(end + 1..).unwrap_or_default();
            } else {
                out.push('\'');
            }
            continue;
        }
        let Some(end) = closing(rest) else { break };
        out.push_str(&argument(&rest[1..end], language, values));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Where the brace `text` starts with is closed.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut quoted = false;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' if quoted => quoted = false,
            '\'' => quoted = matches!(chars.peek(), Some((_, '{' | '}'))),
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// What stands for `inside`, the inside of a pair of braces.
fn argument(inside: &str, language: &str, values: &[(&str, String)]) -> Cow<'static, str> {
    let mut parts = inside.splitn(3, ',');
    let name = parts.next().unwrap_or_default().trim();
    let kind = parts.next().unwrap_or_default().trim();
    let Some((_, value)) = values.iter().find(|(known, _)| *known == name) else {
        debug_assert!(false, "no value for {name}");
        return Cow::Borrowed("");
    };
    let Some(branches) = parts.next().filter(|_| matches!(kind, "plural" | "select")) else {
        return Cow::Owned(value.clone());
    };
    let number = value.parse::<u64>().ok();
    let category = match (kind, number) {
        ("plural", Some(number)) => plural(language, number),
        ("plural", None) => "other",
        _ => value.as_str(),
    };
    let (mut chosen, mut other) = (None, "");
    let mut rest = branches.trim_start();
    while let Some(open) = rest.find('{') {
        let Some(end) = closing(&rest[open..]) else {
            break;
        };
        let (label, branch) = (rest[..open].trim(), &rest[open + 1..open + end]);
        let exact = label.strip_prefix('=').and_then(|n| n.parse().ok());
        if exact.is_some() && exact == number {
            chosen = Some(branch);
            break;
        }
        if label == category {
            chosen = chosen.or(Some(branch));
        }
        if label == "other" {
            other = branch;
        }
        rest = rest[open + end + 1..].trim_start();
    }
    let branch = chosen.unwrap_or(other);
    match kind {
        "plural" => Cow::Owned(fill(&branch.replace('#', value), language, values)),
        _ => Cow::Owned(fill(branch, language, values)),
    }
}

/// Which of a language's forms goes with `n` things, by the Unicode CLDR.
fn plural(language: &str, n: u64) -> &'static str {
    let (ten, hundred) = (n % 10, n % 100);
    match language {
        "id" | "ja" | "ko" | "th" | "vi" | "zh_Hans" | "zh_Hant" => "other",
        "fr" | "pt" | "pt_BR" if n < 2 => "one",
        "es" | "fr" | "it" | "pt" | "pt_BR" if n > 0 && n.is_multiple_of(1_000_000) => "many",
        "ar" => match (n, hundred) {
            (0, _) => "zero",
            (1, _) => "one",
            (2, _) => "two",
            (_, 3..=10) => "few",
            (_, 11..=99) => "many",
            _ => "other",
        },
        "lv" => match (ten, hundred) {
            (0, _) | (_, 11..=19) => "zero",
            (1, _) => "one",
            _ => "other",
        },
        "pl" if n == 1 => "one",
        "ru" | "uk" if ten == 1 && hundred != 11 => "one",
        "pl" | "ru" | "uk" => match (ten, hundred) {
            (2..=4, hundred) if !(12..=14).contains(&hundred) => "few",
            _ => "many",
        },
        _ if n == 1 => "one",
        _ => "other",
    }
}

/// The names of days and months to write dates with, for chrono.
pub fn dates() -> chrono::Locale {
    static DATES: OnceLock<chrono::Locale> = OnceLock::new();
    *DATES.get_or_init(|| dates_of(texts().language))
}

pub fn dates_of(language: &str) -> chrono::Locale {
    use chrono::Locale;
    match language {
        "ar" => Locale::ar_EG,
        "de" => Locale::de_DE,
        "el" => Locale::el_GR,
        "es" => Locale::es_ES,
        "et" => Locale::et_EE,
        "fr" => Locale::fr_FR,
        "hu" => Locale::hu_HU,
        "id" => Locale::id_ID,
        "it" => Locale::it_IT,
        "ja" => Locale::ja_JP,
        "ko" => Locale::ko_KR,
        "lv" => Locale::lv_LV,
        "nl" => Locale::nl_NL,
        "pl" => Locale::pl_PL,
        "pt" => Locale::pt_PT,
        "pt_BR" => Locale::pt_BR,
        "ru" => Locale::ru_RU,
        "sv" => Locale::sv_SE,
        "th" => Locale::th_TH,
        "tr" => Locale::tr_TR,
        "uk" => Locale::uk_UA,
        "vi" => Locale::vi_VN,
        "zh_Hans" => Locale::zh_CN,
        "zh_Hant" => Locale::zh_TW,
        _ => Locale::en_US,
    }
}

/// `when` as chrono writes `format`, with the language's names for days and
/// months, and the parts in its order where that is year first, or in numbers
/// in the order chosen in Settings.
pub fn date(when: impl Into<When>, format: &str) -> String {
    let When(when) = when.into();
    let language = texts().language;
    let chosen = super::region::formats().order;
    let mut ordered = chosen
        .and_then(|order| in_numbers(format, order, language))
        .unwrap_or_else(|| in_order(format, language));
    if super::region::has_12_hours() {
        // Written out: not every language has names for the halves of a day.
        ordered = ordered.replace("%H:%M", &super::region::time(when.time()));
    }
    if language == "ar" {
        // Its short names are single letters, some the same for two days.
        ordered = ordered.replace("%a", "%A");
    }
    if !ordered.contains("%-d") && !ordered.contains("%d") {
        let month = alone(dates(), chrono::Datelike::month0(&when));
        if let Some(month) = month {
            ordered = ordered.replace("%B", month);
        }
    }
    when.and_utc()
        .format_localized(&ordered, dates())
        .to_string()
}

/// A month's name without a day beside it, in the languages where that is
/// another form, as in Russian and Greek.
fn alone(locale: chrono::Locale, month0: u32) -> Option<&'static str> {
    let names = pure_rust_locales::locale_match!(locale => LC_TIME::ALT_MON)?;
    names.get(month0 as usize).copied()
}

/// Whether the language writes a date from the year down to the day.
pub fn year_first() -> bool {
    matches!(texts().language, "ja" | "zh_Hans" | "zh_Hant" | "ko" | "hu")
}

/// A day, or a moment as the clock on the wall shows it.
pub struct When(chrono::NaiveDateTime);

impl From<chrono::NaiveDate> for When {
    fn from(day: chrono::NaiveDate) -> When {
        When(day.and_time(chrono::NaiveTime::MIN))
    }
}

impl From<chrono::NaiveDateTime> for When {
    fn from(at: chrono::NaiveDateTime) -> When {
        When(at)
    }
}

impl From<chrono::DateTime<chrono::Local>> for When {
    fn from(at: chrono::DateTime<chrono::Local>) -> When {
        When(at.naive_local())
    }
}

/// `format` with its day and month as numbers in `order`. None without both.
fn in_numbers(format: &str, order: super::region::Order, language: &str) -> Option<String> {
    // The longer ones first, which the others begin.
    let named = [
        ("%-d %b %Y", true),
        ("%-d %B %Y", true),
        ("%-d %b", false),
        ("%-d %B", false),
    ];
    let (named, year) = named
        .into_iter()
        .find(|(named, _)| format.contains(named))?;
    let numbers = super::region::numbers(order, year);
    // After Arabic letters, numbers joined with hyphens are laid out from the
    // right, day first. This keeps them in order.
    let kept = match language == "ar" && numbers.contains('-') {
        true => format!("\u{2066}{numbers}\u{2069}"),
        false => numbers.to_string(),
    };
    Some(format.replace(named, &kept))
}

/// `format`, written day first, as `language` orders it.
fn in_order(format: &str, language: &str) -> String {
    let (year, month, day) = match language {
        "ja" | "zh_Hans" | "zh_Hant" => ("%Y年", "%-m月", "%-d日"),
        "ko" => ("%Y년 ", "%-m월 ", "%-d일"),
        "hu" => ("%Y. ", "%B ", "%-d."),
        // A day before its month is "the 28th" there, which a point says.
        "de" | "et" | "lv" => return format.replace("%-d %", "%-d. %"),
        _ => return format.to_string(),
    };
    let (named, rest) = match format.split_once(", ") {
        Some((name @ ("%a" | "%A"), rest)) => (name, rest),
        _ => ("", format),
    };
    let (days, time) = rest.split_once(", ").unwrap_or((rest, ""));
    let mut out = match days {
        "%-d %b %Y" | "%-d %B %Y" => format!("{year}{month}{day}"),
        "%-d %b" | "%-d %B" => format!("{month}{day}"),
        "%B %Y" => format!("{year}{month}"),
        "%-d" => day.to_string(),
        _ => return format.to_string(),
    };
    out.truncate(out.trim_end().len());
    if !named.is_empty() {
        out.push_str(&format!(" ({named})"));
    }
    if !time.is_empty() {
        out.push_str(&format!(" {time}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_people_meet_are_said_plainly() {
        let refused = "tcp connect: connect 127.0.0.1:1143: Connection refused (os error 111)";
        assert_eq!(plain(refused), t("errors.refused"));
        assert!(is_unreachable(refused));
        let wrong = "imap login: NO [AUTHENTICATIONFAILED] Authentication failed.";
        assert_eq!(plain(wrong), t("errors.signIn"));
        assert!(!is_unreachable(wrong));
        assert_eq!(plain("permanent: bad address"), "permanent: bad address");
        assert!(because("Sync failed", &refused).ends_with(t("errors.refused")));
    }
    use std::collections::{BTreeMap, BTreeSet};

    /// The code outside its tests, by file.
    fn sources() -> Vec<(String, String)> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ending| ending == "rs") {
                let code = std::fs::read_to_string(&path).unwrap();
                let code = code.split("#[cfg(test)]\nmod ").next().unwrap().to_string();
                found.push((path.file_name().unwrap().to_string_lossy().into(), code));
            }
        }
        found
    }

    /// The keys written in the code: every string that reads as one, in a
    /// group Meron or this app has, whichever function takes it.
    fn is_key(text: &str, groups: &BTreeSet<&str>) -> bool {
        let mut parts = text.split('.');
        let known = parts.next().is_some_and(|group| groups.contains(group));
        let rest: Vec<&str> = parts.collect();
        known
            && !rest.is_empty()
            && rest
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
    }

    /// The names a text takes values by, with those inside its branches.
    fn names(text: &str, out: &mut BTreeSet<String>) {
        let mut rest = text;
        while let Some(at) = rest.find('{') {
            rest = &rest[at..];
            let end = closing(rest).unwrap_or_else(|| panic!("unclosed: {text}"));
            let inside = &rest[1..end];
            let mut parts = inside.splitn(3, ',');
            let name = parts.next().unwrap().trim();
            assert!(
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "not a name: {name} in {text}"
            );
            out.insert(name.to_string());
            let kind = parts.next().unwrap_or_default().trim();
            if let Some(mut branches) = parts.next() {
                assert!(matches!(kind, "plural" | "select"), "{kind} in {text}");
                while let Some(open) = branches.find('{') {
                    let end = closing(&branches[open..]).expect("a branch is closed");
                    names(&branches[open + 1..open + end], out);
                    branches = &branches[open + end + 1..];
                }
            }
            rest = &rest[end + 1..];
        }
    }

    #[test]
    fn every_text_asked_for_is_there_with_its_values() {
        let texts = texts();
        let call = calls();
        let mut asked = BTreeSet::new();
        for (file, code) in sources() {
            for (function, key, values) in call(&code) {
                let Some((_, text)) = texts.get(&key) else {
                    panic!("{file}: no text for {key}");
                };
                asked.insert(key.clone());
                let mut wanted = BTreeSet::new();
                names(text, &mut wanted);
                match function.as_str() {
                    "tf" => assert_eq!(values, wanted, "{file}: the values of {key}"),
                    // The numbered items of the siderail, told apart later.
                    _ if key == "shortcuts.sideNavItem" => {}
                    _ => assert!(wanted.is_empty(), "{file}: {key} wants values: {text}"),
                }
            }
        }
        assert!(asked.len() > 1500, "only {} found", asked.len());
    }

    type Calls = dyn Fn(&str) -> Vec<(String, String, BTreeSet<String>)>;

    /// Finds `t("key")`, `msg("key")` and `tf("key", &[("name", …)])`.
    fn calls() -> Box<Calls> {
        Box::new(|code| {
            let mut found = Vec::new();
            for function in ["t", "msg", "tf"] {
                let open = format!("{function}(");
                for (at, _) in code.match_indices(&open) {
                    let before = code[..at].chars().next_back().unwrap_or(' ');
                    if before.is_alphanumeric() || matches!(before, '_' | '.') {
                        continue;
                    }
                    let after = code[at + open.len()..].trim_start();
                    let Some(after) = after.strip_prefix('"') else {
                        continue;
                    };
                    let Some((key, after)) = after.split_once('"') else {
                        continue;
                    };
                    let mut values = BTreeSet::new();
                    if function == "tf" {
                        let list = after
                            .trim_start_matches([',', ' ', '\n'])
                            .strip_prefix("&[")
                            .unwrap_or_else(|| panic!("the values of {key} are written there"));
                        let mut depth = 1;
                        let mut end = 0;
                        for (at, c) in list.char_indices() {
                            depth += match c {
                                '[' => 1,
                                ']' => -1,
                                _ => 0,
                            };
                            if depth == 0 {
                                end = at;
                                break;
                            }
                        }
                        let mut nested = 0;
                        let list = &list[..end];
                        for (at, c) in list.char_indices() {
                            if c == '(' && nested == 0 {
                                let name = list[at + 1..].trim_start().strip_prefix('"');
                                let name = name.and_then(|name| name.split('"').next());
                                values.insert(name.expect("a name first").to_string());
                            }
                            nested += match c {
                                '(' => 1,
                                ')' => -1,
                                _ => 0,
                            };
                        }
                    }
                    found.push((function.to_string(), key.to_string(), values));
                }
            }
            found
        })
    }

    #[test]
    fn keys_chosen_among_are_there_too() {
        let texts = texts();
        let groups: BTreeSet<&str> = texts
            .texts
            .keys()
            .map(|key| key.split('.').next().unwrap())
            .collect();
        // What reads as a key and is none: the core's methods, mostly.
        let mut asked = BTreeSet::new();
        for (_, code) in sources() {
            for text in code.split('"') {
                if is_key(text, &groups) {
                    asked.insert(text.to_string());
                }
            }
        }
        for key in asked
            .iter()
            .filter(|key| key.starts_with("gnome.") && *key != "gnome.log")
        {
            assert!(texts.get(key).is_some(), "no text for {key}");
        }
        for key in texts.texts.keys().filter(|key| key.starts_with("gnome.")) {
            assert!(asked.contains(key), "{key} is not used");
        }
    }

    #[test]
    fn every_language_reads_what_is_asked_for() {
        let english = texts();
        let folder = Path::new(env!("MERON_DIR")).join("locales");
        let files: BTreeSet<String> = std::fs::read_dir(folder)
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().to_string_lossy().to_string();
                name.strip_suffix(".json").map(str::to_string)
            })
            .collect();
        let listed: BTreeSet<String> = LANGUAGES.iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(files, listed);

        let mut asked: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (_, code) in sources() {
            for (function, key, values) in calls()(&code) {
                if function == "tf" {
                    asked.insert(key, values);
                }
            }
        }
        for (language, _) in LANGUAGES {
            let texts = Texts::read(language);
            assert_eq!(texts.texts.len(), english.texts.len(), "{language}");
            for (key, known) in &asked {
                let (_, text) = texts.get(key).unwrap();
                let mut wanted = BTreeSet::new();
                names(text, &mut wanted);
                assert!(wanted.is_subset(known), "{language}: {key}: {text}");
                for n in ["0", "1", "2", "5", "21"] {
                    let values: Vec<(&str, String)> = known
                        .iter()
                        .map(|name| (name.as_str(), n.to_string()))
                        .collect();
                    let said = fill(text, language, &values);
                    assert!(!said.contains(['{', '}']), "{language}: {key}: {said}");
                }
            }
        }
    }

    #[test]
    fn a_message_takes_its_values() {
        let say = |language, text, n: u64| fill(text, language, &[("n", n.to_string())]);
        let mail =
            "{n, plural, =0 {none} one {# mail} few {# maile} many {# maili} other {# mails}}!";
        assert_eq!(say("en", mail, 0), "none!");
        assert_eq!(say("en", mail, 1), "1 mail!");
        assert_eq!(say("en", mail, 2), "2 mails!");
        assert_eq!(say("pl", mail, 22), "22 maile!");
        assert_eq!(say("pl", mail, 12), "12 maili!");
        assert_eq!(say("ja", mail, 1), "1 mails!");
        assert_eq!(say("en", "'{n}' it''s {n}", 3), "{n} it's 3");
        assert_eq!(say("en", "it's {n}", 3), "it's 3");
        let nested = "{n, plural, one {{n} of it} other {{n} of them}}";
        assert_eq!(say("en", nested, 1), "1 of it");
        let kind = [("kind", "mail".to_string())];
        let choice = "{kind, select, mail {Mail} other {Something}}";
        assert_eq!(fill(choice, "en", &kind), "Mail");
        // A value is not read as a message.
        assert_eq!(fill("{a}", "en", &[("a", "{b} '".into())]), "{b} '");
    }

    #[test]
    fn the_systems_language_is_one_of_merons() {
        assert_eq!(from_system("pt_BR.UTF-8"), Some("pt_BR"));
        assert_eq!(from_system("pt_PT"), Some("pt"));
        assert_eq!(from_system("zh_TW.UTF-8"), Some("zh_Hant"));
        assert_eq!(from_system("zh_CN"), Some("zh_Hans"));
        assert_eq!(from_system("de_AT@euro"), Some("de"));
        assert_eq!(from_system("C.UTF-8"), Some("en"));
        assert_eq!(from_system("fi_FI"), None);
    }

    #[test]
    fn dates_go_by_the_language() {
        assert_eq!(in_order("%a, %-d %b %Y", "fr"), "%a, %-d %b %Y");
        assert_eq!(in_order("%a, %-d %b %Y", "de"), "%a, %-d. %b %Y");
        assert_eq!(in_order("%-d", "de"), "%-d");
        assert_eq!(
            in_order("%a, %-d %b %Y, %H:%M", "ja"),
            "%Y年%-m月%-d日 (%a) %H:%M"
        );
        assert_eq!(in_order("%B %Y", "ko"), "%Y년 %-m월");
        assert_eq!(in_order("%a", "ja"), "%a");
        assert_eq!(in_order("%-d", "ja"), "%-d日");
        assert_eq!(alone(dates_of("ru"), 6), Some("Июль"));
        assert_eq!(alone(dates_of("pl"), 6), Some("lipiec"));
        assert_eq!(alone(dates_of("en"), 6), None);
        let day = chrono::NaiveDate::from_ymd_opt(2026, 7, 6).unwrap();
        assert_eq!(date(day, "%a, %-d %b %Y"), "Mon, 6 Jul 2026");
    }

    #[test]
    fn dates_are_numbers_in_the_order_chosen() {
        use crate::region::{Formats, Order, set_formats};
        let at = chrono::NaiveDate::from_ymd_opt(2026, 7, 6)
            .and_then(|day| day.and_hms_opt(14, 5, 0))
            .unwrap();
        set_formats(Formats::read("12", "mdy", ""));
        assert_eq!(date(at, "%a, %-d %b %Y, %H:%M"), "Mon, 07/06/2026, 2:05 PM");
        assert_eq!(date(at, "%-d %b"), "07/06");
        assert_eq!(date(at, "%B %Y"), "July 2026");
        assert_eq!(date(at, "%-d"), "6");
        set_formats(Formats::read("24", "ymd", ""));
        assert_eq!(date(at, "%A, %-d %B %Y"), "Monday, 2026-07-06");
        let arabic = in_numbers("%a, %-d %b", Order::YearMonthDay, "ar");
        assert_eq!(arabic.as_deref(), Some("%a, \u{2066}%m-%d\u{2069}"));
    }
}
