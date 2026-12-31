//! Searching a conversation, as in Meron: a field that folds out of the
//! actions at the top, marking every match in the messages' text and
//! stepping through them, Enter to the next and Shift+Enter to the one
//! before. The match it is on shows: a folded message opens for it (see
//! fold), and so does a folded quote.

use super::i18n::t;
use crate::fold::{Bodies, FoldBox};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use webkit::prelude::*;

/// A stretch of shown text: plain, or a link's label with where it goes.
#[derive(Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub href: Option<String>,
}

/// The stretch `text` of a plain body as shown, starting `from` UTF-16 units
/// into the body: its links (at UTF-16 offsets into the whole body) by their
/// label, a bare address as itself.
pub fn pieces(text: &str, from: usize, links: &[Value]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut done = 0;
    let plain = |text: &str| Piece {
        text: text.to_string(),
        href: None,
    };
    for link in links {
        let offset = |key: &str| {
            link[key]
                .as_u64()
                .and_then(|at| (at as usize).checked_sub(from))
                .and_then(|at| byte_at_utf16(text, at))
        };
        let (Some(start), Some(end)) = (offset("start"), offset("end")) else {
            continue;
        };
        if start < done || end <= start {
            continue;
        }
        let source = &text[start..end];
        if done < start {
            pieces.push(plain(&text[done..start]));
        }
        pieces.push(Piece {
            text: link["label"].as_str().unwrap_or(source).to_string(),
            href: Some(web_address(link["href"].as_str().unwrap_or(source))),
        });
        done = end;
    }
    if done < text.len() {
        pieces.push(plain(&text[done..]));
    }
    pieces
}

/// The pieces as Pango markup, the shown text's byte ranges in `marks`
/// highlighted, the one marked `true` the most.
pub fn markup(pieces: &[Piece], marks: &[(usize, usize, bool)]) -> String {
    let mut markup = String::new();
    let mut at = 0;
    for piece in pieces {
        let end = at + piece.text.len();
        if let Some(href) = &piece.href {
            markup.push_str(&format!("<a href=\"{}\">", glib::markup_escape_text(href)));
        }
        // The piece, cut where a mark starts or ends inside it.
        let mut cuts = vec![at, end];
        for &(start, stop, _) in marks {
            cuts.extend(
                [start, stop]
                    .into_iter()
                    .filter(|cut| (at..end).contains(cut)),
            );
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (start, stop) = (pair[0], pair[1]);
            let text = glib::markup_escape_text(&piece.text[start - at..stop - at]);
            match marks.iter().find(|mark| mark.0 <= start && stop <= mark.1) {
                Some(&(_, _, true)) => markup.push_str(&format!(
                    "<span background=\"#ff9500\" bgalpha=\"75%\">{text}</span>"
                )),
                Some(_) => markup.push_str(&format!(
                    "<span background=\"#ffd60a\" bgalpha=\"50%\">{text}</span>"
                )),
                None => markup.push_str(&text),
            }
        }
        if piece.href.is_some() {
            markup.push_str("</a>");
        }
        at = end;
    }
    markup
}

/// Where `query` shows in `text`, case aside, as byte ranges.
pub fn find(text: &str, query: &str) -> Vec<(usize, usize)> {
    let query: Vec<char> = query.chars().map(fold_case).collect();
    if query.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index + query.len() <= chars.len() {
        let hit = query
            .iter()
            .enumerate()
            .all(|(offset, char)| fold_case(chars[index + offset].1) == *char);
        if hit {
            let end = chars
                .get(index + query.len())
                .map_or(text.len(), |(at, _)| *at);
            found.push((chars[index].0, end));
            index += query.len();
        } else {
            index += 1;
        }
    }
    found
}

fn fold_case(char: char) -> char {
    char.to_lowercase().next().unwrap_or(char)
}

/// Where `at` UTF-16 units into `text` is, in bytes; None where that is not
/// on a character boundary within it.
pub fn byte_at_utf16(text: &str, at: usize) -> Option<usize> {
    let mut units = 0;
    for (index, char) in text.char_indices() {
        if units >= at {
            return (units == at).then_some(index);
        }
        units += char.len_utf16();
    }
    (units == at).then_some(text.len())
}

/// A link's target as something to open: "www.example.com" on the web.
fn web_address(href: &str) -> String {
    let lower = href.to_ascii_lowercase();
    if href.contains("://") || lower.starts_with("mailto:") || lower.starts_with("tel:") {
        href.to_string()
    } else {
        format!("https://{href}")
    }
}

/// Where a stretch of text shows.
enum Place {
    /// In a label, as these pieces.
    Label {
        label: glib::WeakRef<gtk::Label>,
        pieces: Vec<Piece>,
    },
    /// In a mail's page, formatted: its text is read out of the page once
    /// loaded, and the page marks the matches itself (see `PAGE_SEARCH_SCRIPT`).
    Page(glib::WeakRef<webkit::WebView>),
}

/// A shown stretch of a message's text, which the search marks.
struct Text {
    place: Place,
    shown: RefCell<String>,
    /// Whether `shown` is there yet: a page's text comes once it loads.
    loaded: Cell<bool>,
    message: String,
    body: glib::WeakRef<FoldBox>,
    /// The quote toggle it sits behind, if it is a quote.
    quote: Option<glib::WeakRef<gtk::ToggleButton>>,
    /// The matches marked in it now.
    marks: RefCell<Vec<(usize, usize, bool)>>,
}

/// A match: in which text, and where in it.
struct Hit {
    text: usize,
    start: usize,
    end: usize,
}

/// Told the match the search is on (from 1) and how many there are.
type Counted = Box<dyn Fn(usize, usize)>;

/// One conversation's search.
#[derive(Default)]
pub struct ThreadSearch {
    texts: RefCell<Vec<Text>>,
    query: RefCell<String>,
    hits: RefCell<Vec<Hit>>,
    active: Cell<usize>,
    /// The match it is on is in a page still loading: nothing opens or
    /// scrolls for another one meanwhile.
    waiting: Cell<bool>,
    /// The match the search is on, by message and its place among that
    /// message's matches, so a conversation drawn anew finds it again.
    /// None: the first.
    on: RefCell<Option<(String, usize)>>,
    bodies: RefCell<Weak<Bodies>>,
    counted: RefCell<Option<Counted>>,
    me: RefCell<Weak<ThreadSearch>>,
}

impl ThreadSearch {
    pub fn new(bodies: &Rc<Bodies>) -> Rc<Self> {
        let this = Rc::new(Self::default());
        this.bodies.replace(Rc::downgrade(bodies));
        this.me.replace(Rc::downgrade(&this));
        this
    }

    /// The conversation is drawn anew: its texts follow.
    pub fn clear(&self) {
        self.texts.borrow_mut().clear();
    }

    /// Message `message` is drawn anew: its texts follow.
    pub fn forget(&self, message: &str) {
        self.texts
            .borrow_mut()
            .retain(|text| text.message != message);
    }

    /// The messages are drawn in this order now, some of them kept from
    /// before: the search goes through their texts, and no others, in it.
    pub fn arrange(&self, order: &[String]) {
        let mut texts = self.texts.borrow_mut();
        texts.retain(|text| order.contains(&text.message));
        texts.sort_by_key(|text| order.iter().position(|id| *id == text.message));
    }

    /// A stretch of message `message`'s text, shown in `label`, in `body`,
    /// behind `quote` if it is a quote.
    pub fn add(
        &self,
        label: &gtk::Label,
        pieces: Vec<Piece>,
        message: &str,
        body: &FoldBox,
        quote: Option<&gtk::ToggleButton>,
    ) {
        label.set_markup(&markup(&pieces, &[]));
        let shown = pieces.iter().map(|piece| piece.text.as_str()).collect();
        self.texts.borrow_mut().push(Text {
            place: Place::Label {
                label: label.downgrade(),
                pieces,
            },
            shown: RefCell::new(shown),
            loaded: Cell::new(true),
            message: message.to_string(),
            body: body.downgrade(),
            quote: quote.map(|quote| quote.downgrade()),
            marks: RefCell::default(),
        });
    }

    /// Message `message`'s page, shown formatted in `web`, in `body`. Its
    /// text counts once the page has loaded; the page needs `searchable`
    /// before it loads.
    pub fn add_page(&self, web: &webkit::WebView, message: &str, body: &FoldBox) {
        self.texts.borrow_mut().push(Text {
            place: Place::Page(web.downgrade()),
            shown: RefCell::default(),
            loaded: Cell::new(false),
            message: message.to_string(),
            body: body.downgrade(),
            quote: None,
            marks: RefCell::default(),
        });
        let (search, page) = (self.me.borrow().clone(), web.downgrade());
        web.connect_load_changed(move |web, event| {
            if event != webkit::LoadEvent::Finished {
                return;
            }
            let (search, page) = (search.clone(), page.clone());
            web.evaluate_javascript(
                "window.meronText ? window.meronText() : ''",
                None,
                None,
                None::<&gio::Cancellable>,
                move |text| {
                    let (Some(search), Ok(text)) = (search.upgrade(), text) else {
                        return;
                    };
                    // Still this conversation's, not one drawn since.
                    let texts = search.texts.borrow();
                    let its = |of: &&Text| matches!(&of.place, Place::Page(web) if *web == page);
                    let Some(own) = texts.iter().find(its).filter(|_| page.upgrade().is_some())
                    else {
                        return;
                    };
                    own.shown.replace(text.to_str().to_string());
                    own.loaded.set(true);
                    drop(texts);
                    search.run();
                },
            );
        });
    }

    pub fn connect_counted(&self, counted: impl Fn(usize, usize) + 'static) {
        self.counted.replace(Some(Box::new(counted)));
    }

    /// Searches for `query`, from its first match; "" ends the search.
    pub fn set_query(&self, query: &str) {
        self.query.replace(query.to_string());
        self.on.replace(None);
        self.run();
    }

    /// Searches the texts drawn now for the query, staying on the match it
    /// was on where there still is one.
    pub fn run(&self) {
        let query = self.query.borrow().clone();
        let hits: Vec<Hit> = self
            .texts
            .borrow()
            .iter()
            .enumerate()
            .flat_map(|(text, shown)| {
                find(&shown.shown.borrow(), &query)
                    .into_iter()
                    .map(move |(start, end)| Hit { text, start, end })
            })
            .collect();
        self.hits.replace(hits);
        let (active, waiting) = self.find_on();
        self.active.set(active);
        self.waiting.set(waiting);
        self.show();
    }

    /// Where the match the search is on is among the hits now: the same
    /// place in the same message, else that message's last match, else the
    /// first. And whether it waits for that message's page to load.
    fn find_on(&self) -> (usize, bool) {
        if self.query.borrow().is_empty() {
            return (0, false);
        }
        let texts = self.texts.borrow();
        let hits = self.hits.borrow();
        // The first match, which waits while a page drawn before the first
        // one found may still hold an earlier match.
        let first = || {
            let before = hits.first().map_or(texts.len(), |hit| hit.text);
            (0, texts[..before].iter().any(|text| !text.loaded.get()))
        };
        let Some((message, nth)) = self.on.borrow().clone() else {
            return first();
        };
        let loading = texts
            .iter()
            .any(|text| text.message == message && !text.loaded.get());
        let in_message: Vec<usize> = hits
            .iter()
            .enumerate()
            .filter(|(_, hit)| texts[hit.text].message == message)
            .map(|(index, _)| index)
            .collect();
        match (in_message.get(nth), in_message.last()) {
            (Some(&at), _) => (at, false),
            _ if loading => (0, true),
            (None, Some(&last)) => (last, false),
            (None, None) => first(),
        }
    }

    /// The message match `index` is in, and its place among its matches.
    fn place_of(&self, index: usize) -> Option<(String, usize)> {
        let texts = self.texts.borrow();
        let hits = self.hits.borrow();
        let message = &texts[hits.get(index)?.text].message;
        let nth = hits
            .iter()
            .take(index)
            .filter(|other| &texts[other.text].message == message)
            .count();
        Some((message.clone(), nth))
    }

    /// The next match, or the one before; round from the last to the first.
    pub fn step(&self, forward: bool) {
        let count = self.hits.borrow().len();
        if count == 0 {
            return;
        }
        let active = self.active.get();
        // While waiting it is on none yet: on to the first, back to the last.
        let active = match (self.waiting.get(), forward) {
            (true, true) => 0,
            (true, false) => count - 1,
            (false, true) => (active + 1) % count,
            (false, false) => (active + count - 1) % count,
        };
        self.active.set(active);
        self.waiting.set(false);
        self.on.replace(self.place_of(active));
        self.show();
    }

    /// Marks the matches, opens what hides the one it is on and scrolls to
    /// it, and tells the count.
    fn show(&self) {
        let texts = self.texts.borrow();
        let hits = self.hits.borrow();
        let active = hits.get(self.active.get()).filter(|_| !self.waiting.get());
        // Each body learns whether the search is on a match in it, by the
        // query and the match's place in the message, so stepping on within
        // a message, or searching for something else, opens it again (see
        // fold).
        let query = self.query.borrow().clone();
        let on = active.map(|hit| {
            let message = &texts[hit.text].message;
            let nth = hits
                .iter()
                .take(self.active.get())
                .filter(|other| &texts[other.text].message == message)
                .count();
            (hit.text, format!("{query}\u{0}{message}:{nth}"))
        });
        for (index, text) in texts.iter().enumerate() {
            let marks: Vec<(usize, usize, bool)> = hits
                .iter()
                .enumerate()
                .filter(|(_, hit)| hit.text == index)
                .map(|(number, hit)| {
                    let on = number == self.active.get() && !self.waiting.get();
                    (hit.start, hit.end, on)
                })
                .collect();
            // Only where the marks change, so a selection elsewhere stays.
            if *text.marks.borrow() == marks {
                continue;
            }
            match &text.place {
                Place::Label { label, pieces } => {
                    if let Some(label) = label.upgrade() {
                        label.set_markup(&markup(pieces, &marks));
                    }
                }
                Place::Page(web) => {
                    if let Some(web) = web.upgrade() {
                        mark_page(&web, &text.shown.borrow(), &marks);
                    }
                }
            }
            text.marks.replace(marks);
        }
        for (index, text) in texts.iter().enumerate() {
            if self.waiting.get() {
                break;
            }
            let here = on
                .as_ref()
                .filter(|(at, _)| texts[*at].message == text.message);
            // Once per body: its first text speaks for it.
            if texts[..index]
                .iter()
                .any(|before| before.message == text.message)
            {
                continue;
            }
            if let Some(body) = text.body.upgrade() {
                body.set_search(here.map(|(_, key)| key.as_str()));
            }
        }
        // What hides the match opens, and the view goes to it, unless the
        // reader folded its body over it ("Show less").
        if let Some((at, key)) = &on {
            let text = &texts[*at];
            let dismissed = text
                .body
                .upgrade()
                .is_some_and(|body| body.fold().dismissed(key));
            if !dismissed {
                match &text.place {
                    Place::Label { label, .. } => {
                        if let Some(quote) = text.quote.as_ref().and_then(|quote| quote.upgrade()) {
                            quote.set_active(true);
                        }
                        if let (Some(label), Some(hit)) = (label.upgrade(), active) {
                            self.scroll_to(&label, hit.start, hit.end);
                        }
                    }
                    Place::Page(web) => {
                        if let Some(web) = web.upgrade() {
                            self.reveal_in_page(&web);
                        }
                    }
                }
            }
        }
        if let Some(counted) = self.counted.borrow().as_ref() {
            counted(
                if hits.is_empty() || self.waiting.get() {
                    0
                } else {
                    self.active.get() + 1
                },
                hits.len(),
            );
        }
    }

    /// Brings `label`'s text from byte `start` to `end` into view, once laid
    /// out for what opened.
    fn scroll_to(&self, label: &gtk::Label, start: usize, end: usize) {
        let (laid_out, bodies) = (label.downgrade(), self.bodies.borrow().clone());
        crate::fold::after_layout(label, move || {
            let label = laid_out;
            let (Some(label), Some(bodies)) = (label.upgrade(), bodies.upgrade()) else {
                return;
            };
            let layout = label.layout();
            let (_, offset) = label.layout_offsets();
            let first = layout.index_to_pos(start as i32);
            let last = layout.index_to_pos(end.saturating_sub(1) as i32);
            let scale = f64::from(gtk::pango::SCALE);
            let top = f64::from(offset) + f64::from(first.y()) / scale;
            let bottom = f64::from(offset) + f64::from(last.y() + last.height()) / scale;
            bodies.show_at(label.upcast_ref(), top, bottom - top);
        });
    }

    /// Opens the page's quote if the match is in it, then brings the match
    /// into view, once the page has grown to show it.
    fn reveal_in_page(&self, web: &webkit::WebView) {
        let (shown, bodies) = (web.downgrade(), self.bodies.borrow().clone());
        web.evaluate_javascript(
            "window.meronRevealMark ? window.meronRevealMark() : null",
            None,
            None,
            None::<&gio::Cancellable>,
            move |rect| {
                let Ok(rect) = rect else { return };
                if !rect.is_array() {
                    return;
                }
                let at = |index: u32| {
                    rect.object_get_property_at_index(index)
                        .map(|v| v.to_double())
                };
                let (Some(top), Some(bottom), Some(height), Some(web)) =
                    (at(0), at(1), at(2), shown.upgrade())
                else {
                    return;
                };
                // A quote it opened has grown the page: the view grows with
                // it now, rather than once told (see mail_web's fit_page_height),
                // so the match is there to scroll to.
                let zoom = web.zoom_level();
                let (top, bottom, height) = (top * zoom, bottom * zoom, height * zoom);
                let tallest = crate::mail_web::tallest(&web);
                web.set_size_request(-1, (height.ceil() as i32).clamp(40, tallest));
                let laid_out = web.downgrade();
                crate::fold::after_layout(&web, move || {
                    let (Some(web), Some(bodies)) = (laid_out.upgrade(), bodies.upgrade()) else {
                        return;
                    };
                    bodies.show_at(web.upcast_ref(), top, bottom - top);
                });
            },
        );
    }
}

/// Lets the search read and mark a mail's page: before the page loads.
pub fn searchable(content: &webkit::UserContentManager) {
    content.add_script(&webkit::UserScript::new(
        &PAGE_SEARCH_SCRIPT.replace("PAGE_HEIGHT", crate::mail_web::PAGE_HEIGHT_SCRIPT),
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        &[],
        &[],
    ));
}

/// Marks `marks` (byte ranges of `text`, the page's text as read out of it)
/// in the page.
fn mark_page(web: &webkit::WebView, text: &str, marks: &[(usize, usize, bool)]) {
    let units = |at: usize| text[..at].encode_utf16().count();
    let list: Vec<String> = marks
        .iter()
        .map(|&(start, end, on)| format!("[{},{},{}]", units(start), units(end), on))
        .collect();
    web.evaluate_javascript(
        &format!("window.meronMark && window.meronMark([{}])", list.join(",")),
        None,
        None,
        None::<&gio::Cancellable>,
        |_| {},
    );
}

/// The search in a mail's page: its text, as the search reads it, and
/// marking matches in it by UTF-16 offsets into that text. A match in the
/// folded quote opens it, as its toggle would, and one in a closed `<details>`
/// opens that. PAGE_HEIGHT is mail_web's PAGE_HEIGHT_SCRIPT.
const PAGE_SEARCH_SCRIPT: &str = r#"
(function () {
  var style = document.createElement('style');
  style.textContent = 'mark[data-meron]{background:rgba(255,214,10,.5);color:inherit}'
    + 'mark[data-meron-on]{background:rgba(255,149,0,.75)}';
  (document.head || document.documentElement).appendChild(style);
  var nodes = function () {
    var found = [];
    if (!document.body) return found;
    var walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode: function (node) {
        var parent = node.parentNode && node.parentNode.nodeName;
        return /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE)$/.test(parent)
          ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
      }
    });
    while (walk.nextNode()) found.push(walk.currentNode);
    return found;
  };
  window.meronText = function () {
    return nodes().map(function (node) { return node.data; }).join('');
  };
  window.meronMark = function (marks) {
    document.querySelectorAll('mark[data-meron]').forEach(function (mark) {
      var parent = mark.parentNode;
      while (mark.firstChild) parent.insertBefore(mark.firstChild, mark);
      parent.removeChild(mark);
      parent.normalize();
    });
    var all = nodes(), starts = [], at = 0;
    all.forEach(function (node) { starts.push(at); at += node.data.length; });
    // From the last, so the offsets of those before stay good as text splits.
    for (var m = marks.length - 1; m >= 0; m--) {
      var start = marks[m][0], end = marks[m][1], on = marks[m][2];
      for (var k = all.length - 1; k >= 0; k--) {
        var from = starts[k], to = from + all[k].data.length;
        if (to <= start || from >= end) continue;
        var a = Math.max(start, from) - from, b = Math.min(end, to) - from;
        var piece = all[k].splitText(a);
        piece.splitText(b - a);
        var mark = document.createElement('mark');
        mark.setAttribute('data-meron', '');
        if (on) mark.setAttribute('data-meron-on', '');
        piece.parentNode.insertBefore(mark, piece);
        mark.appendChild(piece);
      }
    }
  };
  window.meronRevealMark = function () {
    var mark = document.querySelector('mark[data-meron-on]');
    if (!mark) return null;
    var root = document.documentElement;
    if (mark.closest('[data-meron-quote]') && root.classList.contains('meron-quote-folded')) {
      var toggle = document.querySelector('.meron-quote-toggle');
      if (toggle) toggle.click();
    }
    // Its summary shows while it is closed.
    for (var held = mark, part; (part = held.parentElement); held = part) {
      if (part.localName === 'details' && held !== part.querySelector(':scope > summary')) {
        part.open = true;
      }
    }
    var rect = mark.getBoundingClientRect();
    var height = PAGE_HEIGHT;
    return [rect.top + window.scrollY, rect.bottom + window.scrollY, height];
  };
})();
"#;

/// The search's place among the conversation's actions: a button that
/// folds out into the field, with the count, the steps, and a way out.
pub fn search_field(search: &Rc<ThreadSearch>) -> gtk::Box {
    let open = gtk::Button::from_icon_name("system-search-symbolic");
    open.set_tooltip_text(Some(t("chat.searchThread")));
    open.add_css_class("flat");
    open.add_css_class("circular");

    let entry = gtk::SearchEntry::builder()
        .placeholder_text(t("chat.searchThread"))
        .width_chars(18)
        .valign(gtk::Align::Center)
        .build();
    let count = gtk::Label::builder()
        .width_chars(5)
        .css_classes(["caption", "dim-label", "numeric"])
        .build();
    let step = |icon: &str, tooltip: &str| {
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(tooltip));
        button.add_css_class("flat");
        button.add_css_class("circular");
        button.set_sensitive(false);
        button
    };
    let previous = step("go-up-symbolic", t("chat.previousMatch"));
    let next = step("go-down-symbolic", t("chat.nextMatch"));
    let field = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    field.append(&entry);
    field.append(&count);
    field.append(&previous);
    field.append(&next);
    field.set_visible(false);

    let shown = count.clone();
    let (stepping_back, stepping_on) = (previous.clone(), next.clone());
    search.connect_counted(move |at, of| {
        shown.set_label(&if of == 0 && at == 0 {
            String::new()
        } else {
            format!("{at}/{of}")
        });
        stepping_back.set_sensitive(of > 0);
        stepping_on.set_sensitive(of > 0);
    });

    open.set_widget_name(crate::hotkeys::FIND);
    let (unfolding, folding, typing) = (open.clone(), field.clone(), entry.clone());
    open.connect_clicked(move |_| {
        unfolding.set_visible(false);
        folding.set_visible(true);
        typing.grab_focus();
    });
    // Closing ends the search; what it opened stays open.
    let close = {
        let (open, field, entry, search) = (
            open.clone(),
            field.clone(),
            entry.clone(),
            Rc::downgrade(search),
        );
        move || {
            entry.set_text("");
            if let Some(search) = search.upgrade() {
                search.set_query("");
            }
            field.set_visible(false);
            open.set_visible(true);
        }
    };
    let searching = Rc::downgrade(search);
    entry.connect_search_changed(move |entry| {
        if let Some(search) = searching.upgrade() {
            search.set_query(&entry.text());
        }
    });
    let searching = Rc::downgrade(search);
    entry.connect_activate(move |_| {
        if let Some(search) = searching.upgrade() {
            search.step(true);
        }
    });
    let ending = close.clone();
    entry.connect_stop_search(move |_| ending());
    // Ctrl+G and Shift+Ctrl+G, as in GNOME's other searches.
    for forward in [true, false] {
        let searching = Rc::downgrade(search);
        let step = move |_: &gtk::SearchEntry| {
            if let Some(search) = searching.upgrade() {
                search.step(forward);
            }
        };
        if forward {
            entry.connect_next_match(step);
        } else {
            entry.connect_previous_match(step);
        }
    }
    // Esc closes it from its buttons too, not the whole conversation.
    let escape = gtk::EventControllerKey::new();
    let ending = close.clone();
    escape.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            ending();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    field.add_controller(escape);
    // Shift+Enter steps back, as in Meron.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let searching = Rc::downgrade(search);
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let back = matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter)
            && modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        if back && let Some(search) = searching.upgrade() {
            search.step(false);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    entry.add_controller(keys);
    for (button, forward) in [(&previous, false), (&next, true)] {
        let searching = Rc::downgrade(search);
        button.connect_clicked(move |_| {
            if let Some(search) = searching.upgrade() {
                search.step(forward);
            }
        });
    }
    // Folds back to the button once the focus leaves it empty, as in Meron.
    let leaving = gtk::EventControllerFocus::new();
    let (emptied, ending) = (entry.clone(), close);
    leaving.connect_leave(move |_| {
        if emptied.text().is_empty() {
            ending();
        }
    });
    field.add_controller(leaving);

    let place = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    place.append(&open);
    place.append(&field);
    place
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn links_show_by_label_and_open_their_address() {
        let body = "Read [the plan](https://x.test/a?b=1&c=2) or www.y.test – ok";
        let links = json!([
            { "start": 5, "end": 41, "href": "https://x.test/a?b=1&c=2", "label": "the plan" },
            { "start": 45, "end": 55 },
        ]);
        assert_eq!(
            markup(&pieces(body, 0, links.as_array().unwrap()), &[]),
            "Read <a href=\"https://x.test/a?b=1&amp;c=2\">the plan</a> or \
             <a href=\"https://www.y.test\">www.y.test</a> – ok"
        );
    }

    #[test]
    fn a_quote_finds_its_links_by_where_it_starts() {
        // Offsets count UTF-16 units of the whole body: "é" is one, "😀" two.
        let body = "é 😀\n> see https://z.test\n";
        let (_, quote) = body.split_at(byte_at_utf16(body, 5).unwrap());
        let links = json!([{ "start": 11, "end": 25 }]);
        assert_eq!(
            markup(&pieces(quote, 5, links.as_array().unwrap()), &[]),
            "&gt; see <a href=\"https://z.test\">https://z.test</a>\n"
        );
    }

    #[test]
    fn a_link_outside_the_text_is_left_out() {
        let links =
            json!([{ "start": 2, "end": 40 }, { "start": 0, "end": 1, "href": "https://a.test" }]);
        assert_eq!(
            markup(&pieces("ab", 1, links.as_array().unwrap()), &[]),
            "ab"
        );
    }

    #[test]
    fn matches_are_found_case_aside() {
        assert_eq!(
            find("Über the über ÜBER", "über"),
            [(0, 5), (10, 15), (16, 21)]
        );
        assert!(find("abc", "").is_empty());
    }

    #[test]
    fn marks_cross_into_links_and_out() {
        let links =
            json!([{ "start": 4, "end": 15, "href": "https://a.test", "label": "the plan" }]);
        let shown = pieces("see [x](a.test) now", 0, links.as_array().unwrap());
        // Shown: "see the plan now"; "e th" runs into the link.
        assert_eq!(
            markup(&shown, &[(2, 6, true)]),
            "se<span background=\"#ff9500\" bgalpha=\"75%\">e </span>\
             <a href=\"https://a.test\"><span background=\"#ff9500\" bgalpha=\"75%\">th</span>e plan</a> now"
        );
    }
}
