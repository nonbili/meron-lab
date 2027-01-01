//! Formatted text in the message editor: bold and the like, headings, lists,
//! quotes and links, as in Meron. The editor stays a plain text view whose
//! text says it all by itself: a list's lines begin with "• " or "1. ", a
//! quote's with "> ". So the plain text that goes out beside the formatting is
//! what was written, and only marks on the letters are kept apart from it.

use super::i18n::{fill_in, t, with_keys};
use super::{Window, ask};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How a stretch of text looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Of a whole line.
    pub heading: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub marks: Marks,
}

pub type Line = Vec<Run>;

/// What a line begins with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Bullet,
    Number(u32),
    Quote,
    Plain,
}

fn text_of(line: &Line) -> String {
    line.iter().map(|run| run.text.as_str()).collect()
}

/// How a line begins, and how many characters say so.
fn start_of(text: &str) -> (Start, usize) {
    if text.starts_with("• ") {
        return (Start::Bullet, 2);
    }
    if text.starts_with('>') {
        return (Start::Quote, if text.starts_with("> ") { 2 } else { 1 });
    }
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    // A year ending a sentence isn't an item.
    if (1..=3).contains(&digits)
        && text[digits..].starts_with(". ")
        && let Ok(number) = text[..digits].parse()
    {
        return (Start::Number(number), digits + 2);
    }
    (Start::Plain, 0)
}

fn without_start(line: &Line, mut count: usize) -> Line {
    let mut rest = Line::new();
    for run in line {
        let length = run.text.chars().count();
        let text: String = run.text.chars().skip(count).collect();
        count = count.saturating_sub(length);
        if !text.is_empty() {
            rest.push(Run {
                text,
                marks: run.marks.clone(),
            });
        }
    }
    rest
}

/// Whether there is anything to `lines` that their text alone doesn't say. A
/// quote is one in any mail app.
pub fn is_formatted(lines: &[Line]) -> bool {
    lines.iter().any(|line| {
        line.iter().any(|run| run.marks != Marks::default())
            || matches!(start_of(&text_of(line)).0, Start::Bullet | Start::Number(_))
    })
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn runs_html(line: &Line) -> String {
    let mut html = String::new();
    for run in line {
        let mut text = escaped(&run.text);
        // Spaces side by side would become one.
        while text.contains("  ") {
            text = text.replace("  ", "&nbsp; ");
        }
        let marks = &run.marks;
        for (on, tag) in [
            (marks.strike, "s"),
            (marks.underline, "u"),
            (marks.italic, "em"),
            (marks.bold, "strong"),
        ] {
            if on {
                text = format!("<{tag}>{text}</{tag}>");
            }
        }
        if let Some(link) = &marks.link {
            text = format!("<a href=\"{}\">{text}</a>", escaped(link));
        }
        html.push_str(&text);
    }
    html
}

/// Lines as the HTML of a mail.
pub fn to_html(lines: &[Line]) -> String {
    let mut html = String::new();
    let start = |line: &Line| start_of(&text_of(line)).0;
    let is_heading = |line: &Line| {
        !line.is_empty() && start(line) == Start::Plain && line.iter().any(|run| run.marks.heading)
    };
    let is_text =
        |line: &Line| !line.is_empty() && start(line) == Start::Plain && !is_heading(line);
    let mut at = 0;
    // Whether what came last is a paragraph: a blank line after one, before
    // another, is only what is between them.
    let mut after_text = false;
    while at < lines.len() {
        let line = &lines[at];
        let kind = start(line);
        let same = |other: &Line| match kind {
            Start::Number(_) => matches!(start(other), Start::Number(_)),
            kind => start(other) == kind,
        };
        let was_text = std::mem::replace(&mut after_text, false);
        match kind {
            Start::Bullet | Start::Number(_) => {
                let (open, close) = match kind {
                    Start::Number(first) if first != 1 => {
                        (format!("<ol start=\"{first}\">"), "</ol>")
                    }
                    Start::Number(_) => ("<ol>".to_string(), "</ol>"),
                    _ => ("<ul>".to_string(), "</ul>"),
                };
                html.push_str(&open);
                let mut next = None;
                while at < lines.len() && same(&lines[at]) {
                    let (start, count) = start_of(&text_of(&lines[at]));
                    let item = runs_html(&without_start(&lines[at], count));
                    // Numbers go as they were written, which may be dates.
                    let tag = match start {
                        Start::Number(number) => {
                            let follows = next.is_none_or(|next| next == number);
                            next = Some(number + 1);
                            match follows {
                                true => "<li>".to_string(),
                                false => format!("<li value=\"{number}\">"),
                            }
                        }
                        _ => "<li>".to_string(),
                    };
                    html.push_str(&format!("{tag}{item}</li>"));
                    at += 1;
                }
                html.push_str(close);
            }
            Start::Quote => {
                let mut quoted = Vec::new();
                while at < lines.len() && same(&lines[at]) {
                    let count = start_of(&text_of(&lines[at])).1;
                    quoted.push(without_start(&lines[at], count));
                    at += 1;
                }
                html.push_str(&format!(
                    "<blockquote type=\"cite\">{}</blockquote>",
                    to_html(&quoted)
                ));
            }
            Start::Plain if is_heading(line) => {
                html.push_str(&format!("<h2>{}</h2>", runs_html(line)));
                at += 1;
            }
            Start::Plain if line.is_empty() => {
                let blank = lines[at..]
                    .iter()
                    .take_while(|line| line.is_empty())
                    .count();
                let between = was_text && lines.get(at + blank).is_some_and(is_text);
                let shown = if between && blank == 1 { 0 } else { blank };
                html.push_str(&"<p><br></p>".repeat(shown));
                at += blank;
            }
            Start::Plain => {
                let mut texts = Vec::new();
                while at < lines.len() && is_text(&lines[at]) {
                    texts.push(runs_html(&lines[at]));
                    at += 1;
                }
                html.push_str(&format!("<p>{}</p>", texts.join("<br>")));
                after_text = true;
            }
        }
    }
    html
}

fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let read = rest.find(';').filter(|end| *end < 12).and_then(|end| {
            let read = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                code => {
                    let code = code.strip_prefix('#')?;
                    let number = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    };
                    char::from_u32(number)?
                }
            };
            Some((read, end + 1))
        });
        match read {
            Some((read, length)) => {
                out.push(read);
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The value of `name` among a tag's attributes.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find('=') {
        let key = rest[..at].split_whitespace().last().unwrap_or_default();
        let value = rest[at + 1..].trim_start();
        let (value, after) = match value.chars().next()? {
            quote @ ('"' | '\'') => value[1..].split_once(quote)?,
            _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(unescaped(value));
        }
        rest = after;
    }
    None
}

/// Reads HTML into lines, a tag at a time.
#[derive(Default)]
struct Reader {
    lines: Vec<Line>,
    line: Line,
    bold: usize,
    italic: usize,
    underline: usize,
    strike: usize,
    heading: usize,
    links: Vec<String>,
    quotes: usize,
    /// The number of the next item, or None for bullets.
    list: Option<Option<u32>>,
    /// What the item being read begins with, until its first line.
    item: Option<String>,
    in_item: bool,
    /// In a paragraph with nothing in it yet.
    empty: bool,
    paragraph: bool,
    /// How deep in quotes the last block was, if it was a paragraph.
    last_text: Option<usize>,
}

impl Reader {
    fn marks(&self) -> Marks {
        Marks {
            bold: self.bold > 0,
            italic: self.italic > 0,
            underline: self.underline > 0,
            strike: self.strike > 0,
            heading: self.heading > 0,
            link: self.links.last().cloned(),
        }
    }

    fn text(&mut self, text: &str) {
        let mut shown = String::new();
        let mut spaced = match self.line.last() {
            Some(run) => run.text.ends_with(' '),
            None => true,
        };
        for c in text.chars() {
            if matches!(c, ' ' | '\n' | '\t' | '\r') {
                if !spaced {
                    shown.push(' ');
                }
                spaced = true;
            } else {
                shown.push(c);
                spaced = false;
            }
        }
        let shown = unescaped(&shown).replace('\u{a0}', " ");
        if shown.is_empty() {
            return;
        }
        let marks = self.marks();
        match self.line.last_mut() {
            Some(run) if run.marks == marks => run.text.push_str(&shown),
            _ => self.line.push(Run { text: shown, marks }),
        }
    }

    fn put(&mut self) {
        let mut begins = "> ".repeat(self.quotes);
        begins.push_str(&self.item.take().unwrap_or_default());
        let mut line = std::mem::take(&mut self.line);
        if line.is_empty() {
            begins.truncate(begins.trim_end().len());
        }
        if !begins.is_empty() {
            match line.first_mut() {
                Some(run) if run.marks == Marks::default() => run.text.insert_str(0, &begins),
                _ => line.insert(
                    0,
                    Run {
                        text: begins,
                        marks: Marks::default(),
                    },
                ),
            }
        }
        self.lines.push(line);
        self.empty = false;
    }

    /// The first line of a block is about to be put.
    fn begin(&mut self) {
        let text = self.heading == 0 && !self.in_item;
        if text && self.last_text == Some(self.quotes) {
            let quoted = "> ".repeat(self.quotes).trim_end().to_string();
            self.lines.push(if quoted.is_empty() {
                Line::new()
            } else {
                vec![Run {
                    text: quoted,
                    marks: Marks::default(),
                }]
            });
        }
        self.last_text = text.then_some(self.quotes);
    }

    /// End the block being read, if there is one.
    fn close(&mut self) {
        if !self.line.is_empty() {
            if self.empty || !self.paragraph {
                self.begin();
            }
            self.put();
        } else if self.paragraph && self.empty && !self.in_item {
            self.put();
            self.last_text = None;
        }
        self.paragraph = false;
        self.empty = false;
    }

    /// Take in a tag, without its brackets. None for one the editor can't
    /// show.
    fn tag(&mut self, tag: &str) -> Option<()> {
        let tag = tag.trim_end_matches('/').trim();
        let (closing, tag) = match tag.strip_prefix('/') {
            Some(tag) => (true, tag),
            None => (false, tag),
        };
        let name = tag.split(char::is_whitespace).next()?.to_lowercase();
        if attribute(tag, "style").is_some_and(|style| !style.trim().is_empty()) {
            return None;
        }
        let count = |of: &mut usize| {
            *of = if closing {
                of.saturating_sub(1)
            } else {
                *of + 1
            }
        };
        match name.as_str() {
            "b" | "strong" => count(&mut self.bold),
            "i" | "em" => count(&mut self.italic),
            "u" | "ins" => count(&mut self.underline),
            "s" | "strike" | "del" => count(&mut self.strike),
            "span" => {}
            "a" if closing => {
                self.links.pop();
            }
            "a" => {
                let link = attribute(tag, "href")?;
                self.links.push(link);
            }
            "br" => {
                if self.empty || !self.paragraph {
                    // Alone in its paragraph, it stands for a blank line,
                    // which isn't text.
                    if self.line.is_empty() {
                        self.last_text = None;
                    } else {
                        self.begin();
                    }
                }
                self.put();
            }
            "p" | "div" => {
                self.close();
                self.paragraph = !closing;
                self.empty = !closing;
            }
            "h1" | "h2" | "h3" => {
                self.close();
                count(&mut self.heading);
            }
            "blockquote" => {
                if self.in_item {
                    return None;
                }
                self.close();
                count(&mut self.quotes);
                self.last_text = None;
            }
            "ul" | "ol" => {
                self.close();
                // One in another has nowhere to go here.
                if !closing && self.list.is_some() {
                    return None;
                }
                self.last_text = None;
                self.list = match (closing, name.as_str()) {
                    (true, _) => None,
                    (_, "ol") => {
                        let first = attribute(tag, "start").and_then(|n| n.parse().ok());
                        Some(Some(first.unwrap_or(1)))
                    }
                    _ => Some(None),
                };
            }
            "li" if closing => {
                self.close();
                // An item with nothing in it.
                if self.item.is_some() {
                    self.line.push(Run {
                        text: String::new(),
                        marks: Marks::default(),
                    });
                    self.put();
                }
                self.in_item = false;
            }
            "li" => {
                self.close();
                self.in_item = true;
                let own = attribute(tag, "value").and_then(|n| n.parse().ok());
                self.item = Some(match self.list.as_mut()? {
                    Some(number) => {
                        *number = own.unwrap_or(*number);
                        let this = *number;
                        *number = number.saturating_add(1);
                        format!("{this}. ")
                    }
                    None => "• ".to_string(),
                });
            }
            _ => return None,
        }
        Some(())
    }
}

/// The lines of a mail's HTML, or None when there is something in it that the
/// editor has nothing for: a table, a picture, a color.
pub fn from_html(html: &str) -> Option<Vec<Line>> {
    // The core gives a message as a whole page.
    let lower = html.to_ascii_lowercase();
    let from = lower
        .find("<body")
        .and_then(|at| lower[at..].find('>').map(|end| at + end + 1))
        .unwrap_or(0);
    let to = lower.rfind("</body").filter(|to| *to >= from);
    let mut rest = &html[from..to.unwrap_or(html.len())];
    let mut reader = Reader::default();
    while let Some(at) = rest.find('<') {
        reader.text(&rest[..at]);
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = &comment[comment.find("-->")? + 3..];
            continue;
        }
        let end = rest.find('>')?;
        reader.tag(&rest[1..end])?;
        rest = &rest[end + 1..];
    }
    reader.text(rest);
    reader.close();
    Some(reader.lines)
}

/// The text of `lines`, as the editor shows it.
pub fn plain(lines: &[Line]) -> String {
    lines.iter().map(text_of).collect::<Vec<_>>().join("\n")
}

/// The text of a mail's HTML, whatever is in it: what the editor has nothing
/// for is left out, and what it says in it kept.
pub fn text_of_mail(html: &str) -> String {
    if let Some(lines) = from_html(html) {
        return plain(&lines).trim().to_string();
    }
    let lower = html.to_ascii_lowercase();
    let mut lines = vec![String::new()];
    let add = |lines: &mut Vec<String>, text: &str| {
        let line = lines.last_mut().expect("there is always one");
        for c in text.chars() {
            match c {
                ' ' | '\n' | '\t' | '\r' if line.is_empty() || line.ends_with(' ') => {}
                '\n' | '\t' | '\r' => line.push(' '),
                c => line.push(c),
            }
        }
    };
    let mut at = 0;
    while let Some(open) = html[at..].find('<').map(|open| at + open) {
        add(&mut lines, &html[at..open]);
        let rest = &lower[open..];
        // Of no tag, as in "a < b": said as it is.
        let begins = |c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?');
        if !rest[1..].starts_with(begins) {
            add(&mut lines, "<");
            at = open + 1;
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect();
        // None of what these hold is said in the mail.
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|end| end + 3)
        } else if matches!(name.as_str(), "style" | "script" | "title") {
            let close = rest.find(&format!("</{name}"));
            close.and_then(|close| rest[close..].find('>').map(|end| close + end + 1))
        } else {
            rest.find('>').map(|end| end + 1)
        };
        let begun = lines.last().is_some_and(|line| !line.trim().is_empty());
        match name.trim_matches('/') {
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "hr" => {
                lines.extend([String::new(), String::new()]);
            }
            "div" | "ul" | "ol" | "li" | "table" | "tr" if begun => lines.push(String::new()),
            "br" => lines.push(String::new()),
            "td" | "th" => add(&mut lines, " "),
            _ => {}
        }
        at = end.map_or(html.len(), |end| open + end);
    }
    add(&mut lines, &html[at..]);
    let mut text = String::new();
    for line in lines {
        let line = unescaped(line.trim()).replace('\u{a0}', " ");
        // One blank line at most, and none to begin with.
        if line.trim().is_empty() && (text.is_empty() || text.ends_with("\n\n")) {
            continue;
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text.trim_end().to_string()
}

const BOLD: &str = "bold";
const ITALIC: &str = "italic";
const UNDERLINE: &str = "underline";
const STRIKE: &str = "strike";
const HEADING: &str = "heading";
/// A link's tag is named after its address.
const LINK: &str = "link:";

fn names(marks: &Marks) -> Vec<String> {
    let mut names: Vec<String> = [
        (marks.bold, BOLD),
        (marks.italic, ITALIC),
        (marks.underline, UNDERLINE),
        (marks.strike, STRIKE),
        (marks.heading, HEADING),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| name.to_string())
    .collect();
    names.extend(marks.link.iter().map(|link| format!("{LINK}{link}")));
    names
}

fn marks_at(at: &gtk::TextIter) -> Marks {
    let mut marks = Marks::default();
    for tag in at.tags() {
        let Some(name) = tag.name() else { continue };
        match name.as_str() {
            BOLD => marks.bold = true,
            ITALIC => marks.italic = true,
            UNDERLINE => marks.underline = true,
            STRIKE => marks.strike = true,
            HEADING => marks.heading = true,
            name => {
                if let Some(link) = name.strip_prefix(LINK) {
                    marks.link = Some(link.to_string());
                }
            }
        }
    }
    marks
}

/// The formatting of a message's text view, off until it is switched on.
pub struct Rich {
    view: gtk::TextView,
    on: Cell<bool>,
    /// What is typed next looks like this.
    next: RefCell<Marks>,
    /// Set while the text is changed from here, not by the user.
    held: Cell<bool>,
    /// What was just typed, until it is looked at.
    typed: RefCell<String>,
    pub bar: gtk::Box,
    buttons: RefCell<Vec<(&'static str, gtk::ToggleButton)>>,
    changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// The view's own actions, there while formatting is on.
    actions: gio::SimpleActionGroup,
}

impl Rich {
    pub fn new(view: &gtk::TextView) -> Rc<Rich> {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        bar.add_css_class("format-bar");
        bar.set_visible(false);
        let this = Rc::new(Rich {
            view: view.clone(),
            on: Cell::new(false),
            next: RefCell::default(),
            held: Cell::new(false),
            typed: RefCell::default(),
            bar,
            buttons: RefCell::default(),
            changed: RefCell::default(),
            actions: gio::SimpleActionGroup::new(),
        });
        let link = gio::SimpleAction::new("link", None);
        let weak = Rc::downgrade(&this);
        link.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.edit_link();
            }
        });
        this.actions.add_action(&link);
        this.fill_bar();
        this.follow();
        this
    }

    pub fn is_on(&self) -> bool {
        self.on.get()
    }

    /// Told when only the formatting changes, which the text doesn't tell.
    pub fn connect_changed(&self, run: impl Fn() + 'static) {
        self.changed.replace(Some(Rc::new(run)));
    }

    fn tell(&self) {
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    /// Switch formatting on, or off, which takes what there is away.
    pub fn set_on(&self, on: bool) {
        if self.on.replace(on) == on {
            return;
        }
        self.bar.set_visible(on);
        let actions = on.then_some(&self.actions);
        self.view.insert_action_group("rich", actions);
        if !on {
            let buffer = self.view.buffer();
            buffer.remove_all_tags(&buffer.start_iter(), &buffer.end_iter());
            self.next.replace(Marks::default());
        }
        self.show_marks();
        self.tell();
    }

    fn tag(&self, name: &str) -> gtk::TextTag {
        let table = self.view.buffer().tag_table();
        if let Some(tag) = table.lookup(name) {
            return tag;
        }
        let tag = gtk::TextTag::new(Some(name));
        match name {
            BOLD => tag.set_weight(700),
            ITALIC => tag.set_style(gtk::pango::Style::Italic),
            UNDERLINE => tag.set_underline(gtk::pango::Underline::Single),
            STRIKE => tag.set_strikethrough(true),
            HEADING => {
                tag.set_weight(700);
                tag.set_scale(1.35);
            }
            _ => {
                tag.set_underline(gtk::pango::Underline::Single);
                let accent = adw::StyleManager::default().accent_color_rgba();
                tag.set_foreground_rgba(Some(&accent));
            }
        }
        table.add(&tag);
        tag
    }

    fn put_marks(&self, marks: &Marks, from: &gtk::TextIter, to: &gtk::TextIter) {
        let buffer = self.view.buffer();
        for name in names(marks) {
            buffer.apply_tag(&self.tag(&name), from, to);
        }
    }

    /// The text as it is, with its formatting.
    pub fn lines(&self) -> Vec<Line> {
        let buffer = self.view.buffer();
        let mut lines = vec![Line::new()];
        let mut at = buffer.start_iter();
        while !at.is_end() {
            let mut next = at;
            next.forward_to_tag_toggle(None::<&gtk::TextTag>);
            let marks = marks_at(&at);
            let stretch = buffer.text(&at, &next, false);
            for (index, text) in stretch.split('\n').enumerate() {
                if index > 0 {
                    lines.push(Line::new());
                }
                if let Some(line) = lines.last_mut().filter(|_| !text.is_empty()) {
                    match line.last_mut() {
                        Some(run) if run.marks == marks => run.text.push_str(text),
                        _ => line.push(Run {
                            text: text.to_string(),
                            marks: marks.clone(),
                        }),
                    }
                }
            }
            at = next;
        }
        lines
    }

    /// Show the formatting of `lines`, whose text is in the view's from
    /// `offset` on.
    pub fn show(&self, lines: &[Line], mut offset: i32) {
        for line in lines {
            offset = self.show_line(offset, line) + 1;
        }
    }

    /// The formatting of one line, which begins at `offset`. Where it ends.
    fn show_line(&self, mut offset: i32, line: &Line) -> i32 {
        let buffer = self.view.buffer();
        for run in line {
            let end = offset + run.text.chars().count() as i32;
            let (from, to) = (buffer.iter_at_offset(offset), buffer.iter_at_offset(end));
            self.put_marks(&run.marks, &from, &to);
            offset = end;
        }
        offset
    }

    /// Show the formatting of a signature on its text, where the message has
    /// it, and no other: what stayed of the one before may have had its own.
    pub fn show_signature(&self, html: &str) {
        if !self.on.get() {
            return;
        }
        let buffer = self.view.buffer();
        let whole = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let signature = super::signature::to_text(html);
        if signature.is_empty() {
            return;
        }
        let Some(at) = super::signature::place(&whole, &signature) else {
            return;
        };
        let offset = whole[..at].chars().count() + 2;
        let end = offset + signature.chars().count();
        buffer.remove_all_tags(
            &buffer.iter_at_offset(offset as i32),
            &buffer.iter_at_offset(end as i32),
        );
        let lines = from_html(html).unwrap_or_default();
        // Its text has no blank lines between paragraphs, the lines do.
        let mut lines = lines.iter().filter(|line| !line.is_empty());
        let mut offset = offset;
        for text in signature.split('\n') {
            if !text.is_empty() {
                match lines.next() {
                    Some(line) if text_of(line) == text => {
                        self.show_line(offset as i32, line);
                    }
                    // A list has no signs in it: only its text is there.
                    _ => {}
                }
            }
            offset += text.chars().count() + 1;
        }
    }

    /// Change the text to `text`, leaving the formatting of what stays.
    pub fn replace_text(&self, text: &str) {
        let buffer = self.view.buffer();
        let old = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), text.chars().collect());
        let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let tail = old[same..]
            .iter()
            .rev()
            .zip(new[same..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let held = self.held.replace(true);
        buffer.begin_user_action();
        let mut from = buffer.iter_at_offset(same as i32);
        let mut to = buffer.iter_at_offset((old.len() - tail) as i32);
        buffer.delete(&mut from, &mut to);
        let between: String = new[same..new.len() - tail].iter().collect();
        buffer.insert(&mut from, &between);
        buffer.end_user_action();
        self.held.set(held);
    }

    fn fill_bar(self: &Rc<Self>) {
        for (name, icon, tooltip) in [
            (
                BOLD,
                "format-text-bold-symbolic",
                with_keys("composer.toolbar.bold", "Ctrl+B"),
            ),
            (
                ITALIC,
                "format-text-italic-symbolic",
                with_keys("composer.toolbar.italic", "Ctrl+I"),
            ),
            (
                UNDERLINE,
                "format-text-underline-symbolic",
                with_keys("composer.toolbar.underline", "Ctrl+U"),
            ),
            (
                STRIKE,
                "format-text-strikethrough-symbolic",
                t("composer.toolbar.strikethrough").to_string(),
            ),
            ("", "", String::new()),
            (HEADING, "", t("composer.toolbar.heading").to_string()),
            (
                "bullets",
                "view-list-bullet-symbolic",
                t("composer.toolbar.bulletList").to_string(),
            ),
            (
                "numbers",
                "view-list-ordered-symbolic",
                t("composer.toolbar.numberedList").to_string(),
            ),
            (
                "quote",
                "format-indent-more-symbolic",
                t("composer.toolbar.quote").to_string(),
            ),
            (
                LINK,
                "meron-link-symbolic",
                with_keys("composer.toolbar.link", "Ctrl+K"),
            ),
        ] {
            if name.is_empty() {
                self.bar
                    .append(&gtk::Separator::new(gtk::Orientation::Vertical));
                continue;
            }
            let button = gtk::ToggleButton::builder()
                .tooltip_text(tooltip)
                .css_classes(["flat"])
                // The text keeps the keyboard, and its selection.
                .focus_on_click(false)
                .build();
            if icon.is_empty() {
                button.set_label("H");
                button.add_css_class("heading");
            } else {
                button.set_icon_name(icon);
            }
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.press(name);
                }
            });
            self.bar.append(&button);
            self.buttons.borrow_mut().push((name, button));
        }
        let typed = gtk::Label::builder()
            .label("**bold**  *italic*  ~~strike~~\n# heading  - list  1. list  > quote")
            .css_classes(["monospace"])
            .build();
        let hint = gtk::Box::new(gtk::Orientation::Vertical, 6);
        hint.append(&super::label(
            t("composer.toolbar.markdownHint"),
            &["dim-label", "caption"],
        ));
        hint.append(&typed);
        let help = gtk::MenuButton::builder()
            .icon_name("help-about-symbolic")
            .tooltip_text(t("composer.toolbar.markdown"))
            .css_classes(["flat"])
            .halign(gtk::Align::End)
            .hexpand(true)
            .popover(&gtk::Popover::builder().child(&hint).build())
            .build();
        self.bar.append(&help);
    }

    /// What a button of the bar, or its key, does.
    fn press(self: &Rc<Self>, name: &'static str) {
        match name {
            LINK => return self.edit_link(),
            HEADING => self.toggle_heading(),
            "bullets" => self.toggle_start(Start::Bullet),
            "numbers" => self.toggle_start(Start::Number(1)),
            "quote" => self.toggle_start(Start::Quote),
            _ => self.toggle(name),
        }
        self.show_marks();
        self.view.grab_focus();
        self.tell();
    }

    fn toggle(&self, name: &str) {
        let buffer = self.view.buffer();
        let Some((from, to)) = buffer.selection_bounds() else {
            let mut next = self.next.borrow_mut();
            let mark = match name {
                BOLD => &mut next.bold,
                ITALIC => &mut next.italic,
                UNDERLINE => &mut next.underline,
                _ => &mut next.strike,
            };
            *mark = !*mark;
            return;
        };
        let tag = self.tag(name);
        // Off only where all of it has it.
        let mut end = from;
        let all = from.has_tag(&tag) && (!end.forward_to_tag_toggle(Some(&tag)) || end >= to);
        if all {
            buffer.remove_tag(&tag, &from, &to);
        } else {
            buffer.apply_tag(&tag, &from, &to);
        }
        self.next.replace(self.marks_here());
    }

    /// The lines the selection, or the cursor, is in.
    fn chosen_lines(&self) -> std::ops::RangeInclusive<i32> {
        let buffer = self.view.buffer();
        match buffer.selection_bounds() {
            Some((from, to)) => {
                // One only reached the start of isn't in it.
                let last = if to.starts_line() && to.line() > from.line() {
                    to.line() - 1
                } else {
                    to.line()
                };
                from.line()..=last
            }
            None => {
                let line = buffer.iter_at_mark(&buffer.get_insert()).line();
                line..=line
            }
        }
    }

    fn line_bounds(&self, line: i32) -> (gtk::TextIter, gtk::TextIter) {
        let buffer = self.view.buffer();
        let from = buffer
            .iter_at_line(line)
            .unwrap_or_else(|| buffer.end_iter());
        let mut to = from;
        if !to.ends_line() {
            to.forward_to_line_end();
        }
        (from, to)
    }

    fn line_text(&self, line: i32) -> String {
        let (from, to) = self.line_bounds(line);
        self.view.buffer().text(&from, &to, false).to_string()
    }

    fn toggle_heading(&self) {
        let buffer = self.view.buffer();
        let tag = self.tag(HEADING);
        let lines = self.chosen_lines();
        let on = !self.next.borrow().heading;
        for line in lines {
            let (from, to) = self.line_bounds(line);
            if on {
                buffer.apply_tag(&tag, &from, &to);
            } else {
                buffer.remove_tag(&tag, &from, &to);
            }
        }
        self.next.borrow_mut().heading = on;
    }

    /// Make the chosen lines a list or a quote, or plain again if they are.
    fn toggle_start(&self, start: Start) {
        let same = |other: Start| match start {
            Start::Number(_) => matches!(other, Start::Number(_)),
            _ => other == start,
        };
        let lines = self.chosen_lines();
        let all = lines
            .clone()
            .all(|line| same(start_of(&self.line_text(line)).0));
        let buffer = self.view.buffer();
        let held = self.held.replace(true);
        buffer.begin_user_action();
        for (number, line) in lines.enumerate() {
            let (kind, count) = start_of(&self.line_text(line));
            // A quote goes around what a line is; one list takes another's
            // place.
            let goes = all || (start != Start::Quote && kind != Start::Quote);
            if goes && count > 0 {
                let (mut from, _) = self.line_bounds(line);
                let mut to = from;
                to.forward_chars(count as i32);
                buffer.delete(&mut from, &mut to);
            }
            if !all {
                let begins = match start {
                    Start::Bullet => "• ".to_string(),
                    Start::Number(_) => format!("{}. ", number + 1),
                    _ => "> ".to_string(),
                };
                let (mut from, _) = self.line_bounds(line);
                buffer.insert(&mut from, &begins);
            }
        }
        buffer.end_user_action();
        self.held.set(held);
    }

    /// How the text at the cursor looks: as what is before it, on its line.
    fn marks_here(&self) -> Marks {
        let buffer = self.view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        let mut before = at;
        let mut marks = if at.starts_line() || !before.backward_char() {
            if at.ends_line() {
                Marks::default()
            } else {
                marks_at(&at)
            }
        } else {
            marks_at(&before)
        };
        // A link ends where it ends.
        if marks.link != marks_at(&at).link {
            marks.link = None;
        }
        marks
    }

    /// Show on the buttons how the text at the cursor looks.
    fn show_marks(&self) {
        let next = self.next.borrow().clone();
        let start = start_of(&self.line_text(*self.chosen_lines().start())).0;
        for (name, button) in self.buttons.borrow().iter() {
            button.set_active(match *name {
                BOLD => next.bold,
                ITALIC => next.italic,
                UNDERLINE => next.underline,
                STRIKE => next.strike,
                HEADING => next.heading,
                "bullets" => start == Start::Bullet,
                "numbers" => matches!(start, Start::Number(_)),
                "quote" => start == Start::Quote,
                _ => next.link.is_some(),
            });
        }
    }

    /// Follow what the user types and where the cursor goes.
    fn follow(self: &Rc<Self>) {
        let buffer = self.view.buffer();
        let this = Rc::downgrade(self);
        buffer.connect_mark_set(move |buffer, _, mark| {
            if let Some(this) = this.upgrade()
                && this.on.get()
                && !this.held.get()
                && *mark == buffer.get_insert()
            {
                this.next.replace(this.marks_here());
                this.show_marks();
            }
        });
        let this = Rc::downgrade(self);
        buffer.connect_closure(
            "insert-text",
            true,
            glib::closure_local!(move |buffer: gtk::TextBuffer,
                                       end: gtk::TextIter,
                                       text: &str,
                                       _: i32| {
                let Some(this) = this.upgrade() else { return };
                if !this.on.get() || this.held.get() {
                    return;
                }
                let mut from = end;
                from.backward_chars(text.chars().count() as i32);
                // Only as chosen, whatever it was typed into.
                let mut marks = this.next.borrow().clone();
                buffer.remove_all_tags(&from, &end);
                this.put_marks(&marks, &from, &end);
                if text.contains('\n') {
                    marks.heading = false;
                    this.next.replace(marks);
                }
                this.typed.replace(text.to_string());
            }),
        );
        let this = Rc::downgrade(self);
        buffer.connect_end_user_action(move |_| {
            let Some(this) = this.upgrade() else { return };
            let typed = this.typed.take();
            if typed.is_empty() || this.held.replace(true) {
                return;
            }
            match typed.as_str() {
                "\n" => this.go_on_with_list(),
                " " => this.start_from_typed(),
                "*" | "~" | "_" => this.marks_from_typed(),
                _ => {}
            }
            this.held.set(false);
            this.show_marks();
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, code, modifiers| {
            let Some(this) = this.upgrade().filter(|this| this.on.get()) else {
                return glib::Propagation::Proceed;
            };
            let key = super::hotkeys::latin(key, code).unwrap_or(key);
            let held = modifiers & gtk::accelerator_get_default_mod_mask();
            let name = match key.to_lower() {
                _ if held != gdk::ModifierType::CONTROL_MASK => None,
                gdk::Key::b => Some(BOLD),
                gdk::Key::i => Some(ITALIC),
                gdk::Key::u => Some(UNDERLINE),
                gdk::Key::k => Some(LINK),
                _ => None,
            };
            match name {
                Some(name) => {
                    this.press(name);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        self.view.add_controller(keys);
    }

    /// Enter in a list begins its next item; in one with nothing in it, it
    /// ends the list.
    fn go_on_with_list(&self) {
        let buffer = self.view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        if at.line() == 0 {
            return;
        }
        let above = self.line_text(at.line() - 1);
        let (start, count) = start_of(&above);
        let begins = match start {
            Start::Bullet => "• ".to_string(),
            Start::Number(number) => format!("{}. ", number + 1),
            Start::Quote => "> ".to_string(),
            Start::Plain => return,
        };
        buffer.begin_user_action();
        if above.chars().count() == count {
            let (mut from, _) = self.line_bounds(at.line() - 1);
            let mut to = at;
            buffer.delete(&mut from, &mut to);
        } else {
            let mut at = at;
            buffer.insert(&mut at, &begins);
        }
        buffer.end_user_action();
    }

    /// "- " begins a list and "# " a heading.
    fn start_from_typed(&self) {
        let buffer = self.view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        let (mut from, _) = self.line_bounds(at.line());
        let before = buffer.text(&from, &at, false).to_string();
        let mut at = at;
        match before.as_str() {
            "- " | "* " | "+ " => {
                buffer.begin_user_action();
                buffer.delete(&mut from, &mut at);
                buffer.insert(&mut from, "• ");
                buffer.end_user_action();
            }
            "# " | "## " | "### " => {
                buffer.begin_user_action();
                buffer.delete(&mut from, &mut at);
                let (from, to) = self.line_bounds(from.line());
                buffer.apply_tag(&self.tag(HEADING), &from, &to);
                buffer.end_user_action();
                self.next.borrow_mut().heading = true;
            }
            _ => {}
        }
    }

    /// "**bold**" and the like become what they say as they are closed.
    fn marks_from_typed(&self) {
        let buffer = self.view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        let (from, _) = self.line_bounds(at.line());
        let before = buffer.text(&from, &at, false).to_string();
        let Some((name, sign, length)) = closed(&before) else {
            return;
        };
        let end = at.offset();
        let start = end - (length + 2 * sign) as i32;
        buffer.begin_user_action();
        let mut first = buffer.iter_at_offset(end - sign as i32);
        let mut last = buffer.iter_at_offset(end);
        buffer.delete(&mut first, &mut last);
        let mut first = buffer.iter_at_offset(start);
        let mut last = buffer.iter_at_offset(start + sign as i32);
        buffer.delete(&mut first, &mut last);
        let first = buffer.iter_at_offset(start);
        let last = buffer.iter_at_offset(start + length as i32);
        buffer.apply_tag(&self.tag(name), &first, &last);
        buffer.end_user_action();
    }

    /// The link at the cursor, and where it is.
    fn link_here(&self) -> Option<(String, gtk::TextIter, gtk::TextIter)> {
        let buffer = self.view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        let mut inside = at;
        if marks_at(&inside).link.is_none() && !inside.backward_char() {
            return None;
        }
        let link = marks_at(&inside).link?;
        let tag = self.tag(&format!("{LINK}{link}"));
        let (mut from, mut to) = (inside, inside);
        if !from.starts_tag(Some(&tag)) {
            from.backward_to_tag_toggle(Some(&tag));
        }
        to.forward_to_tag_toggle(Some(&tag));
        Some((link, from, to))
    }

    /// Ask for a link's text and address.
    pub fn edit_link(self: &Rc<Self>) {
        self.show_marks();
        let buffer = self.view.buffer();
        let here = self.link_here();
        let (from, to) = match (buffer.selection_bounds(), &here) {
            (Some(chosen), _) => chosen,
            (None, Some((_, from, to))) => (*from, *to),
            (None, None) => {
                let at = buffer.iter_at_mark(&buffer.get_insert());
                (at, at)
            }
        };
        let had = buffer.text(&from, &to, false).to_string();
        let (from, to) = (from.offset(), to.offset());
        let old = here.map(|(link, _, _)| link);
        let text = adw::EntryRow::builder()
            .title(t("composer.link.text"))
            .build();
        // One line can't hold several: they stay as they are.
        let several = had.contains('\n');
        if several {
            text.set_visible(false);
        } else {
            text.set_text(&had);
        }
        let address = adw::EntryRow::builder()
            .title(t("composer.link.url"))
            .text(old.as_deref().unwrap_or_default())
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let group = adw::PreferencesGroup::new();
        group.add(&text);
        group.add(&address);
        let this = Rc::downgrade(self);
        let (typed, to_where) = (text.clone(), address.clone());
        let send = move || {
            let link = address_of(&to_where.text());
            let text = typed.text().to_string();
            let done = match link {
                None => Err(fill_in("composer.link.url")),
                Some(link) => {
                    if let Some(this) = this.upgrade() {
                        let text = if text.trim().is_empty() {
                            to_where.text().trim().to_string()
                        } else {
                            text
                        };
                        let text = (!several && text != had).then_some(text);
                        this.put_link(from, to, text.as_deref(), Some(&link));
                    }
                    Ok(())
                }
            };
            async move { done }
        };
        let action = if old.is_some() {
            t("buttons.save")
        } else {
            t("common.add")
        };
        let (dialog, _) = crate::feeds::form(t("composer.toolbar.link"), action, &[&group], send);
        if old.is_some() {
            let remove = adw::ButtonRow::builder()
                .title(t("composer.link.remove"))
                .build();
            remove.add_css_class("destructive-action");
            let (this, closing) = (Rc::downgrade(self), dialog.downgrade());
            remove.connect_activated(move |_| {
                if let Some(this) = this.upgrade() {
                    this.put_link(from, to, None, None);
                }
                if let Some(dialog) = closing.upgrade() {
                    dialog.force_close();
                }
            });
            group.add(&remove);
        }
        let back = self.view.downgrade();
        dialog.connect_closed(move |_| {
            if let Some(view) = back.upgrade() {
                view.grab_focus();
            }
        });
        dialog.present(Some(&self.view));
        address.grab_focus();
    }

    fn put_link(&self, from: i32, to: i32, text: Option<&str>, link: Option<&str>) {
        let buffer = self.view.buffer();
        let held = self.held.replace(true);
        buffer.begin_user_action();
        let mut first = buffer.iter_at_offset(from);
        let mut last = buffer.iter_at_offset(to);
        let mut marks = if from == to {
            self.next.borrow().clone()
        } else {
            marks_at(&first)
        };
        marks.link = link.map(str::to_string);
        if let Some(text) = text {
            buffer.delete(&mut first, &mut last);
            buffer.insert(&mut first, text);
            let from = buffer.iter_at_offset(from);
            // Within another link, it came with that one's.
            buffer.remove_all_tags(&from, &first);
            self.put_marks(&marks, &from, &first);
        } else {
            let mut at = first;
            // Whatever links are in it, take theirs off.
            while at < last {
                let mut next = at;
                next.forward_to_tag_toggle(None::<&gtk::TextTag>);
                let end = if next > last { last } else { next };
                for tag in at.tags() {
                    if tag.name().is_some_and(|name| name.starts_with(LINK)) {
                        buffer.remove_tag(&tag, &at, &end);
                    }
                }
                at = next;
            }
            if let Some(link) = link {
                buffer.apply_tag(&self.tag(&format!("{LINK}{link}")), &first, &last);
            }
        }
        buffer.end_user_action();
        self.held.set(held);
        self.next.borrow_mut().link = None;
        self.show_marks();
        self.tell();
    }
}

/// The formatting `before` ends by closing: its tag, how long its sign is,
/// and how long what it is on.
fn closed(before: &str) -> Option<(&'static str, usize, usize)> {
    for (sign, name) in [
        ("**", BOLD),
        ("__", BOLD),
        ("~~", STRIKE),
        ("*", ITALIC),
        ("_", ITALIC),
    ] {
        let Some(inside) = before.strip_suffix(sign) else {
            continue;
        };
        let mark = sign.chars().next()?;
        let Some(at) = inside.rfind(sign) else {
            // Half of "**bold*", still being closed.
            continue;
        };
        let text = &inside[at + sign.len()..];
        let ahead = inside[..at].chars().next_back();
        // "2 * 3 * 4" and "a_name_here" aren't meant.
        let apart = ahead.is_none_or(|c| !c.is_alphanumeric() && c != mark);
        let whole =
            !text.is_empty() && !text.starts_with([' ', mark]) && !text.ends_with([' ', mark]);
        if apart && whole {
            return Some((name, sign.len(), text.chars().count()));
        }
        if sign.len() == 2 {
            return None;
        }
    }
    None
}

/// An address as a link takes it: the web's unless it says otherwise. None
/// for what is no address, or one to run something with.
fn address_of(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let lower = typed.to_lowercase();
    if ["https://", "http://", "mailto:", "tel:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Some(typed.to_string());
    }
    if lower.contains("://") || lower.starts_with("javascript:") || lower.starts_with("data:") {
        return None;
    }
    if typed.contains('@') && !typed.contains('/') {
        return Some(format!("mailto:{typed}"));
    }
    Some(format!("https://{typed}"))
}

impl Window {
    /// The switch between plain and formatted text of a message.
    pub fn rich_switch(self: &Rc<Self>, rich: &Rc<Rich>) -> gtk::ToggleButton {
        let switch = gtk::ToggleButton::builder()
            .icon_name("format-text-rich-symbolic")
            .css_classes(["flat"])
            .focus_on_click(false)
            .active(rich.is_on())
            .build();
        let say = |switch: &gtk::ToggleButton| {
            switch.set_tooltip_text(Some(if switch.is_active() {
                t("composer.actions.switchToPlainText")
            } else {
                t("composer.actions.switchToRichText")
            }));
        };
        say(&switch);
        let (w, rich) = (Rc::downgrade(self), Rc::downgrade(rich));
        switch.connect_active_notify(move |switch| {
            say(switch);
            let (Some(w), Some(rich)) = (w.upgrade(), rich.upgrade()) else {
                return;
            };
            let marked = rich
                .lines()
                .iter()
                .flatten()
                .any(|run| run.marks != Marks::default());
            if switch.is_active() || !marked {
                return rich.set_on(switch.is_active());
            }
            let switch = switch.clone();
            glib::spawn_future_local(async move {
                let title = t("composer.actions.switchToPlainText");
                let body = t("composer.losesFormatting");
                if ask::confirm(&w.front(), title, body, t("common.change"), true).await {
                    rich.set_on(false);
                } else {
                    switch.set_active(true);
                }
            });
        });
        switch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, name: &str) -> Run {
        let mut marks = Marks::default();
        match name {
            BOLD => marks.bold = true,
            ITALIC => marks.italic = true,
            HEADING => marks.heading = true,
            "" => {}
            link => marks.link = Some(link.to_string()),
        }
        Run {
            text: text.to_string(),
            marks,
        }
    }

    fn lines(text: &str) -> Vec<Line> {
        text.split('\n')
            .map(|line| match line {
                "" => Line::new(),
                line => vec![run(line, "")],
            })
            .collect()
    }

    #[test]
    fn text_becomes_paragraphs_lists_and_quotes() {
        let html = |text: &str| to_html(&lines(text));
        assert_eq!(html("Hi\nthere\n\nBye"), "<p>Hi<br>there</p><p>Bye</p>");
        assert_eq!(html("a\n\n\nb"), "<p>a</p><p><br></p><p><br></p><p>b</p>");
        assert_eq!(
            html("To do:\n• one\n• two\n3. c"),
            "<p>To do:</p><ul><li>one</li><li>two</li></ul><ol start=\"3\"><li>c</li></ol>"
        );
        assert_eq!(
            html("> a\n>\n> > b"),
            "<blockquote type=\"cite\"><p>a</p><p><br></p>\
             <blockquote type=\"cite\"><p>b</p></blockquote></blockquote>"
        );
        assert_eq!(html("a < b  &"), "<p>a &lt; b&nbsp; &amp;</p>");
        assert_eq!(
            html("24. December\n31. December\n32. c"),
            "<ol start=\"24\"><li>December</li><li value=\"31\">December</li><li>c</li></ol>"
        );
        // Not an item: a year.
        assert_eq!(html("2026. Then"), "<p>2026. Then</p>");
    }

    #[test]
    fn a_mail_of_html_alone_has_a_text() {
        assert_eq!(text_of_mail("<p>Only <b>in HTML</b></p>"), "Only in HTML");
        // With what the editor can't show.
        assert_eq!(
            text_of_mail(
                "<html><head><title>No</title></head><body><style>p { color: red }</style>\
                 <!-- <p>nor this --><table><tr><td>Tea &amp;\n  cake</td><td>\u{a3}5</td></tr>\
                 <tr><td>Été</td></tr></table><p></p><div><div>Bye<br>Ann&nbsp;&lt;3</div></div>\
                 <script>if (a > b) {}</script></body></html>"
            ),
            "Tea & cake \u{a3}5\nÉté\n\nBye\nAnn <3"
        );
        assert_eq!(text_of_mail("<table><img src=x></table>"), "");
        assert_eq!(
            text_of_mail("<table><td>1 < 2, <b>but</b> 3 <4</td></table>"),
            "1 < 2, but 3 <4"
        );
        // The end of a head may be left out.
        assert_eq!(
            text_of_mail(
                "<html><head><meta charset=utf-8><title>No</title><body><table>Hi</table>"
            ),
            "Hi"
        );
    }

    #[test]
    fn what_is_written_reads_back() {
        for text in [
            "",
            "Hi",
            "Hi\nthere\n\nBye",
            "a\n\n\nb",
            "\na\n",
            "To do:\n• one\n• two\n\n3. c\n4. d\nEnd",
            "• a\n• b",
            "24. December\n31. December\n1. January",
            "> a\n>\n> b\n>\n>\n> c\nd",
            "> > deep\n> less",
            "> • a\n> • b\n> text",
            "a  b",
        ] {
            let lines = lines(text);
            let read = from_html(&to_html(&lines)).unwrap();
            assert_eq!(plain(&read), text);
        }
        let marked = vec![
            vec![run("Plan", HEADING)],
            vec![
                run("See ", ""),
                run("this", "https://example.org/?a=1&b=\"2\""),
                run(" now", BOLD),
            ],
            vec![run("• ", ""), run("so", ITALIC)],
        ];
        assert_eq!(from_html(&to_html(&marked)).unwrap(), marked);
    }

    #[test]
    fn what_the_editor_cant_show_is_told() {
        for html in [
            "<p>a <img src=\"x\"></p>",
            "<table><tr><td>a</td></tr></table>",
            "<p style=\"color: red\">a</p>",
            "<ul><li>a<ul><li>b</li></ul></li></ul>",
        ] {
            assert_eq!(from_html(html), None, "{html}");
        }
        // As Meron's own editor writes it.
        let read = from_html(
            "<html><head><style>p{}</style></head><body><p>Hi</p><p></p>\
             <ul><li><p>a&#39;s</p></li></ul></body></html>",
        );
        assert_eq!(plain(&read.unwrap()), "Hi\n\n• a's");
    }

    #[test]
    fn only_formatting_makes_it_formatted() {
        assert!(!is_formatted(&lines("Hi\n\n> quoted\nBye")));
        assert!(is_formatted(&lines("• one")));
        assert!(is_formatted(&[vec![run("a", BOLD)]]));
    }

    #[test]
    fn typed_signs_format_what_is_between_them() {
        assert_eq!(closed("so **bold**"), Some((BOLD, 2, 4)));
        assert_eq!(closed("so **bold*"), None);
        assert_eq!(closed("*it*"), Some((ITALIC, 1, 2)));
        assert_eq!(closed("~~gone~~"), Some((STRIKE, 2, 4)));
        assert_eq!(closed("2 * 3 *"), None);
        assert_eq!(closed("a_name_"), None);
        assert_eq!(closed("****"), None);
    }

    #[test]
    fn an_address_is_the_webs_unless_it_says_otherwise() {
        assert_eq!(
            address_of("example.org").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(address_of(" a@b.org ").as_deref(), Some("mailto:a@b.org"));
        assert_eq!(address_of("http://x").as_deref(), Some("http://x"));
        assert_eq!(address_of("javascript:alert(1)"), None);
        assert_eq!(address_of("two words"), None);
    }
}
