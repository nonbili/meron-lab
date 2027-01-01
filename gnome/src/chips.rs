//! A field of recipients: each finished one a chip, and the one being typed
//! as text after them, as in Meron. What it holds is still one address list,
//! which is what drafts, sending and encryption take. Chips are dragged
//! between the fields of a message, and along their own.

use crate::compose::{address_name, is_bare_address, named_address, split_addresses};
use crate::i18n::tf;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// The tallest the field gets before it scrolls, so a long list never pushes
/// the message off the window.
const MAX_HEIGHT: i32 = 102;

/// How wide the text after the chips asks to be, in characters: with less
/// left on the line it goes to the next.
const TEXT_WIDTH: std::ops::RangeInclusive<i32> = 5..=36;

/// The chips the keyboard has picked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Picked {
    #[default]
    Nothing,
    One(usize),
    All,
}

/// The recipients `text` finishes, by a separator behind each, and what is
/// left of it. A space finishes an address alone, not a name.
fn finished(text: &str) -> (Vec<String>, String) {
    // An address put behind it stands alone only if what is before it ended.
    const NEXT: &str = "x@x";
    let mut entries = split_addresses(&format!("{text}{NEXT}"));
    if entries.last().is_some_and(|last| last == NEXT) {
        entries.pop();
        return (entries, String::new());
    }
    // Split without it, which would change how the last one reads.
    let mut entries = split_addresses(text);
    let space = &text[text.trim_end().len()..];
    let left = entries.pop().unwrap_or_default() + space;
    (entries, left)
}

/// Whether `entry` is an address, or a name with one, that mail can go to.
fn is_complete(entry: &str) -> bool {
    let entry = entry.trim();
    // Not one in brackets within quotes, which are part of a name.
    let named = entry
        .strip_suffix('>')
        .and_then(|entry| entry.rsplit_once('<'));
    is_bare_address(named.map_or(entry, |(_, address)| address.trim()))
}

/// Those of `lists` of recipients that mail can't go to as they are.
pub fn incomplete(lists: &[&str]) -> Vec<String> {
    lists
        .iter()
        .flat_map(|list| split_addresses(list))
        .filter(|entry| !entry.trim().is_empty() && !is_complete(entry))
        .collect()
}

/// `entry` as it can stand in a list: a quote or a bracket left open, as in a
/// line cut short, would take in whoever comes after it.
fn closed(entry: String) -> String {
    const NEXT: &str = "x@x";
    let split = split_addresses(&format!("{entry}, {NEXT}"));
    if split.len() == 2 && split[0] == entry && split[1] == NEXT {
        return entry;
    }
    // Mended only where it reads one way: a stray quote beside a name.
    if let Some((name, address)) = entry
        .strip_suffix('>')
        .and_then(|entry| entry.split_once('<'))
    {
        let (name, address) = (name.trim_matches(['"', ' ']), address.trim());
        if is_bare_address(address) && !name.contains(['"', '\\', '@', '<', '>']) {
            return named_address(name, address);
        }
    }
    let bare = entry.trim_matches(['"', ' ']);
    if is_bare_address(bare) {
        return bare.to_string();
    }
    // Whole and in quotes, for the user to mend: with anything taken out it
    // could read as an address nobody entered.
    let escaped = entry.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// The recipients a list opens with, and what of it is still being typed.
pub fn opened(list: &str) -> (Vec<String>, String) {
    let (entries, left) = finished(list);
    let mut entries: Vec<String> = entries.into_iter().map(closed).collect();
    if is_complete(&left) {
        entries.push(closed(left.trim().to_string()));
        return (entries, String::new());
    }
    (entries, left)
}

/// The list they make together.
pub fn joined(entries: &[String], typed: &str) -> String {
    let typed = Some(typed.trim()).filter(|typed| !typed.is_empty());
    let all: Vec<&str> = entries.iter().map(String::as_str).chain(typed).collect();
    all.join(", ")
}

/// Where a chip taken from `from` ends up among the others of its own field,
/// let go before the one at `at`. None where it is already.
fn landing(from: usize, at: usize) -> Option<usize> {
    // Those after it have moved up by one.
    let to = if at > from { at - 1 } else { at };
    (to != from).then_some(to)
}

/// The chip being dragged.
struct Carried {
    field: Weak<Chips>,
    at: usize,
    entry: String,
    chip: gtk::Widget,
}

/// Hears a drag begin (true) and end (false).
type Told = Box<dyn Fn(bool)>;

/// What the recipient fields of one message have together: the chip dragged
/// among them, and what they held before.
#[derive(Default)]
pub struct Fields {
    all: RefCell<Vec<Weak<Chips>>>,
    history: RefCell<History>,
    /// Set while a chip goes from one to another, which is one step.
    moving: Cell<bool>,
    carried: RefCell<Option<Carried>>,
    told: RefCell<Option<Told>>,
}

impl Fields {
    /// Run `then` as a drag begins (true) and ends (false). It mustn't hold
    /// the fields strongly.
    pub fn connect(&self, then: impl Fn(bool) + 'static) {
        self.told.replace(Some(Box::new(then)));
    }

    /// Take note of what the fields hold now, if it is a step of its own.
    fn note(&self) {
        if self.moving.get() {
            return;
        }
        let held = self.held();
        self.history.borrow_mut().note(held);
    }

    /// What the fields hold now is what Undo stops at: before it they were
    /// another account's.
    pub fn start_over(&self) {
        let now = self.held();
        self.history.replace(History {
            now,
            ..History::default()
        });
    }

    fn held(&self) -> Vec<Held> {
        let all = self.all.borrow();
        let held = all.iter().map(|field| {
            field.upgrade().map_or_else(Held::default, |field| Held {
                entries: field.entries.borrow().clone(),
                typed: field.entry.text().to_string(),
            })
        });
        held.collect()
    }

    /// Undo the last step in any of the fields, or do it again.
    fn step(&self, back: bool) {
        let Some(held) = self.history.borrow_mut().step(back) else {
            return;
        };
        let all = self.all.borrow().clone();
        self.moving.set(true);
        for (field, held) in all.iter().zip(held) {
            if let Some(field) = field.upgrade() {
                field.set(held.entries, &held.typed);
            }
        }
        self.moving.set(false);
    }

    fn tell(&self, begins: bool) {
        if let Some(told) = &*self.told.borrow() {
            told(begins);
        }
    }
}

/// What a field holds: its chips, and the text after them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Held {
    entries: Vec<String>,
    typed: String,
}

/// What the fields held before, for Undo, and after, for Redo. The text's own
/// knows nothing of the chips.
#[derive(Default)]
struct History {
    now: Vec<Held>,
    before: Vec<Vec<Held>>,
    after: Vec<Vec<Held>>,
    /// The field whose text alone the last change was to: more of it is the
    /// same step.
    typing: Option<usize>,
}

impl History {
    fn note(&mut self, next: Vec<Held>) {
        if next == self.now {
            return;
        }
        let mut changed = (0..next.len()).filter(|&at| self.now.get(at) != Some(&next[at]));
        let typing = match (changed.next(), changed.next()) {
            (Some(at), None) => {
                let was = self.now.get(at);
                was.is_some_and(|was| was.entries == next[at].entries)
                    .then_some(at)
            }
            _ => None,
        };
        let last = std::mem::replace(&mut self.now, next);
        if typing.is_none() || typing != self.typing {
            self.before.push(last);
        }
        self.typing = typing;
        self.after.clear();
    }

    /// The fields hold the same as `now`, in another form: no step.
    fn amend(&mut self, now: Vec<Held>) {
        self.now = now;
        self.typing = None;
    }

    /// Go a step back, or forward again, to what the fields held there.
    fn step(&mut self, back: bool) -> Option<Vec<Held>> {
        let (from, to) = if back {
            (&mut self.before, &mut self.after)
        } else {
            (&mut self.after, &mut self.before)
        };
        let next = from.pop()?;
        to.push(std::mem::replace(&mut self.now, next.clone()));
        self.typing = None;
        Some(next)
    }
}

pub struct Chips {
    /// Where the next recipient is typed.
    pub entry: gtk::Entry,
    view: gtk::ScrolledWindow,
    wrap: adw::WrapBox,
    entries: RefCell<Vec<String>>,
    shown: RefCell<Vec<gtk::Widget>>,
    picked: Cell<Picked>,
    /// How long the typed text was, to tell typing from deleting.
    length: Cell<usize>,
    /// Set while the field changes its own text.
    quiet: Cell<bool>,
    /// An input method is putting together a character: the keys are its own.
    composing: Cell<bool>,
    /// The list as last told of.
    told: RefCell<String>,
    changed: RefCell<Vec<Rc<dyn Fn()>>>,
    fields: Rc<Fields>,
}

impl Chips {
    /// The field holding `list`, whose chips go to the others of `fields`.
    /// Whoever made it keeps it: its widgets don't.
    pub fn new(list: &str, fields: &Rc<Fields>) -> Rc<Chips> {
        let entry = gtk::Entry::builder()
            .has_frame(false)
            .hexpand(true)
            .width_chars(*TEXT_WIDTH.start())
            .max_width_chars(*TEXT_WIDTH.start())
            .build();
        let wrap = adw::WrapBox::builder()
            .child_spacing(4)
            .line_spacing(4)
            .valign(gtk::Align::Center)
            .css_classes(["recipient-chips"])
            .build();
        wrap.append(&entry);
        let view = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            // Scrolls all the same; a bar would make a single line taller.
            .vscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_height(true)
            .max_content_height(MAX_HEIGHT)
            .hexpand(true)
            .child(&wrap)
            .build();
        let (entries, left) = opened(list);
        entry.set_text(&left);
        entry.set_enable_undo(false);
        let this = Rc::new(Chips {
            entry,
            view,
            wrap,
            length: Cell::new(left.chars().count()),
            told: RefCell::new(joined(&entries, &left)),
            entries: RefCell::new(entries),
            shown: RefCell::default(),
            picked: Cell::default(),
            quiet: Cell::new(false),
            composing: Cell::new(false),
            changed: RefCell::default(),
            fields: fields.clone(),
        });
        this.redraw();
        this.listen();
        this.give();
        this.take();
        fields.all.borrow_mut().push(Rc::downgrade(&this));
        fields.history.borrow_mut().now.push(Held {
            entries: this.entries.borrow().clone(),
            typed: this.entry.text().to_string(),
        });
        this
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.view
    }

    /// Everyone in the field, the one still being typed included.
    pub fn text(&self) -> String {
        joined(&self.entries.borrow(), &self.entry.text())
    }

    /// Run `then` as the list changes. It mustn't hold the field strongly.
    pub fn connect_changed(&self, then: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Rc::new(then));
    }

    fn listen(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.typed();
            }
        });
        if let Some(text) = self.entry.delegate().and_downcast::<gtk::Text>() {
            let weak = Rc::downgrade(self);
            text.connect_preedit_changed(move |_, preedit| {
                if let Some(this) = weak.upgrade() {
                    this.composing.set(!preedit.is_empty());
                }
            });
        }
        // Ahead of the text's own keys. Those of the suggestions, added to the
        // entry later, come before these.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(this) => this.key(key, state),
            None => glib::Propagation::Proceed,
        });
        self.entry.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let Some(this) = weak.upgrade() else { return };
            this.pick(Picked::Nothing);
            // Half an address stays text, to go on with.
            if is_complete(&this.entry.text()) {
                // The same recipients, drawn another way: nothing to undo.
                this.fields.moving.set(true);
                this.finish();
                this.fields.moving.set(false);
                let held = this.fields.held();
                this.fields.history.borrow_mut().amend(held);
            }
        });
        self.entry.add_controller(focus);
        // A press beside the chips types at the end, as in one long field.
        let press = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        press.connect_pressed(move |_, _, x, y| {
            let Some(this) = weak.upgrade() else { return };
            let on = this.wrap.pick(x, y, gtk::PickFlags::DEFAULT);
            if on.as_ref() == Some(this.wrap.upcast_ref()) {
                this.entry.grab_focus_without_selecting();
            }
        });
        self.wrap.add_controller(press);
        // The text stays in sight as chips push it down.
        let weak = Rc::downgrade(self);
        self.view.vadjustment().connect_changed(move |to| {
            let typing = weak.upgrade().is_some_and(|this| this.has_focus());
            if typing {
                to.set_value(to.upper() - to.page_size());
            }
        });
    }

    /// Let chips be dragged out.
    fn give(self: &Rc<Self>) {
        // On what holds the chips, which are drawn anew as they change.
        let source = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE | gdk::DragAction::COPY)
            .build();
        let weak = Rc::downgrade(self);
        source.connect_prepare(move |source, x, y| {
            let this = weak.upgrade()?;
            let on = this.wrap.pick(x, y, gtk::PickFlags::DEFAULT)?;
            let shown = this.shown.borrow();
            let at = shown
                .iter()
                .position(|chip| on == *chip || on.is_ancestor(chip))?;
            let (chip, entry) = (shown[at].clone(), this.entries.borrow()[at].clone());
            // As it looks now, before it dims, held where it was taken.
            let bounds = chip.compute_bounds(&this.wrap)?;
            let picture = gtk::WidgetPaintable::new(Some(&chip)).current_image();
            let held = (x as i32 - bounds.x() as i32, y as i32 - bounds.y() as i32);
            source.set_icon(Some(&picture), held.0, held.1);
            // Text to anything else it is let go on.
            let content = gdk::ContentProvider::for_value(&entry.to_value());
            this.fields.carried.replace(Some(Carried {
                field: weak.clone(),
                at,
                entry,
                chip,
            }));
            Some(content)
        });
        let fields = Rc::downgrade(&self.fields);
        source.connect_drag_begin(move |_, _| {
            let Some(fields) = fields.upgrade() else {
                return;
            };
            if let Some(carried) = &*fields.carried.borrow() {
                carried.chip.add_css_class("dragging");
            }
            fields.tell(true);
        });
        let fields = Rc::downgrade(&self.fields);
        source.connect_drag_end(move |_, _, _| {
            let Some(fields) = fields.upgrade() else {
                return;
            };
            if let Some(carried) = fields.carried.take() {
                carried.chip.remove_css_class("dragging");
            }
            fields.tell(false);
        });
        self.wrap.add_controller(source);
    }

    /// Take what is dragged here: a chip of this message moves, one of another
    /// is copied, as are the recipients in any other text.
    fn take(self: &Rc<Self>) {
        // In place of the text's own target, which would type the recipient,
        // and leaves its cursor behind where another target takes the drop.
        if let Some(text) = self.entry.delegate() {
            let controllers = text.observe_controllers();
            let own: Vec<gtk::DropTarget> = (0..controllers.n_items())
                .filter_map(|at| controllers.item(at).and_downcast())
                .collect();
            own.iter().for_each(|target| text.remove_controller(target));
        }
        let target = gtk::DropTarget::new(
            glib::Type::STRING,
            gdk::DragAction::MOVE | gdk::DragAction::COPY,
        );
        // Files are for attaching.
        target.connect_accept(|_, drop| {
            let formats = drop.formats();
            !formats.contain_mime_type("text/uri-list")
                && !formats.contains_type(gdk::FileList::static_type())
                && formats
                    .union_deserialize_types()
                    .contains_type(glib::Type::STRING)
        });
        let weak = Rc::downgrade(self);
        let over = Rc::new(move |x: f64, y: f64| {
            let Some(this) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            this.mark(Some(this.place_at(x, y)));
            if this.fields.carried.borrow().is_some() {
                gdk::DragAction::MOVE
            } else {
                gdk::DragAction::COPY
            }
        });
        let entered = over.clone();
        target.connect_enter(move |_, x, y| entered(x, y));
        target.connect_motion(move |_, x, y| over(x, y));
        let weak = Rc::downgrade(self);
        target.connect_leave(move |_| {
            if let Some(this) = weak.upgrade() {
                this.mark(None);
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, value, x, y| {
            let (Some(this), Ok(text)) = (weak.upgrade(), value.get::<String>()) else {
                return false;
            };
            this.mark(None);
            this.drop_at(this.place_at(x, y), &text)
        });
        self.view.add_controller(target);
    }

    /// The chip that one let go at a point of the field lands before, or how
    /// many there are for the end.
    fn place_at(&self, x: f64, y: f64) -> usize {
        let rtl = self.view.direction() == gtk::TextDirection::Rtl;
        let passed = |chip: &&gtk::Widget| {
            chip.compute_bounds(&self.view).is_some_and(|at| {
                let (top, bottom) = (f64::from(at.y()), f64::from(at.y() + at.height()));
                let middle = f64::from(at.x() + at.width() / 2.0);
                bottom < y || top <= y && if rtl { x < middle } else { x > middle }
            })
        };
        self.shown.borrow().iter().filter(passed).count()
    }

    /// Show where a chip would land, or nothing. Nor where it would stay.
    fn mark(&self, place: Option<usize>) {
        let stays = |place: usize| {
            self.fields.carried.borrow().as_ref().is_some_and(|it| {
                std::ptr::eq(it.field.as_ptr(), self) && landing(it.at, place).is_none()
            })
        };
        let place = place.filter(|place| !stays(*place));
        if place.is_some() {
            self.view.add_css_class("drop-here");
        } else {
            self.view.remove_css_class("drop-here");
        }
        let shown = self.shown.borrow();
        for (at, chip) in shown.iter().enumerate() {
            chip.remove_css_class("drop-before");
            chip.remove_css_class("drop-after");
            if place == Some(at) {
                chip.add_css_class("drop-before");
            } else if place == Some(shown.len()) && at + 1 == shown.len() {
                chip.add_css_class("drop-after");
            }
        }
    }

    /// Put the recipients in `text`, let go here, before the chip at `place`.
    /// A chip of this message goes from where it was. Whether anything came
    /// of it.
    fn drop_at(self: &Rc<Self>, mut place: usize, text: &str) -> bool {
        let carried = self.fields.carried.borrow();
        let from = carried
            .as_ref()
            .map(|it| (it.field.upgrade(), it.at, it.entry.clone()));
        drop(carried);
        let dropped = match from {
            Some((field, at, entry)) => {
                // Not if the field changed since it was taken.
                let Some(field) =
                    field.filter(|field| field.entries.borrow().get(at) == Some(&entry))
                else {
                    return false;
                };
                if Rc::ptr_eq(&field, self) {
                    let Some(to) = landing(at, place) else {
                        return false;
                    };
                    place = to;
                }
                self.fields.moving.set(true);
                field.remove(at);
                self.fields.moving.set(false);
                vec![entry]
            }
            None => split_addresses(text),
        };
        if dropped.is_empty() {
            return false;
        }
        let mut entries = self.entries.borrow().clone();
        let place = place.min(entries.len());
        entries.splice(place..place, dropped);
        let typed = self.entry.text();
        self.set(entries, &typed);
        true
    }

    fn has_focus(&self) -> bool {
        self.entry
            .delegate()
            .is_some_and(|text| text.has_focus() || text.is_focus())
    }

    /// Tell of the list, if it is another than last told of.
    fn tell(&self) {
        self.fields.note();
        let text = self.text();
        if self.told.replace(text.clone()) == text {
            return;
        }
        let changed = self.changed.borrow().clone();
        changed.iter().for_each(|then| then());
    }

    /// Ask for room for `length` characters of text.
    fn fit(&self, length: usize) {
        let width = (length as i32 + 2).clamp(*TEXT_WIDTH.start(), *TEXT_WIDTH.end());
        self.entry.set_max_width_chars(width);
    }

    /// The text changed under the keyboard, or by a suggestion taken.
    fn typed(self: &Rc<Self>) {
        if self.quiet.get() {
            return;
        }
        let text = self.entry.text();
        let length = text.chars().count();
        let grew = length > self.length.replace(length);
        // What is typed or pasted over every chip takes their place, once it
        // is here: there may be nothing to paste.
        if grew && self.picked.get() == Picked::All {
            self.entries.take();
            self.redraw();
        }
        self.pick(Picked::Nothing);
        self.fit(length);
        // Deleting, or typing in the middle, is left alone: a separator can
        // be taken out again, or an address mended.
        let at_end = self.entry.position() as usize == length || text.ends_with(", ");
        if grew && at_end {
            let (done, left) = finished(&text);
            if !done.is_empty() {
                let mut entries = self.entries.borrow().clone();
                entries.extend(done);
                return self.set(entries, &left);
            }
            if left.is_empty() {
                // Separators alone.
                let entries = self.entries.borrow().clone();
                return self.set(entries, "");
            }
        }
        self.tell();
    }

    /// Make the chips `entries`, with `typed` being typed after them.
    fn set(self: &Rc<Self>, entries: Vec<String>, typed: &str) {
        let entries = entries.into_iter().map(closed);
        self.entries
            .replace(entries.filter(|entry| !entry.is_empty()).collect());
        self.picked.set(Picked::Nothing);
        if self.entry.text() != typed {
            self.quiet.set(true);
            self.entry.set_text(typed);
            self.quiet.set(false);
            self.entry.set_position(-1);
        }
        self.length.set(typed.chars().count());
        self.fit(typed.chars().count());
        self.redraw();
        self.tell();
    }

    /// Take `text` in place of what is typed: the same with a suggestion in
    /// it, and whoever else it named.
    pub fn accept(self: &Rc<Self>, text: &str) {
        let (done, left) = finished(text);
        let mut entries = self.entries.borrow().clone();
        entries.extend(done);
        self.set(entries, &left);
    }

    /// Hold `list` in place of what there is.
    pub fn replace(self: &Rc<Self>, list: &str) {
        let (entries, left) = opened(list);
        self.set(entries, &left);
    }

    /// What is typed becomes a chip.
    fn finish(self: &Rc<Self>) {
        let mut entries = self.entries.borrow().clone();
        entries.extend(split_addresses(&self.entry.text()));
        self.set(entries, "");
    }

    fn remove(self: &Rc<Self>, at: usize) {
        let mut entries = self.entries.borrow().clone();
        if at < entries.len() {
            entries.remove(at);
            let typed = self.entry.text();
            self.set(entries, &typed);
        }
    }

    /// Take a chip back into the text, to change it. What was being typed
    /// becomes a chip first, unless it is only half an address.
    fn edit(self: &Rc<Self>, at: usize) {
        self.entry.grab_focus_without_selecting();
        let typed = self.entry.text().trim().to_string();
        let mut entries = self.entries.borrow().clone();
        if at >= entries.len() || !(typed.is_empty() || is_complete(&typed)) {
            return;
        }
        let entry = entries.remove(at);
        if !typed.is_empty() {
            entries.push(typed);
        }
        self.set(entries, &entry);
    }

    fn pick(&self, picked: Picked) {
        self.picked.set(picked);
        for (at, chip) in self.shown.borrow().iter().enumerate() {
            if picked == Picked::All || picked == Picked::One(at) {
                chip.add_css_class("picked");
            } else {
                chip.remove_css_class("picked");
            }
        }
        self.show(picked);
    }

    /// Scroll to the chip picked, or back to the text being typed.
    fn show(&self, picked: Picked) {
        let to = self.view.vadjustment();
        match picked {
            Picked::One(at) => {
                let shown = self.shown.borrow();
                let bounds = shown
                    .get(at)
                    .and_then(|chip| chip.compute_bounds(&self.view));
                if let Some(bounds) = bounds {
                    let top = to.value() + f64::from(bounds.y());
                    to.clamp_page(top, top + f64::from(bounds.height()));
                }
            }
            Picked::Nothing if self.has_focus() => to.set_value(to.upper() - to.page_size()),
            _ => {}
        }
    }

    fn key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        use gdk::ModifierType as Mod;
        use glib::Propagation::{Proceed, Stop};
        let count = self.entries.borrow().len();
        // Held keys are pressed on their way to a shortcut.
        let holds = matches!(
            key,
            gdk::Key::Control_L | gdk::Key::Control_R | gdk::Key::Shift_L | gdk::Key::Shift_R
        );
        let command =
            state & (Mod::CONTROL_MASK | Mod::SHIFT_MASK | Mod::ALT_MASK | Mod::SUPER_MASK);
        let step = match key.to_lower() {
            _ if self.composing.get() => None,
            gdk::Key::z if command == Mod::CONTROL_MASK => Some(true),
            gdk::Key::z if command == Mod::CONTROL_MASK | Mod::SHIFT_MASK => Some(false),
            gdk::Key::y if command == Mod::CONTROL_MASK => Some(false),
            _ => None,
        };
        if let Some(back) = step {
            self.fields.step(back);
            return Stop;
        }
        if self.composing.get() || count == 0 && self.entry.text().is_empty() || holds {
            return Proceed;
        }
        let held = state & (Mod::CONTROL_MASK | Mod::ALT_MASK | Mod::SUPER_MASK);
        let with_control = held == Mod::CONTROL_MASK;
        let letter = key.to_lower();
        let picked = self.picked.get();
        if with_control && picked != Picked::Nothing && matches!(letter, gdk::Key::c | gdk::Key::x)
        {
            let copied = match picked {
                Picked::One(at) => self.entries.borrow()[at].clone(),
                _ => self.text(),
            };
            self.entry.clipboard().set_text(&copied);
            if letter == gdk::Key::x {
                match picked {
                    Picked::One(at) => self.remove(at),
                    _ => self.set(Vec::new(), ""),
                }
            }
            return Stop;
        }
        if with_control && letter == gdk::Key::a && count > 0 && self.entry.text().is_empty() {
            self.pick(Picked::All);
            return Stop;
        }
        let deletes = matches!(key, gdk::Key::BackSpace | gdk::Key::Delete);
        let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
        // Towards the first chip, which is on the right in Arabic.
        let (back, on) = match self.entry.direction() {
            gtk::TextDirection::Rtl => (gdk::Key::Right, gdk::Key::Left),
            _ => (gdk::Key::Left, gdk::Key::Right),
        };
        match picked {
            Picked::All => {
                let types = held.is_empty() && key.to_unicode().is_some_and(|c| !c.is_control());
                if deletes && held.is_empty() {
                    self.set(Vec::new(), "");
                    return Stop;
                }
                // Picked still as text comes in, to take their place.
                let pastes = with_control && letter == gdk::Key::v
                    || state.contains(Mod::SHIFT_MASK)
                        && matches!(key, gdk::Key::Insert | gdk::Key::KP_Insert);
                if !(types || pastes) {
                    self.pick(Picked::Nothing);
                }
                Proceed
            }
            Picked::One(at) if held.is_empty() => {
                if deletes {
                    self.remove(at);
                } else if key == back {
                    self.pick(Picked::One(at.saturating_sub(1)));
                } else if key == on {
                    self.pick(if at + 1 < count {
                        Picked::One(at + 1)
                    } else {
                        Picked::Nothing
                    });
                } else if enter {
                    self.edit(at);
                } else {
                    self.pick(Picked::Nothing);
                    return Proceed;
                }
                Stop
            }
            _ if !held.is_empty() => Proceed,
            _ => {
                let at_start =
                    self.entry.position() == 0 && self.entry.selection_bounds().is_none();
                // The first press only picks the chip, so a stray one never
                // drops anybody.
                if count > 0 && at_start && (key == gdk::Key::BackSpace || key == back) {
                    self.pick(Picked::One(count - 1));
                    return Stop;
                }
                if enter && !self.entry.text().trim().is_empty() {
                    self.finish();
                    return Stop;
                }
                Proceed
            }
        }
    }

    fn redraw(self: &Rc<Self>) {
        for old in self.shown.take() {
            self.wrap.remove(&old);
        }
        let chips: Vec<gtk::Widget> = self
            .entries
            .borrow()
            .iter()
            .enumerate()
            .map(|(at, entry)| chip(Rc::downgrade(self), at, entry))
            .collect();
        for chip in chips.iter().rev() {
            self.wrap.prepend(chip);
        }
        self.shown.replace(chips);
    }
}

/// The chip of the recipient at `at`: its name, else its address.
fn chip(field: Weak<Chips>, at: usize, entry: &str) -> gtk::Widget {
    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    chip.add_css_class("recipient-chip");
    if !is_complete(entry) {
        chip.add_css_class("invalid");
    }
    chip.set_tooltip_text(Some(entry));
    // One to mend, as it was entered.
    let shown = if is_complete(entry) {
        address_name(entry)
    } else {
        entry.to_string()
    };
    chip.append(&super::label(&shown, &[]));
    let remove = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(tf(
            "composer.actions.removeRecipient",
            &[("recipient", &entry)],
        ))
        .css_classes(["flat", "circular"])
        .valign(gtk::Align::Center)
        // The keyboard has Backspace for it, and stays in the text.
        .focusable(false)
        .build();
    let from = field.clone();
    remove.connect_clicked(move |_| {
        if let Some(field) = from.upgrade() {
            field.remove(at);
            field.entry.grab_focus_without_selecting();
        }
    });
    chip.append(&remove);
    let press = gtk::GestureClick::new();
    press.connect_released(move |press, times, _, _| {
        let Some(field) = field.upgrade() else { return };
        press.set_state(gtk::EventSequenceState::Claimed);
        if times == 2 {
            field.edit(at);
        } else {
            field.entry.grab_focus_without_selecting();
            field.pick(Picked::One(at));
        }
    });
    chip.add_controller(press);
    chip.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> (Vec<String>, String) {
        finished(text)
    }

    #[test]
    fn a_separator_finishes_a_recipient() {
        assert_eq!(split("bo"), (vec![], "bo".into()));
        assert_eq!(split("b@x.org"), (vec![], "b@x.org".into()));
        assert_eq!(split("b@x.org,"), (vec!["b@x.org".into()], "".into()));
        assert_eq!(split("b@x.org; ca"), (vec!["b@x.org".into()], "ca".into()));
        assert_eq!(split(""), (vec![], "".into()));
        assert_eq!(split(", "), (vec![], "".into()));
    }

    #[test]
    fn a_space_finishes_an_address_but_no_name() {
        assert_eq!(split("b@x.org "), (vec!["b@x.org".into()], "".into()));
        assert_eq!(split("Bob "), (vec![], "Bob ".into()));
        assert_eq!(split("Bob Brown <b@x"), (vec![], "Bob Brown <b@x".into()));
        assert_eq!(split("\"Doe, "), (vec![], "\"Doe, ".into()));
    }

    #[test]
    fn a_pasted_list_leaves_its_last_to_finish() {
        let (done, left) = split("a@x.org\nBob <b@x.org>\nc@x.org");
        assert_eq!(done, ["a@x.org", "Bob <b@x.org>"]);
        assert_eq!(left, "c@x.org");
    }

    #[test]
    fn a_list_opens_as_it_was_kept() {
        for list in [
            "",
            "a@x.org",
            "\"Doe, Jo\" <j@x.org>, Bob <b@x.org>",
            "a@x.org, bo",
        ] {
            let (entries, left) = opened(list);
            assert_eq!(joined(&entries, &left), list);
        }
        assert_eq!(opened("a@x.org, bo"), (vec!["a@x.org".into()], "bo".into()));
        assert_eq!(opened("a@x.org").0, ["a@x.org"]);
    }

    #[test]
    fn a_chip_lands_where_it_is_let_go_in_its_own_field() {
        // Before itself, or before the one after it: where it is.
        assert_eq!(landing(1, 1), None);
        assert_eq!(landing(1, 2), None);
        assert_eq!(landing(0, 2), Some(1));
        assert_eq!(landing(2, 0), Some(0));
    }

    #[test]
    fn addresses_with_only_spaces_between_split() {
        let (done, left) = split("a@x.org b@x.org");
        assert_eq!((done, left), (vec!["a@x.org".into()], "b@x.org".into()));
        assert_eq!(opened("a@x.org b@x.org").0, ["a@x.org", "b@x.org"]);
    }

    #[test]
    fn undo_goes_back_by_chips_and_runs_of_typing() {
        let held = |entries: &[&str], typed: &str| {
            vec![Held {
                entries: entries.iter().map(|entry| entry.to_string()).collect(),
                typed: typed.into(),
            }]
        };
        let mut history = History {
            now: held(&[], ""),
            ..History::default()
        };
        for typed in ["b", "b@", "b@x"] {
            history.note(held(&[], typed));
        }
        history.note(held(&["b@x"], ""));
        assert_eq!(history.step(true), Some(held(&[], "b@x")));
        assert_eq!(history.step(true), Some(held(&[], "")));
        assert_eq!(history.step(true), None);
        assert_eq!(history.step(false), Some(held(&[], "b@x")));
        assert_eq!(history.step(false), Some(held(&["b@x"], "")));
        assert_eq!(history.step(false), None);
        // Leaving the field makes a chip of what is typed, which is no step.
        history.step(true);
        history.amend(held(&["b@x"], ""));
        assert_eq!(history.step(true), Some(held(&[], "")));
        assert_eq!(history.step(false), Some(held(&["b@x"], "")));
        // Something new after going back ends what could be redone.
        history.step(true);
        history.note(held(&["c@x"], ""));
        assert_eq!(history.step(false), None);
    }

    #[test]
    fn typing_in_another_field_is_another_step() {
        let typed = |to: &str, cc: &str| {
            [to, cc]
                .map(|typed| Held {
                    entries: Vec::new(),
                    typed: typed.into(),
                })
                .to_vec()
        };
        let mut history = History {
            now: typed("", ""),
            ..History::default()
        };
        for (to, cc) in [("a", ""), ("ab", ""), ("ab", "c"), ("ab", "cd")] {
            history.note(typed(to, cc));
        }
        assert_eq!(history.step(true), Some(typed("ab", "")));
        assert_eq!(history.step(true), Some(typed("", "")));
    }

    #[test]
    fn a_line_cut_short_keeps_to_itself() {
        let (entries, left) = opened("\"Bob <bob@x.org>\nalice@x.org");
        assert_eq!(joined(&entries, &left), "Bob <bob@x.org>, alice@x.org");
        assert_eq!(closed("\"b@x.org".into()), "b@x.org");
        assert_eq!(opened("\"Bob <b@x.org>").0, ["Bob <b@x.org>"]);
        assert_eq!(
            closed("\"Doe, Jo < j@x.org >".into()),
            "\"Doe, Jo\" <j@x.org>"
        );
        // Never an address nobody entered, and one entry still.
        for odd in [
            "ann<bob@x.org",
            "a\"b@x.org",
            "a@x.org<b@x.org",
            "Al <a@x.org> \"see <b@x.org>",
            "\"a@x.org <b@x.org>",
            "Bob <b@x.org",
        ] {
            let kept = closed(odd.into());
            assert!(!is_complete(&kept), "{kept}");
            assert_eq!(
                split_addresses(&format!("{kept}, c@x.org")),
                [&kept, "c@x.org"]
            );
            assert_eq!(closed(kept.clone()), kept);
        }
        for whole in [
            "b@x.org",
            "bob",
            "\"Doe, \\\"Jo\\\"\" <j@x.org>",
            "Bob <b@x.org>",
        ] {
            assert_eq!(closed(whole.into()), whole);
        }
    }

    #[test]
    fn tells_what_mail_can_go_to() {
        assert!(is_complete("b@x.org") && is_complete("\"Doe, Jo\" <j@x.org>"));
        assert!(!is_complete("bob") && !is_complete("Bob <bob>") && !is_complete("b@"));
    }
}
