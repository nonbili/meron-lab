//! A chat message's text: its runs with their styles, links and mentions, as
//! labels, with code and quotes apart. What a spoiler hides isn't there until
//! it is uncovered.

use super::chats::has_style;
use super::str_of;
use adw::prelude::*;
use gtk::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The most a line of a message holds, in characters.
const LINE: i32 = 64;

/// A part of a text drawn by itself.
#[derive(Debug, PartialEq)]
enum Part {
    /// Pango markup.
    Text(String),
    Quote(String),
    Code(String),
}

/// What a label's link does here, beside opening an address.
const SPOILER: &str = "spoiler:";
const PERSON: &str = "person:";

/// Whether a message may open it: never a local file or a script.
pub fn is_safe_link(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["https:", "http:", "mailto:", "tel:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The addresses in a text, by where they start and end, for services that
/// don't mark them.
fn bare_links(text: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = ["https://", "http://", "www."]
        .iter()
        .filter_map(|lead| text[at..].find(lead))
        .min()
        .map(|start| at + start)
    {
        let rest = &text[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || c.is_control() || "<>\"“”「」".contains(c))
            .unwrap_or(rest.len());
        // What ends a sentence isn't part of the address, nor is a bracket
        // that was opened before it.
        let mut url = &rest[..end];
        while let Some(last) = url.chars().next_back() {
            let closes =
                |open: char| last != open && url.matches(last).count() > url.matches(open).count();
            let ends = match last {
                ')' => closes('('),
                ']' => closes('['),
                '}' => closes('{'),
                last => ".,;:!?'’…*_~|".contains(last),
            };
            if !ends {
                break;
            }
            url = &url[..url.len() - last.len_utf8()];
        }
        let lead = if url.starts_with("www.") {
            "www."
        } else {
            &url[..url.find("//").map_or(0, |at| at + 2)]
        };
        let inside = text[..start].chars().next_back().is_some_and(is_word);
        if !inside && !lead.is_empty() && url.len() > lead.len() {
            found.push((start, start + url.len()));
        }
        at = start + end.max(1);
    }
    found
}

/// The @names in a text, which on Telegram say whom they mean by themselves.
fn telegram_names(text: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices('@') {
        let before = text[..start].chars().next_back();
        if before.is_some_and(|c| is_word(c) || "@./".contains(c)) {
            continue;
        }
        let rest = &text[start + 1..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let after = rest[end..].chars().next();
        let known = (3..=32).contains(&end)
            && rest.starts_with(|c: char| c.is_ascii_alphabetic())
            && !after.is_some_and(|c| is_word(c) || c == '@');
        if known {
            found.push((start, start + 1 + end));
        }
    }
    found
}

fn escaped(text: &str) -> String {
    glib::markup_escape_text(&text.replace('\0', "\u{fffd}")).to_string()
}

/// Whom a text mentions: how the service names them, and how the text does.
type People = Vec<(String, String)>;

fn person_link(actor: &str, shown: &str, people: &mut People) -> String {
    people.push((actor.to_string(), shown.to_string()));
    format!(
        "<a href=\"{PERSON}{}\" title=\"{}\">{}</a>",
        people.len() - 1,
        escaped(shown),
        escaped(shown)
    )
}

/// Text with the addresses in it as links, and on Telegram the names.
fn linked(text: &str, names: bool, people: &mut People) -> String {
    let mut out = String::new();
    let mut plain = |out: &mut String, part: &str| {
        let mut at = 0;
        let named = if names {
            telegram_names(part)
        } else {
            Vec::new()
        };
        for (start, end) in named {
            out.push_str(&escaped(&part[at..start]));
            let name = &part[start..end];
            out.push_str(&person_link(name, name, people));
            at = end;
        }
        out.push_str(&escaped(&part[at..]));
    };
    let mut at = 0;
    for (start, end) in bare_links(text) {
        plain(&mut out, &text[at..start]);
        let url = &text[start..end];
        let scheme = if url.starts_with("www.") {
            "https://"
        } else {
            ""
        };
        let url = escaped(url);
        out.push_str(&format!("<a href=\"{scheme}{url}\">{url}</a>"));
        at = end;
    }
    plain(&mut out, &text[at..]);
    out
}

fn run_markup(run: &Value, names: bool, uncovered: bool, people: &mut People) -> String {
    let (text, url) = (str_of(run, "text"), str_of(run, "url"));
    let has = |style: &str| has_style(run, style);
    if has("spoiler") && !uncovered {
        let hidden: String = text
            .chars()
            .map(|c| if c.is_whitespace() { c } else { '▒' })
            .collect();
        return format!(
            "<a href=\"{SPOILER}\" title=\"Hidden text. Click to show it.\">{hidden}</a>"
        );
    }
    let actor = str_of(run, "actor");
    let mut markup = if !url.is_empty() && is_safe_link(&url) {
        // Its words may say something else, so the address is its tooltip.
        let url = escaped(&url);
        format!("<a href=\"{url}\" title=\"{url}\">{}</a>", escaped(&text))
    } else if !url.is_empty() {
        escaped(&text)
    } else if has("mention") && !actor.is_empty() {
        person_link(&actor, &text, people)
    } else if has("mention") {
        // One of everybody, or from before it was kept whose it is.
        format!("<b>{}</b>", escaped(&text))
    } else if has("code") || has("pre") {
        format!("<tt>{}</tt>", escaped(&text))
    } else {
        linked(&text, names, people)
    };
    for (style, tag) in [
        ("bold", "b"),
        ("italic", "i"),
        ("underline", "u"),
        ("strikethrough", "s"),
    ] {
        if has(style) {
            markup = format!("<{tag}>{markup}</{tag}>");
        }
    }
    markup
}

/// A message's text, in the parts it is drawn in.
fn parts(runs: &[Value], names: bool, uncovered: bool) -> (Vec<Part>, People) {
    let mut parts: Vec<Part> = Vec::new();
    let mut people = People::new();
    for run in runs {
        if has_style(run, "pre") && !has_style(run, "spoiler") {
            let text = str_of(run, "text");
            match parts.last_mut() {
                Some(Part::Code(code)) => code.push_str(&text),
                _ => parts.push(Part::Code(text)),
            }
            continue;
        }
        let markup = run_markup(run, names, uncovered, &mut people);
        let quote = has_style(run, "quote");
        match parts.last_mut() {
            Some(Part::Quote(text)) if quote => text.push_str(&markup),
            Some(Part::Text(text)) if !quote => text.push_str(&markup),
            _ if quote => parts.push(Part::Quote(markup)),
            _ => parts.push(Part::Text(markup)),
        }
    }
    // Each is on lines of its own, whose breaks aren't shown as well.
    if parts.len() > 1 {
        for part in &mut parts {
            let (Part::Text(text) | Part::Quote(text) | Part::Code(text)) = part;
            *text = text.trim_matches('\n').to_string();
        }
        parts.retain(|part| {
            let (Part::Text(text) | Part::Quote(text) | Part::Code(text)) = part;
            !text.trim().is_empty()
        });
    }
    (parts, people)
}

fn code_block(text: &str) -> gtk::Overlay {
    let code = gtk::Label::builder()
        .label(text.replace('\0', "\u{fffd}"))
        .selectable(true)
        .xalign(0.0)
        .css_classes(["monospace", "chat-code"])
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_width(520)
        .child(&code)
        .build();
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy")
        .halign(gtk::Align::End)
        .valign(gtk::Align::Start)
        .css_classes(["flat", "chat-copy"])
        .build();
    let text = text.to_string();
    copy.connect_clicked(move |button| button.clipboard().set_text(&text));
    let overlay = gtk::Overlay::builder().child(&scroll).build();
    overlay.add_overlay(&copy);
    overlay
}

/// What a press on somebody mentioned does, with how the service names them
/// and how the text does.
type OnPerson = Rc<dyn Fn(&str, &str)>;

type Draw = Rc<dyn Fn()>;

/// A message's text. `names` for Telegram, where @names in it are people.
/// `uncovered` with what its spoilers hide, which `uncover` hears of.
pub fn text_view(
    runs: &[Value],
    names: bool,
    uncovered: bool,
    uncover: impl Fn() + 'static,
    open: impl Fn(&str) + 'static,
    person: impl Fn(&str, &str) + 'static,
) -> gtk::Box {
    let place = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let (runs, uncovered) = (runs.to_vec(), Rc::new(Cell::new(uncovered)));
    let uncover: Rc<dyn Fn()> = Rc::new(uncover);
    let open: Rc<dyn Fn(&str)> = Rc::new(open);
    let person: OnPerson = Rc::new(person);
    // Draws it again once its spoilers are uncovered.
    let draw: Rc<RefCell<Option<Draw>>> = Rc::default();
    let again = Rc::downgrade(&draw);
    let at = place.downgrade();
    let drawing: Draw = Rc::new(move || {
        let Some(place) = at.upgrade() else { return };
        while let Some(old) = place.first_child() {
            place.remove(&old);
        }
        let (parts, people) = parts(&runs, names, uncovered.get());
        let people = Rc::new(people);
        for part in parts {
            let (markup, quote) = match part {
                Part::Code(text) => {
                    place.append(&code_block(&text));
                    continue;
                }
                Part::Text(markup) => (markup, false),
                Part::Quote(markup) => (markup, true),
            };
            let text = gtk::Label::builder()
                .use_markup(true)
                .label(&markup)
                .selectable(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .max_width_chars(LINE)
                .xalign(0.0)
                .build();
            if quote {
                text.add_css_class("chat-quote");
            }
            let (open, person, people) = (open.clone(), person.clone(), people.clone());
            let (again, uncovered) = (again.clone(), uncovered.clone());
            let uncover = uncover.clone();
            text.connect_activate_link(move |_, uri| {
                if uri == SPOILER {
                    uncovered.set(true);
                    uncover();
                    let again = again.upgrade().and_then(|draw| draw.borrow().clone());
                    if let Some(again) = again {
                        // Not under the label that is being pressed.
                        glib::idle_add_local_once(move || again());
                    }
                } else if let Some(at) = uri.strip_prefix(PERSON) {
                    let at = at.parse::<usize>().ok();
                    if let Some((actor, name)) = at.and_then(|at| people.get(at)) {
                        person(actor, name);
                    }
                } else if is_safe_link(uri) {
                    open(uri);
                }
                glib::Propagation::Stop
            });
            place.append(&text);
        }
    });
    drawing();
    draw.replace(Some(drawing));
    // Kept for as long as the text is there.
    place.connect_destroy(move |_| drop(draw.take()));
    place
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn found(text: &str) -> Vec<&str> {
        let links = bare_links(text);
        links.iter().map(|(from, to)| &text[*from..*to]).collect()
    }

    #[test]
    fn addresses_are_found_without_what_ends_the_sentence() {
        assert_eq!(
            found("See https://a.org/x, (http://b.org/y_(z)) or www.c.org."),
            ["https://a.org/x", "http://b.org/y_(z)", "www.c.org"]
        );
        assert_eq!(found("é https://a.org/é"), ["https://a.org/é"]);
        assert!(found("xhttp://a.org and https:// and www. and none").is_empty());
    }

    #[test]
    fn telegram_names_are_told_from_addresses() {
        let names = |text: &'static str| -> Vec<&str> {
            let names = telegram_names(text);
            names.iter().map(|(from, to)| &text[*from..*to]).collect()
        };
        assert_eq!(names("@ada_1, ask (@ben)!"), ["@ada_1", "@ben"]);
        assert!(names("me@example.org a/@ada @al @1abc @ada@x").is_empty());
    }

    #[test]
    fn only_safe_addresses_open() {
        assert!(is_safe_link("HTTPS://a.org") && is_safe_link("tel:1"));
        assert!(!is_safe_link("file:///etc/passwd") && !is_safe_link("javascript:x"));
        let run = json!({ "text": "x<", "styles": ["link"], "url": "file:///etc" });
        assert_eq!(run_markup(&run, false, false, &mut People::new()), "x&lt;");
    }

    #[test]
    fn a_spoiler_holds_nothing_until_it_is_uncovered() {
        let run = json!({ "text": "at https://a.org", "styles": ["spoiler"], "url": "" });
        let covered = run_markup(&run, false, false, &mut People::new());
        assert!(!covered.contains("a.org"));
        let open = run_markup(&run, false, true, &mut People::new());
        assert!(open.contains("<a href=\"https://a.org\""));
    }

    #[test]
    fn code_and_quotes_stand_apart() {
        let runs = [
            json!({ "text": "Look:\n", "styles": [] }),
            json!({ "text": "a < b\n", "styles": ["pre"] }),
            json!({ "text": "\nas ", "styles": ["quote"] }),
            json!({ "text": "said", "styles": ["quote", "bold"] }),
        ];
        let (parts, _) = parts(&runs, false, false);
        assert_eq!(
            parts,
            [
                Part::Text("Look:".into()),
                Part::Code("a < b".into()),
                Part::Quote("as <b>said</b>".into()),
            ]
        );
    }

    #[test]
    fn a_mention_remembers_who_it_is() {
        let run = json!({ "text": "Ada & co", "styles": ["mention"], "actor": "@ada:x.org" });
        let mut people = People::new();
        let markup = run_markup(&run, false, false, &mut people);
        assert!(markup.contains("href=\"person:0\"") && markup.contains("Ada &amp; co"));
        assert_eq!(people, [("@ada:x.org".to_string(), "Ada & co".to_string())]);
    }
}
