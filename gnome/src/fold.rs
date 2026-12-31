//! Folding a long message in its bubble, as Meron does: the first lines,
//! fading out, above "… N more lines", which opens it in place; "Show less"
//! folds it again. Opening its quote ("•••") opens the whole message too, and
//! "Show less" undoes whatever opened it. A double-click on the bubble's
//! header opens or folds it, in whichever way the reader chose for long
//! messages: folded, scrolling inside, or in full. Meron's
//! spec/long-message-fold.json describes this for every frontend; the tests
//! below replay it against [`Fold`].

use super::i18n::{t, tf};
use crate::prefs::Long;
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::thread::LocalKey;
use std::time::{Duration, Instant};

/// How tall a folded body is, as in Meron.
pub const FOLD_HEIGHT: i32 = 360;
/// A body hiding fewer lines than this shows whole: folding it would save
/// less room than the button takes.
const MIN_FOLDED_LINES: i32 = 3;
const FADE_HEIGHT: f32 = 48.0;
/// The room at a bubble's sides (see `.bubble` in style.rs).
const BUBBLE_PADDING: i32 = 14;
/// One arrow-key step through a conversation, as in Meron.
const LINE_STEP: f64 = 40.0;
/// Share of the visible height a page moves, leaving a few lines of overlap
/// to keep the reader's place, as in Meron.
const PAGE_FRACTION: f64 = 0.85;
/// About a line: how much above its bottom edge shows of what has focus.
const FOCUS_HEIGHT: f64 = 24.0;

/// Where a folded body `height` tall, showing `content` of it, has scrolled
/// to after moving by `delta` from `offset`: never past either end.
pub fn scrolled_offset(offset: f64, delta: f64, content: i32, height: i32) -> f64 {
    let end = f64::from((content - height).max(0));
    (offset + delta).clamp(0.0, end)
}

/// Where a cut-off body `height` tall, showing `content` of it from `offset`
/// on, scrolls to so the stretch `top` to `bottom` of it shows: nowhere when
/// it already does, else with the stretch in the middle, or from its top when
/// it is taller than the body.
fn offset_showing(offset: f64, top: f64, bottom: f64, content: i32, height: i32) -> f64 {
    let room = f64::from(height);
    if top >= offset && bottom <= offset + room {
        return offset;
    }
    let above = ((room - (bottom - top)) / 2.0).max(0.0);
    scrolled_offset(top - above, 0.0, content, height)
}

/// How many lines of a body `content` tall a fold would hide, or 0 when it
/// is short enough to show whole.
pub fn folded_line_count(content: i32, line: i32) -> i32 {
    if line <= 0 || content <= FOLD_HEIGHT {
        return 0;
    }
    let hidden = (content - FOLD_HEIGHT + line - 1) / line;
    if hidden >= MIN_FOLDED_LINES {
        hidden
    } else {
        0
    }
}

thread_local!(static LONG: Cell<Long> = const { Cell::new(Long::Folds) });

/// What becomes of long bodies from now on.
pub fn set_long(long: Long) {
    LONG.set(long);
}

type Keys = RefCell<HashSet<String>>;

thread_local! {
    // What the reader opened this session, by message, so a conversation
    // shown again comes back the way it was left.
    static OPEN: Keys = RefCell::default();
    // Shown whole with a double-click on the header where long messages
    // scroll inside their bubbles. Apart from OPEN, which a search or a quote
    // fills too: shown whole there, a body has no button to cap it again.
    static EXPANDED: Keys = RefCell::default();
    static QUOTE_OPEN: Keys = RefCell::default();
    // Folded with a double-click on the header where long messages show in
    // full.
    static COLLAPSED: Keys = RefCell::default();
    // Bodies whose quote was opened while they were open: "Show less" closes
    // it again.
    static QUOTE_OPENED: Keys = RefCell::default();
    // The key of a sent reply's stand-in, by the id of the server's copy that
    // took its place.
    static SENT_COPIES: RefCell<HashMap<String, String>> = RefCell::default();
    // Sent replies shown before the server has them: id, what they say, and
    // when they were sent.
    static STAND_INS: RefCell<Vec<(String, String, i64)>> = RefCell::default();
    // How many stand-ins were made: each gets its own id, never one an
    // adopted stand-in had.
    static STAND_IN_COUNT: Cell<u64> = const { Cell::new(0) };
}

const STAND_IN_PREFIX: &str = "local-send-";

/// How far the server's clock may be behind this computer's.
const CLOCK_SLACK: i64 = 5 * 60;

/// An id for a reply shown before the server has it.
pub fn stand_in() -> String {
    let count = STAND_IN_COUNT.get() + 1;
    STAND_IN_COUNT.set(count);
    format!("{STAND_IN_PREFIX}{count}")
}

/// The reply shown as the stand-in `id`, saying `body`, was sent at `sent_at`:
/// the server's copy, once read, keeps what the reader opened in it
/// ([`adopt_sent_copy`]).
pub fn await_copy(id: &str, body: &str, sent_at: i64) {
    // It has come already.
    if SENT_COPIES.with_borrow(|copies| copies.values().any(|local| local == id)) {
        return;
    }
    let said = comparable(body).trim().to_string();
    STAND_INS.with_borrow_mut(|stand_ins| stand_ins.push((id.to_string(), said, sent_at)));
}

/// Message `id`, read from the server, is the copy of a sent reply shown
/// before as a stand-in, when it is one of mine saying what that said, from
/// no earlier than that was sent: it takes over the stand-in's state.
/// Servers may rewrite the Message-ID, so what it says, and when, decides:
/// an older "Thanks" elsewhere is another message.
pub fn adopt_sent_copy(id: &str, outgoing: bool, body: &str, date: i64) {
    // A stand-in is shown through here too: it is no copy of itself.
    if !outgoing
        || id.starts_with(STAND_IN_PREFIX)
        || SENT_COPIES.with_borrow(|copies| copies.contains_key(id))
    {
        return;
    }
    let body = comparable(body);
    let body = body.trim_start();
    let found = STAND_INS.with_borrow_mut(|stand_ins| {
        let at = stand_ins.iter().position(|(_, said, sent_at)| {
            !said.is_empty() && says_first(body, said) && date >= sent_at - CLOCK_SLACK
        })?;
        Some(stand_ins.remove(at).0)
    });
    if let Some(local) = found {
        record_sent_copy(id, &local);
    }
}

/// Message `copy_id` is known to be the server's copy of the reply shown as
/// `local_id`, whatever it says: it takes over what was opened there.
pub fn hand_over(copy_id: &str, local_id: &str) {
    STAND_INS.with_borrow_mut(|stand_ins| stand_ins.retain(|(id, ..)| id != local_id));
    if !SENT_COPIES.with_borrow(|copies| copies.contains_key(copy_id)) {
        record_sent_copy(copy_id, local_id);
    }
}

/// Whether message `id` is a sent reply shown before the server has it.
pub fn is_stand_in(id: &str) -> bool {
    id.starts_with(STAND_IN_PREFIX)
}

/// Whether a server's copy with `body` says what was sent, `said`.
pub fn copy_says(body: &str, said: &str) -> bool {
    let (body, said) = (comparable(body), comparable(said));
    let said = said.trim();
    !said.is_empty() && says_first(body.trim_start(), said)
}

/// `text` with "\r\n" line ends as "\n" and no spaces ending a line: how a
/// server may store what was sent differs in these.
fn comparable(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `body` starts with all of `said`, ending there or at a line end:
/// the server's copy may carry a quote or signature below, but "Ok" is not
/// "Okay".
fn says_first(body: &str, said: &str) -> bool {
    body.strip_prefix(said)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\n'))
}

/// The last layout of a frame after which something may still change: GTK lays
/// out at most four times for one, and what then still waits for a layout
/// isn't drawn at all.
const LAST_CHANGE: u32 = 3;

/// How many times `clock` has laid out for its frame now, none between frames.
/// Within a layout, that one may not be counted yet.
fn layouts(clock: &gdk::FrameClock) -> Rc<Cell<u32>> {
    type Counts = Vec<(glib::WeakRef<gdk::FrameClock>, Rc<Cell<u32>>)>;
    thread_local!(static COUNTS: RefCell<Counts> = RefCell::default());
    COUNTS.with_borrow_mut(|counts| {
        counts.retain(|(of, _)| of.upgrade().is_some());
        if let Some((_, count)) = counts
            .iter()
            .find(|(of, _)| of.upgrade().as_ref() == Some(clock))
        {
            return count.clone();
        }
        // Which layout this first one is asked from isn't known: as if late.
        let count = Rc::new(Cell::new(LAST_CHANGE));
        let counted = count.clone();
        clock.connect_before_paint(move |_| counted.set(0));
        let counted = count.clone();
        clock.connect_after_paint(move |_| counted.set(0));
        let counted = count.clone();
        clock.connect_layout(move |_| counted.set(counted.get() + 1));
        counts.push((clock.downgrade(), count.clone()));
        count
    })
}

/// Has `clock` lay out once more, in its next frame when this one, laid out
/// `layouts` times, has no room for what that may change.
fn request_layout(clock: &gdk::FrameClock, layouts: u32) {
    if layouts < LAST_CHANGE {
        clock.request_phase(gdk::FrameClockPhase::LAYOUT);
        return;
    }
    let clock = clock.clone();
    glib::idle_add_local_once(move || clock.request_phase(gdk::FrameClockPhase::LAYOUT));
}

/// Runs `f` once the window `widget` is in has laid out what changed, before
/// it is drawn: where things are on screen is known only then. What `f`
/// changes in turn is laid out again for the same frame, so the reader never
/// sees a frame of it half done; after too many layouts for one frame, `f`
/// waits for the next.
pub fn after_layout(widget: &impl IsA<gtk::Widget>, f: impl FnOnce() + 'static) {
    let Some(clock) = widget.frame_clock() else {
        // Not shown yet: no frame to wait for.
        glib::idle_add_local_once(f);
        return;
    };
    let layouts = layouts(&clock);
    let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
    let f = Cell::new(Some(f));
    let id = clock.connect_layout({
        let (handler, layouts) = (handler.clone(), layouts.clone());
        move |clock| {
            if layouts.get() > LAST_CHANGE {
                request_layout(clock, layouts.get());
                return;
            }
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
            if let Some(f) = f.take() {
                f();
            }
        }
    });
    handler.set(Some(id));
    request_layout(&clock, layouts.get());
}

fn remember(keys: &'static LocalKey<Keys>, key: &str, on: bool) {
    keys.with_borrow_mut(|keys| {
        if on {
            keys.insert(key.to_string());
        } else {
            keys.remove(key);
        }
    });
}

fn remembered(keys: &'static LocalKey<Keys>, key: &str) -> bool {
    keys.with_borrow(|keys| keys.contains(key))
}

/// The server's copy `copy_id` of a sent reply took the place of the bubble
/// `local_id`: it keeps what the reader opened there.
pub fn record_sent_copy(copy_id: &str, local_id: &str) {
    if copy_id != local_id {
        let key = key_for(local_id);
        SENT_COPIES.with_borrow_mut(|copies| copies.insert(copy_id.to_string(), key));
    }
}

fn key_for(message_id: &str) -> String {
    SENT_COPIES
        .with_borrow(|copies| copies.get(message_id).cloned())
        .unwrap_or_else(|| message_id.to_string())
}

/// The search match the reader folded each body over ("Show less"), by
/// body: one conversation's, kept while it is shown, so drawn anew after a
/// reply is sent it keeps them folded.
pub type Dismissed = Rc<RefCell<HashMap<String, String>>>;

/// What a body shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shows {
    /// Its first lines, above "… N more lines". Unmeasured, a body starts
    /// so, so a long one never shows whole for a moment before it folds.
    #[default]
    Folded,
    /// All of it, above "Show less".
    Open,
    /// Cut off at the fold, scrolling inside, with no button: the reader
    /// chose to scroll long messages inside their bubbles.
    Capped,
    /// All of it, with no button.
    Whole,
}

/// How the conversation follows a body that changed size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    /// It grew downwards from where it is: the conversation keeps its start
    /// in place.
    Kept,
    /// It got shorter: it is brought back into view, as the reader may have
    /// read on past it.
    Revealed { quote_closed: bool },
}

/// Whether a body showing `shows`, with more of it than it shows when
/// `more_to_show`, scrolls inside itself rather than leaving the wheel to its
/// conversation, which `conversation_scrolls` or fits its view. Scrolling a
/// box inside a conversation that scrolls too is hard to steer, both under
/// one wheel: a folded body only scrolls where nothing else would, so the
/// wheel turned over "… N more lines" reads on, without a click first.
pub fn scrolls_inside(shows: Shows, more_to_show: bool, conversation_scrolls: bool) -> bool {
    more_to_show
        && match shows {
            Shows::Capped => true,
            Shows::Folded => !conversation_scrolls,
            Shows::Open | Shows::Whole => false,
        }
}

/// Whether a message's body is open, and what opened it: the fold's
/// decisions, apart from the widgets.
pub struct Fold {
    key: String,
    dismissed: Dismissed,
    /// Never folds, nor scrolls inside: the traditional layout, the message's
    /// own tab. What happens there leaves its bubble's fold alone.
    whole: Cell<bool>,
}

impl Fold {
    pub fn new(message_id: &str) -> Self {
        Self::sharing(message_id, Dismissed::default())
    }

    /// One of the conversation's bodies whose dismissed matches are kept in
    /// `dismissed`.
    pub fn sharing(message_id: &str, dismissed: Dismissed) -> Self {
        Self {
            key: key_for(message_id),
            dismissed,
            whole: Cell::new(false),
        }
    }

    /// Shows its body whole from now on, wherever it is.
    pub fn set_whole(&self) {
        self.whole.set(true);
    }

    pub fn is_whole(&self) -> bool {
        self.whole.get()
    }

    /// The search match the reader folded the body over: "Show less" wins
    /// over the search until it moves on.
    fn dismissed_key(&self) -> Option<String> {
        self.dismissed.borrow().get(&self.key).cloned()
    }

    fn set_dismissed(&self, search: Option<&str>) {
        let mut keys = self.dismissed.borrow_mut();
        match search {
            Some(search) => keys.insert(self.key.clone(), search.to_string()),
            None => keys.remove(&self.key),
        };
    }

    /// Opened in its bubble, where long messages fold.
    pub fn is_open(&self) -> bool {
        remembered(&OPEN, &self.key)
    }

    /// Shown whole by a double-click on its header, where long messages
    /// scroll inside their bubbles.
    fn is_expanded(&self) -> bool {
        remembered(&EXPANDED, &self.key)
    }

    /// Folded by a double-click on its header, where long messages show in
    /// full.
    fn is_collapsed(&self) -> bool {
        remembered(&COLLAPSED, &self.key)
    }

    pub fn quote_is_open(&self) -> bool {
        remembered(&QUOTE_OPEN, &self.key)
    }

    /// Whether the search parked on match `search` holds the body open.
    fn held(&self, search: Option<&str>) -> bool {
        search.is_some() && search != self.dismissed_key().as_deref()
    }

    /// What a body that is `long` shows, while the search is parked on match
    /// `search` in it.
    pub fn shows(&self, long: bool, search: Option<&str>) -> Shows {
        if !long || self.is_whole() {
            return Shows::Whole;
        }
        match LONG.get() {
            Long::Folds if self.is_open() || self.held(search) => Shows::Open,
            Long::Folds => Shows::Folded,
            Long::Scrolls if self.is_expanded() => Shows::Whole,
            Long::Scrolls => Shows::Capped,
            Long::Whole if self.is_collapsed() && !self.held(search) => Shows::Folded,
            Long::Whole => Shows::Whole,
        }
    }

    /// Whether a body that is `long` shows folded, while the search is
    /// parked on match `search` in it.
    pub fn folded(&self, long: bool, search: Option<&str>) -> bool {
        self.shows(long, search) == Shows::Folded
    }

    /// Whether the reader folded the body over search match `search`.
    pub fn dismissed(&self, search: &str) -> bool {
        self.dismissed_key().as_deref() == Some(search)
    }

    /// Opens the body, the way its long messages show: where they show in
    /// full, it is whole again, with no "Show less".
    fn open(&self) {
        match LONG.get() {
            Long::Folds => remember(&OPEN, &self.key, true),
            Long::Scrolls => remember(&EXPANDED, &self.key, true),
            Long::Whole => remember(&COLLAPSED, &self.key, false),
        }
    }

    /// "… N more lines".
    pub fn more(&self) {
        self.open();
    }

    /// "Show less", while the search is parked on match `search` in the
    /// body, or not. Returns whether it closed the quote too.
    pub fn less(&self, search: Option<&str>) -> bool {
        let close = QUOTE_OPENED.with_borrow_mut(|keys| keys.remove(&self.key));
        if close {
            remember(&QUOTE_OPEN, &self.key, false);
        }
        if search.is_some() {
            self.set_dismissed(search);
        }
        remember(&OPEN, &self.key, false);
        close
    }

    /// The reader opened the quote: a folded body opens too, to show it.
    /// Shown whole, or scrolling inside its bubble, there is nothing to open.
    pub fn open_quote(&self) {
        remember(&QUOTE_OPEN, &self.key, true);
        if self.is_whole() {
            return;
        }
        match LONG.get() {
            Long::Folds => {
                remember(&QUOTE_OPENED, &self.key, true);
                remember(&OPEN, &self.key, true);
            }
            Long::Whole => remember(&COLLAPSED, &self.key, false),
            Long::Scrolls => {}
        }
    }

    /// The reader opened a part of the body that was closed: a folded body
    /// opens too, to show it. Shown whole, or scrolling inside its bubble,
    /// there is nothing to open.
    pub fn open_part(&self) {
        if !self.is_whole() && LONG.get() != Long::Scrolls {
            self.open();
        }
    }

    pub fn close_quote(&self) {
        remember(&QUOTE_OPEN, &self.key, false);
    }

    /// The search parked on match `search` in this body, or left it (None).
    /// A body it opens stays open once it leaves.
    pub fn search(&self, search: Option<&str>) {
        match search {
            None => self.set_dismissed(None),
            Some(search) => {
                if !self.dismissed(search) {
                    // On another match: what was dismissed is over.
                    self.set_dismissed(None);
                    self.open_part();
                }
            }
        }
    }

    /// Keyboard focus moved to something whose bottom edge is `bottom` from
    /// the top of a body that is `long`. Below the fold, where nobody would
    /// see it, that opens the body; above, the body stays as it is. Returns
    /// whether it opened.
    pub fn focused_at(&self, bottom: f64, long: bool) -> bool {
        let opens = bottom > f64::from(FOLD_HEIGHT) && self.folded(long, None);
        if opens {
            self.open();
        }
        opens
    }

    /// A double-click on the header of a body that is `long`, while the
    /// search is parked on match `search` in it: a body cut short shows
    /// whole, and a whole one goes back to how its long messages show,
    /// folded or capped; where they show in full, it folds. Returns how the
    /// conversation follows, or None when nothing changed.
    pub fn header(&self, long: bool, search: Option<&str>) -> Option<Moved> {
        if !long || self.is_whole() {
            return None;
        }
        match (self.shows(long, search), LONG.get()) {
            (Shows::Folded | Shows::Capped, _) => {
                self.open();
                Some(Moved::Kept)
            }
            (Shows::Open, _) => Some(Moved::Revealed {
                quote_closed: self.less(search),
            }),
            (Shows::Whole, Long::Scrolls) => {
                remember(&EXPANDED, &self.key, false);
                Some(Moved::Revealed {
                    quote_closed: false,
                })
            }
            (Shows::Whole, _) => {
                // The search parked in it gives way, until it moves on.
                if search.is_some() {
                    self.set_dismissed(search);
                }
                remember(&COLLAPSED, &self.key, true);
                Some(Moved::Revealed {
                    quote_closed: false,
                })
            }
        }
    }
}

/// Where the bottom edge of what has keyboard focus in `widget` is, from the
/// top of `fold`. A message's text is one label with its links in it, so
/// there it is the line the focused link is on, not the whole label. None
/// for a web view, whose page reports this itself, or when it isn't shown.
fn focus_bottom(widget: &gtk::Widget, fold: &FoldBox) -> Option<f64> {
    if widget.is::<webkit::WebView>() {
        return None;
    }
    let Some(label) = widget.downcast_ref::<gtk::Label>() else {
        return widget
            .compute_bounds(fold)
            .map(|bounds| f64::from(bounds.y() + bounds.height()));
    };
    // A selectable label puts its cursor on the link it focuses, selecting
    // nothing: selection_bounds() is None then, so read the cursor itself.
    let cursor = label_cursor(label)?;
    let text = label.layout().text();
    let index = text
        .char_indices()
        .nth(usize::try_from(cursor).ok()?)
        .map_or(text.len(), |(index, _)| index);
    let line = label.layout().index_to_pos(i32::try_from(index).ok()?);
    let (_, top) = label.layout_offsets();
    let bottom = (line.y() + line.height()) as f32 / gtk::pango::SCALE as f32 + top as f32;
    label
        .compute_point(fold, &graphene::Point::new(0.0, bottom))
        .map(|point| f64::from(point.y()))
}

/// Where the cursor of a selectable `label` is, in characters.
fn label_cursor(label: &gtk::Label) -> Option<i32> {
    use gtk::glib::translate::ToGlibPtr;
    if !label.is_selectable() {
        return None;
    }
    let (mut start, mut end) = (0, 0);
    // Sets both bounds whether or not they select anything; its return value
    // only says whether they do.
    unsafe {
        gtk::ffi::gtk_label_get_selection_bounds(label.to_glib_none().0, &mut start, &mut end);
    }
    Some(start)
}

/// Wider than any conversation gets.
const AS_WIDE_AS_IT_MAY: i32 = 4096;

/// How large `child` must and would like to be. A web view would like to be
/// as large as its page already is, so it could only ever grow: it is as tall
/// as its page was measured to be, which is what it is told to be at least,
/// and how wide is for `wanted` to say.
fn asked_size(child: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32) {
    let (min, natural, _, _) = child.measure(orientation, for_size);
    if child.is::<webkit::WebView>() {
        (min, min)
    } else {
        (min, natural)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FoldBox {
        pub child: RefCell<Option<gtk::Widget>>,
        pub folded: Cell<bool>,
        pub content_height: Cell<i32>,
        pub fold: OnceCell<Fold>,
        pub more: OnceCell<gtk::Button>,
        pub less: OnceCell<gtk::Button>,
        pub bodies: OnceCell<Weak<Bodies>>,
        pub close_quote: RefCell<Option<Box<dyn Fn()>>>,
        /// The search match it is on in this body, if any.
        pub search: RefCell<Option<String>>,
        /// Takes the whole width it is offered, as a feed post does, rather
        /// than being as wide as its text, as a bubble is.
        pub fills_width: Cell<bool>,
        /// How wide a web page in it would like to be, which it can't say
        /// itself. 0 for what says so.
        pub wanted: Cell<i32>,
        /// What it shows, as last refreshed.
        pub shows: Cell<Shows>,
        /// How far it reaches past its text, over the padding of the bubble
        /// around it: its scrollbar is at the bubble's edge, as in Meron.
        pub gutter: Cell<i32>,
        pub bar: OnceCell<gtk::Scrollbar>,
        /// How far a folded body has scrolled inside itself, in a
        /// conversation that fits its view.
        pub offset: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FoldBox {
        const NAME: &'static str = "MeronFoldBox";
        type Type = super::FoldBox;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FoldBox {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_overflow(gtk::Overflow::Hidden);
            // In a conversation that fits its view, the wheel has nothing
            // else to move: a folded body scrolls inside itself then.
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            let this = self.obj().downgrade();
            scroll.connect_scroll(move |controller, _, dy| {
                let Some(this) = this.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                // A wheel's click moves as far as the conversation's would.
                let step = match controller.unit() {
                    gdk::ScrollUnit::Wheel => f64::from(this.height()).powf(2.0 / 3.0),
                    _ => 1.0,
                };
                if this.scroll_inside(dy * step) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            self.obj().add_controller(scroll);
            let bar = gtk::Scrollbar::new(gtk::Orientation::Vertical, None::<&gtk::Adjustment>);
            // Thin over the text until it is pointed at, as others are.
            bar.add_css_class("overlay-indicator");
            let pointing = gtk::EventControllerMotion::new();
            pointing.connect_enter(|pointing, _, _| {
                if let Some(bar) = pointing.widget() {
                    bar.add_css_class("hovering");
                }
            });
            pointing.connect_leave(|pointing| {
                if let Some(bar) = pointing.widget() {
                    bar.remove_css_class("hovering");
                }
            });
            bar.add_controller(pointing);
            let this = self.obj().downgrade();
            bar.adjustment().connect_value_changed(move |adjustment| {
                if let Some(this) = this.upgrade() {
                    this.scroll_to(adjustment.value());
                }
            });
            bar.set_parent(&*self.obj());
            bar.set_child_visible(false);
            let _ = self.bar.set(bar);
            // Unmeasured, a body starts folded, so a long one never shows
            // whole for a moment before it folds.
            self.folded.set(true);
        }

        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
            if let Some(bar) = self.bar.get() {
                bar.unparent();
            }
        }
    }

    impl WidgetImpl for FoldBox {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.child.borrow().clone() else {
                return (0, 0, -1, -1);
            };
            // Its width never depends on its height: asked how wide it must
            // be to fit the fold, a wrapping label would answer "unwrapped".
            // Its height is for the width it will get, at most its natural
            // one: a bubble is as wide as its text, so asked for the whole
            // row's width, the text would wrap less there than it will.
            let gutter = self.gutter.get();
            let for_size = match orientation {
                gtk::Orientation::Horizontal => -1,
                _ if for_size < 0 => for_size,
                _ if self.fills_width.get() => (for_size - gutter).max(0),
                _ => (for_size - gutter).max(0).min(
                    asked_size(&child, gtk::Orientation::Horizontal, -1)
                        .1
                        .max(self.wanted.get()),
                ),
            };
            let (min, natural) = asked_size(&child, orientation, for_size);
            if orientation == gtk::Orientation::Horizontal {
                let natural = natural.max(self.wanted.get());
                return (min + gutter, natural + gutter, -1, -1);
            }
            if self.folded.get() {
                (min.min(FOLD_HEIGHT), natural.min(FOLD_HEIGHT), -1, -1)
            } else {
                (min, natural, -1, -1)
            }
        }

        // The content always gets its full height, so how tall it is doesn't
        // depend on whether it is folded; the box cuts it off.
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let (whole, gutter) = (width, self.gutter.get());
            let width = (whole - gutter).max(0);
            let mirrored = self.obj().direction() == gtk::TextDirection::Rtl;
            let (_, natural) = asked_size(&child, gtk::Orientation::Vertical, width);
            let offset = if self.folded.get() {
                scrolled_offset(self.offset.get(), 0.0, natural, height)
            } else {
                0.0
            };
            self.offset.set(offset);
            let left = if mirrored { gutter } else { 0 };
            let shift =
                gsk::Transform::new().translate(&graphene::Point::new(left as f32, -offset as f32));
            child.allocate(width, natural.max(height), baseline, Some(shift));
            if let Some(bar) = self.bar.get() {
                let page = f64::from(height);
                bar.adjustment().configure(
                    offset,
                    0.0,
                    f64::from(natural),
                    40.0,
                    page * 0.85,
                    page,
                );
                let (_, wide, _, _) = bar.measure(gtk::Orientation::Horizontal, -1);
                let (least, _, _, _) = bar.measure(gtk::Orientation::Vertical, wide);
                let left = if mirrored { 0 } else { whole - wide };
                let shift =
                    gsk::Transform::new().translate(&graphene::Point::new(left as f32, 0.0));
                bar.allocate(wide, height.max(least), -1, Some(shift));
            }
            if self.content_height.replace(natural) != natural {
                // Not from within a layout pass: folding changes the layout.
                let this = self.obj().downgrade();
                after_layout(&*self.obj(), move || {
                    if let Some(this) = this.upgrade() {
                        this.refresh();
                    }
                });
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let this = self.obj();
            let (width, height) = (this.width() as f32, this.height() as f32);
            // Scrolled to its end, nothing is cut off.
            if !self.folded.get()
                || self.content_height.get() as f32 <= height + self.offset.get() as f32
            {
                this.snapshot_child(&child, snapshot);
                if let Some(bar) = self.bar.get() {
                    this.snapshot_child(bar, snapshot);
                }
                return;
            }
            // Faded out towards the cut, whatever the bubble's color.
            snapshot.push_mask(gsk::MaskMode::Alpha);
            snapshot.append_linear_gradient(
                &graphene::Rect::new(0.0, 0.0, width, height),
                &graphene::Point::new(0.0, height - FADE_HEIGHT),
                &graphene::Point::new(0.0, height),
                &[
                    gsk::ColorStop::new(0.0, gdk::RGBA::BLACK),
                    gsk::ColorStop::new(1.0, gdk::RGBA::TRANSPARENT),
                ],
            );
            snapshot.pop();
            this.snapshot_child(&child, snapshot);
            snapshot.pop();
            if let Some(bar) = self.bar.get() {
                this.snapshot_child(bar, snapshot);
            }
        }
    }
}

glib::wrapper! {
    /// A message body that folds when long: while folded, its content keeps
    /// its full height (and so its layout), cut off at the fold. It owns the
    /// fold's state and the buttons under it ([`FoldBox::new`]).
    pub struct FoldBox(ObjectSubclass<imp::FoldBox>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FoldBox {
    /// The body of message `message_id` in a conversation's `bodies`, and the
    /// box to put in the bubble: the body with "… N more lines" and "Show
    /// less" under it. The content comes later ([`FoldBox::set_content`]):
    /// its quote toggle opens the body too.
    pub fn new(message_id: &str, bodies: &Rc<Bodies>) -> (Self, gtk::Box) {
        let this: Self = glib::Object::new();
        let more = gtk::Button::new();
        let less = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("go-up-symbolic")
                    .label(t("common.showLess"))
                    .build(),
            )
            .build();
        for button in [&more, &less] {
            button.add_css_class("fold-button");
            button.set_halign(gtk::Align::End);
            button.set_visible(false);
        }
        let weak = this.downgrade();
        more.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.hold();
                this.fold().more();
                this.refresh();
            }
        });
        let weak = this.downgrade();
        less.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.show_less();
            }
        });
        // A link or toggle reached with the keyboard below the fold opens
        // the body, rather than having focus where nobody can see it. Only
        // the keyboard: a click lands where the reader can see. An HTML
        // mail's page says itself where its focused link is.
        let keys = gtk::EventControllerKey::new();
        let weak = this.downgrade();
        keys.connect_key_released(move |_, key, _, _| {
            let Some(this) = weak.upgrade() else { return };
            // Scrolling inside its bubble, the body follows focus only as
            // that moves: other keys may have just scrolled it elsewhere.
            let moves = matches!(
                key,
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
            );
            if this.imp().shows.get() == Shows::Capped && !moves {
                return;
            }
            let focused = this.root().and_then(|root| root.focus());
            if let Some(bottom) = focused.and_then(|widget| focus_bottom(&widget, &this)) {
                // From the top of the box, which shows its content scrolled.
                this.focused_at(bottom + this.imp().offset.get());
            }
        });
        this.add_controller(keys);

        let imp = this.imp();
        let _ = imp
            .fold
            .set(Fold::sharing(message_id, bodies.dismissed.clone()));
        let _ = imp.more.set(more.clone());
        let _ = imp.less.set(less.clone());
        let _ = imp.bodies.set(Rc::downgrade(bodies));
        bodies.add(&this);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.append(&this);
        root.append(&more);
        root.append(&less);
        (this, root)
    }

    pub fn fold(&self) -> &Fold {
        self.imp().fold.get().expect("made by FoldBox::new")
    }

    /// Takes the whole width it is offered, as a feed post does, rather than
    /// being as wide as its text, as a bubble is.
    pub fn fill_width(&self) {
        self.imp().fills_width.set(true);
        self.queue_resize();
    }

    /// Reaches over the padding of the bubble it is in, as `.reaches-edge` in
    /// style.rs has it do.
    pub fn reach_edge(&self) {
        self.add_css_class("reaches-edge");
        self.imp().gutter.set(BUBBLE_PADDING);
        self.queue_resize();
    }

    /// A web page in it would like to be `width` wide, or as wide as it may.
    pub fn set_wanted(&self, width: Option<i32>) {
        let width = width.unwrap_or(AS_WIDE_AS_IT_MAY);
        if self.imp().wanted.replace(width) != width {
            self.queue_resize();
        }
    }

    /// Never folds, nor scrolls inside.
    pub fn show_whole(&self) {
        self.fold().set_whole();
        self.refresh();
    }

    /// Its scrollbar was moved.
    fn scroll_to(&self, offset: f64) {
        let was = self.imp().offset.get();
        if (offset - was).abs() > 0.5 {
            self.scroll_inside(offset - was);
        }
    }

    /// Shows its scrollbar while there is something to scroll in it.
    fn follow_bar(&self) {
        if let Some(bar) = self.imp().bar.get() {
            let scrolls = self.scrolls_inside();
            if bar.is_child_visible() != scrolls {
                bar.set_child_visible(scrolls);
                self.queue_draw();
            }
        }
    }

    /// Puts the body's content in, with the way to close its quote, if it
    /// has one.
    pub fn set_content(&self, content: &impl IsA<gtk::Widget>, close_quote: impl Fn() + 'static) {
        let imp = self.imp();
        if let Some(old) = imp.child.take() {
            old.unparent();
        }
        content.set_parent(self);
        imp.child.replace(Some(content.clone().upcast()));
        imp.close_quote.replace(Some(Box::new(close_quote)));
        self.queue_resize();
    }

    /// The reader opened the quote in the content.
    pub fn quote_opened(&self) {
        self.hold();
        self.fold().open_quote();
        self.refresh();
    }

    /// The reader opened a part of the content that was closed (see
    /// [`Fold::open_part`]).
    pub fn part_opened(&self) {
        self.hold();
        self.fold().open_part();
        self.refresh();
    }

    /// Something in the body took keyboard focus, its bottom edge this far
    /// down the body's content. A folded body opens when that is cut off, and
    /// one scrolling inside its bubble scrolls there.
    pub fn focused_at(&self, bottom: f64) {
        let shown = bottom - self.imp().offset.get();
        if self.fold().focused_at(shown, self.hidden_lines() > 0) {
            self.hold();
            self.refresh();
        } else if self.imp().shows.get() == Shows::Capped {
            self.show_inside(bottom - FOCUS_HEIGHT, bottom);
        }
    }

    /// Scrolls inside itself, if it does that, so the stretch `top` to
    /// `bottom` of its content shows. Returns how far the content moves up
    /// with the next layout.
    fn show_inside(&self, top: f64, bottom: f64) -> f64 {
        if !self.scrolls_inside() {
            return 0.0;
        }
        let imp = self.imp();
        let was = imp.offset.get();
        let offset = offset_showing(was, top, bottom, imp.content_height.get(), self.height());
        if offset != was {
            imp.offset.set(offset);
            self.queue_allocate();
            self.queue_draw();
        }
        offset - was
    }

    /// Folds or opens the body for its height now; whether that cuts it off
    /// where it wasn't, or the other way round, once laid out.
    fn recut(&self) -> bool {
        let was = self.imp().folded.get();
        self.refresh();
        self.imp().folded.get() != was
    }

    fn bodies(&self) -> Option<Rc<Bodies>> {
        self.imp().bodies.get().and_then(Weak::upgrade)
    }

    /// Its conversation is moved from here: it no longer follows its end.
    pub fn hold(&self) {
        if let Some(bodies) = self.bodies() {
            bodies.hold();
        }
    }

    /// Whether it scrolls inside itself (see [`scrolls_inside`]).
    fn scrolls_inside(&self) -> bool {
        let imp = self.imp();
        scrolls_inside(
            imp.shows.get(),
            imp.content_height.get() > self.height(),
            self.bodies().is_none_or(|bodies| bodies.scrolls()),
        )
    }

    /// Scrolls a folded body by `delta` inside itself, when its conversation
    /// fits the view and so has nothing to scroll; false when it leaves the
    /// wheel to the conversation.
    fn scroll_inside(&self, delta: f64) -> bool {
        if !self.scrolls_inside() {
            return false;
        }
        let imp = self.imp();
        let content = imp.content_height.get();
        let offset = scrolled_offset(imp.offset.get(), delta, content, self.height());
        // At its end, the wheel goes on to the conversation, if that moves.
        if imp.offset.replace(offset) == offset
            && self.bodies().is_some_and(|bodies| bodies.scrolls())
        {
            return false;
        }
        self.queue_allocate();
        self.queue_draw();
        true
    }

    /// The conversation's search is on match `key` in this body, or not.
    pub fn set_search(&self, key: Option<&str>) {
        let imp = self.imp();
        if imp.search.borrow().as_deref() == key {
            // A body drawn anew starts with no match, but may have one
            // dismissed from before: the search is not on it, so that ends.
            if key.is_none() {
                self.fold().search(None);
            }
            return;
        }
        imp.search.replace(key.map(str::to_string));
        if key.is_some() {
            crate::stack::open_around(self);
        }
        let long = self.hidden_lines() > 0;
        let cut = |shows| matches!(shows, Shows::Folded | Shows::Capped);
        let was_cut = cut(self.fold().shows(long, None));
        self.fold().search(key);
        if was_cut && !cut(self.fold().shows(long, None)) {
            self.hold();
        }
        self.refresh();
    }

    fn show_less(&self) {
        let search = self.imp().search.borrow().clone();
        let quote_closed = self.fold().less(search.as_deref());
        self.moved(Moved::Revealed { quote_closed });
    }

    /// A double-click on its bubble's header: opens it when cut short, and
    /// puts it back as its long messages show when whole (see
    /// [`Fold::header`]).
    pub fn header(&self) {
        let search = self.imp().search.borrow().clone();
        let long = self.hidden_lines() > 0;
        if let Some(moved) = self.fold().header(long, search.as_deref()) {
            self.moved(moved);
        }
    }

    /// Shows what the fold now says, and moves the conversation as it does.
    fn moved(&self, moved: Moved) {
        match moved {
            Moved::Kept => {
                self.hold();
                self.refresh();
            }
            Moved::Revealed { quote_closed } => {
                if quote_closed && let Some(close) = self.imp().close_quote.borrow().as_ref() {
                    close();
                }
                self.refresh();
                if let Some(bodies) = self.bodies() {
                    bodies.reveal(self.upcast_ref());
                }
            }
        }
    }

    /// Its own "Show less", while it offers one.
    fn showing_less(&self) -> Option<gtk::Button> {
        self.imp()
            .less
            .get()
            .filter(|less| less.is_visible())
            .cloned()
    }

    fn hidden_lines(&self) -> i32 {
        if self.fold().is_whole() {
            return 0;
        }
        let line = crate::prefs::message_line().round() as i32;
        folded_line_count(self.imp().content_height.get(), line.max(1))
    }

    /// Folds or opens the body for its height now, and shows its buttons.
    pub fn refresh(&self) {
        let imp = self.imp();
        let hidden = self.hidden_lines();
        let measured = imp.content_height.get() > 0;
        let shows = self.fold().shows(hidden > 0 || !measured, None);
        imp.shows.set(shows);
        let folded = matches!(shows, Shows::Folded | Shows::Capped);
        if imp.folded.replace(folded) != folded {
            // Folded again, it starts at its top.
            imp.offset.set(0.0);
            self.queue_resize();
        }
        if let (Some(more), Some(less)) = (imp.more.get(), imp.less.get()) {
            more.set_visible(shows == Shows::Folded && hidden > 0);
            more.set_label(&tf("chat.moreLines", &[("count", &hidden)]));
            less.set_visible(shows == Shows::Open && hidden > 0);
        }
        if let Some(bodies) = self.bodies() {
            bodies.update_after_layout();
        }
    }
}

/// How far a key moves a conversation, down for positive.
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyScroll {
    Lines(f64),
    Pages(f64),
}

/// What `key` does to the conversation while `focus` is in it: an arrow
/// steps, Page Up/Down and Space page. A field keeps every key for itself,
/// and a button its Space.
fn key_scroll(
    key: gdk::Key,
    modifiers: gdk::ModifierType,
    focus: Option<&gtk::Widget>,
) -> Option<KeyScroll> {
    let typing =
        focus.is_some_and(|widget| widget.is::<gtk::Text>() || widget.is::<gtk::TextView>());
    let pressing =
        focus.is_some_and(|widget| widget.is::<gtk::Button>() || widget.is::<gtk::CheckButton>());
    let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
    let other = modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    if typing || other {
        return None;
    }
    match key {
        gdk::Key::Down | gdk::Key::KP_Down if !shift => Some(KeyScroll::Lines(1.0)),
        gdk::Key::Up | gdk::Key::KP_Up if !shift => Some(KeyScroll::Lines(-1.0)),
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down if !shift => Some(KeyScroll::Pages(1.0)),
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up if !shift => Some(KeyScroll::Pages(-1.0)),
        gdk::Key::space if !pressing => Some(KeyScroll::Pages(if shift { -1.0 } else { 1.0 })),
        _ => None,
    }
}

/// Where a conversation is opened: at the top of the first message not read
/// yet, else of the newest, as in Meron. None when there are no messages.
pub fn opens_at(messages: &[serde_json::Value]) -> Option<String> {
    messages
        .iter()
        .find(|message| message["unread"] == true)
        .or(messages.last())
        .map(|message| crate::str_of(message, "id"))
}

/// The scroll position that has a message, `top` down the content, below the
/// `covered` part of a view `page` high, or as near as `upper` allows.
fn start_value(top: f64, covered: f64, upper: f64, page: f64) -> f64 {
    (top - covered).min(upper - page).max(0.0)
}

/// The message a conversation opened at.
struct Start {
    id: String,
    /// As drawn now.
    row: glib::WeakRef<gtk::Box>,
    /// The first one shows with the conversation's header above it.
    first: bool,
    /// When it was opened: its bodies take a while to get their height.
    since: Instant,
}

/// For how long after opening the conversation's end says nothing about what
/// was read, as in Meron: a long body may still be short.
const SETTLES: Duration = Duration::from_millis(1800);

/// Room left above the message a conversation opens at, under the controls
/// floating there: as much as the first one has.
const START_GAP: f64 = 14.0;

/// The message bodies of one conversation and the view they scroll in. It
/// opens at the top of a message and stays there as bodies load, or follows
/// its end once that was scrolled to, until the reader scrolls or opens a
/// long message, which then grows from where it sits; while an open
/// message runs past the bottom of the view, its "Show less" floats there,
/// so it is always at hand.
pub struct Bodies {
    /// Whether the view follows its end (a conversation) or not (a feed).
    stays_at_end: bool,
    pinned: Cell<bool>,
    /// Where the conversation opened: kept at the top of the view until the
    /// reader moves it.
    start: RefCell<Option<Start>>,
    /// The view's `upper` and page size when last looked at. A move with
    /// other ones comes from the layout, not from the reader.
    laid_out: Cell<(f64, f64)>,
    /// The view is being moved to `start`.
    placing: Cell<bool>,
    bodies: RefCell<Vec<glib::WeakRef<FoldBox>>>,
    scroll: glib::WeakRef<gtk::ScrolledWindow>,
    overlay: glib::WeakRef<gtk::Overlay>,
    floating: gtk::Button,
    /// The body the floating "Show less" folds.
    under: RefCell<glib::WeakRef<FoldBox>>,
    /// An update waits for the layout the change brings.
    updating: Cell<bool>,
    /// How much of the view's top floating controls cover.
    top_cover: Cell<i32>,
    /// What floats over the view's bottom, such as the quick reply.
    bottom_cover: RefCell<glib::WeakRef<gtk::Widget>>,
    /// Says where the link under the pointer goes, in the view's corner.
    pub address: gtk::Label,
    /// The search matches the reader folded its bodies over.
    dismissed: Dismissed,
}

impl Bodies {
    /// Whether the conversation is taller than its view, so the wheel moves
    /// it rather than a folded body inside it.
    fn scrolls(&self) -> bool {
        self.scroll.upgrade().is_some_and(|scroll| {
            let adjustment = scroll.vadjustment();
            adjustment.upper() - adjustment.page_size() > 1.0
        })
    }

    /// For the conversation `scroll` shows, kept at its end while
    /// `stays_at_end` (a feed, newest on top, is not); returns the view to put
    /// in its place: `scroll` with the floating "Show less" over it.
    pub fn new(scroll: &gtk::ScrolledWindow, stays_at_end: bool) -> (Rc<Self>, gtk::Overlay) {
        let floating = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("go-up-symbolic")
                    .label(t("common.showLess"))
                    .build(),
            )
            .visible(false)
            .build();
        floating.add_css_class("fold-button");
        floating.add_css_class("floating");
        let overlay = gtk::Overlay::builder().child(scroll).build();
        overlay.add_overlay(&floating);
        let address = crate::web_page::address();
        overlay.add_overlay(&address);
        let this = Rc::new(Self {
            stays_at_end,
            pinned: Cell::new(stays_at_end),
            start: RefCell::default(),
            laid_out: Cell::default(),
            placing: Cell::new(false),
            bodies: RefCell::default(),
            scroll: scroll.downgrade(),
            overlay: overlay.downgrade(),
            floating,
            under: RefCell::default(),
            updating: Cell::new(false),
            top_cover: Cell::new(0),
            bottom_cover: RefCell::default(),
            address,
            dismissed: Dismissed::default(),
        });

        let weak = Rc::downgrade(&this);
        this.floating.connect_clicked(move |_| {
            let under = weak
                .upgrade()
                .and_then(|this| this.under.borrow().upgrade());
            if let Some(body) = under {
                body.show_less();
            }
        });
        // At the right edge of the message it folds, rather than the
        // window's, which can be far off in a wide window.
        let weak = Rc::downgrade(&this);
        overlay.connect_get_child_position(move |overlay, widget| {
            let this = weak.upgrade()?;
            // The view's other floating controls are placed by their own
            // alignment.
            if widget != this.floating.upcast_ref::<gtk::Widget>() {
                return None;
            }
            let body = this.under.borrow().upgrade()?;
            let card = body.compute_bounds(overlay)?;
            let (_, width, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
            let (_, height, _, _) = widget.measure(gtk::Orientation::Vertical, width);
            let right = (card.x() + card.width()) as i32;
            Some(gdk::Rectangle::new(
                right - width,
                overlay.height() - this.bottom_covered() - height - 12,
                width,
                height,
            ))
        });
        let adjustment = scroll.vadjustment();
        let weak = Rc::downgrade(&this);
        // Kept at the end once laid out: set while the view is being laid
        // out, the new position would only show with the next layout.
        adjustment.connect_upper_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.update_after_layout();
            }
        });
        let weak = Rc::downgrade(&this);
        adjustment.connect_page_size_notify(move |adjustment| {
            let Some(this) = weak.upgrade() else { return };
            // A shorter view keeps showing the end, as a taller one does.
            if this.pinned.get() {
                adjustment.set_value(adjustment.upper() - adjustment.page_size());
            }
            this.update_after_layout();
        });
        let weak = Rc::downgrade(&this);
        adjustment.connect_value_changed(move |adjustment| {
            let Some(this) = weak.upgrade() else { return };
            let laid_out = (adjustment.upper(), adjustment.page_size());
            if this.start.borrow().is_some()
                && !this.placing.get()
                && this.laid_out.get() == laid_out
            {
                this.start.replace(None);
            }
            if this.start.borrow().is_none() {
                let end = adjustment.upper() - adjustment.page_size();
                this.pinned
                    .set(this.stays_at_end && adjustment.value() >= end - 2.0);
            }
            // Scrolling moves nothing in the content: no layout to wait for.
            this.update();
        });
        // With focus in the conversation, the arrow keys step through it and
        // Page Up/Down and Space page it, as in Meron. Caught before the
        // focused text, which would move its cursor and then hand focus on to
        // the next control: the reply box or the search.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&this);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let focus = this
                .scroll
                .upgrade()
                .and_then(|scroll| scroll.root()?.focus());
            match key_scroll(key, modifiers, focus.as_ref()) {
                Some(by) if this.scroll_by(by, focus.as_ref()) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        scroll.add_controller(keys);
        let weak = Rc::downgrade(&this);
        crate::hotkeys::pages(&overlay, move |pages| {
            if let Some(this) = weak.upgrade() {
                this.scroll_by(KeyScroll::Pages(pages), None);
            }
        });
        // Lives as long as the view, which holds it: the bodies and signals
        // above only point back to it.
        let held = RefCell::new(Some(this.clone()));
        overlay.connect_destroy(move |_| drop(held.take()));
        (this, overlay)
    }

    /// Moves the conversation by `by` from the keyboard, or a folded body in
    /// it when the conversation fits its view: the one with focus, else the
    /// first. False when there is nothing to move.
    fn scroll_by(&self, by: KeyScroll, focus: Option<&gtk::Widget>) -> bool {
        let Some(scroll) = self.scroll.upgrade() else {
            return false;
        };
        if self.scrolls() {
            let adjustment = scroll.vadjustment();
            let delta = match by {
                KeyScroll::Lines(lines) => lines * LINE_STEP,
                // The reply box floats over the bottom of the view.
                KeyScroll::Pages(pages) => {
                    pages
                        * (adjustment.page_size() - f64::from(self.bottom_covered())).max(0.0)
                        * PAGE_FRACTION
                }
            };
            adjustment.set_value(adjustment.value() + delta);
            return true;
        }
        let focused = focus
            .and_then(|widget| widget.ancestor(FoldBox::static_type()))
            .and_then(|widget| widget.downcast::<FoldBox>().ok());
        let first = || {
            self.bodies
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .find(FoldBox::scrolls_inside)
        };
        let Some(body) = focused.filter(FoldBox::scrolls_inside).or_else(first) else {
            return false;
        };
        let delta = match by {
            KeyScroll::Lines(lines) => lines * LINE_STEP,
            KeyScroll::Pages(pages) => pages * f64::from(body.height()) * PAGE_FRACTION,
        };
        body.scroll_inside(delta)
    }

    fn add(&self, body: &FoldBox) {
        let mut bodies = self.bodies.borrow_mut();
        bodies.retain(|body| body.upgrade().is_some());
        bodies.push(body.downgrade());
    }

    /// Floating controls cover `top` pixels of the view's top, and `bottom`
    /// floats over its end: a message opened under them shows from below
    /// them, and the floating "Show less" stays above `bottom`.
    pub fn set_covers(&self, top: i32, bottom: &impl IsA<gtk::Widget>) {
        self.top_cover.set(top);
        self.bottom_cover
            .replace(bottom.upcast_ref::<gtk::Widget>().downgrade());
        // It is said over what floats at the end too, which came later.
        if let Some(overlay) = self.overlay.upgrade() {
            self.address.insert_before(&overlay, gtk::Widget::NONE);
        }
    }

    /// How much of the view's bottom lies below the top of what floats over
    /// it: from there on, a "Show less" is hidden.
    fn bottom_covered(&self) -> i32 {
        let (Some(cover), Some(overlay)) =
            (self.bottom_cover.borrow().upgrade(), self.overlay.upgrade())
        else {
            return 0;
        };
        cover
            .compute_bounds(&overlay)
            .map_or(0, |bounds| (overlay.height() - bounds.y() as i32).max(0))
    }

    /// Scrolls so the stretch `y` to `y + height` of `widget` shows, clear of
    /// the controls floating over the view, unless it already does. In a body
    /// scrolling inside its bubble, that scrolls there first.
    pub fn show_at(&self, widget: &gtk::Widget, y: f64, height: f64) {
        let Some(scroll) = self.scroll.upgrade() else {
            return;
        };
        let Some(content) = scroll
            .child()
            .and_downcast::<gtk::Viewport>()
            .and_then(|viewport| viewport.child())
        else {
            return;
        };
        self.hold();
        let body = widget
            .ancestor(FoldBox::static_type())
            .and_downcast::<FoldBox>();
        // A quote just opened may have made the body long enough to be cut
        // off: known only now, so where things are is as of the next layout.
        if let Some(body) = body.as_ref().filter(|body| body.recut()) {
            let (body, shown) = (body.downgrade(), widget.downgrade());
            after_layout(widget, move || {
                if let (Some(body), Some(widget)) = (body.upgrade(), shown.upgrade())
                    && let Some(bodies) = body.bodies()
                {
                    bodies.show_at(&widget, y, height);
                }
            });
            return;
        }
        let Some(bounds) = widget.compute_bounds(&content) else {
            return;
        };
        let moved = body.map_or(0.0, |body| {
            widget.compute_bounds(&body).map_or(0.0, |bounds| {
                let top = f64::from(bounds.y()) + y + body.imp().offset.get();
                body.show_inside(top, top + height)
            })
        });
        let adjustment = scroll.vadjustment();
        let top = f64::from(bounds.y()) + y - moved;
        let covered_top = f64::from(self.top_cover.get());
        let view_top = adjustment.value() + covered_top;
        let view_bottom =
            adjustment.value() + adjustment.page_size() - f64::from(self.bottom_covered());
        if top < view_top || top + height > view_bottom {
            let room = view_bottom - view_top;
            let value = top - covered_top - (room - height) / 2.0;
            adjustment.set_value(value.clamp(0.0, adjustment.upper() - adjustment.page_size()));
        }
    }

    /// Opens the conversation at the top of message `id`, one of `rows`.
    pub fn start_at(self: &Rc<Self>, id: String, rows: &[(String, glib::WeakRef<gtk::Box>)]) {
        self.pinned.set(false);
        self.start.replace(Some(Start {
            id,
            row: glib::WeakRef::new(),
            first: false,
            since: Instant::now(),
        }));
        self.drawn(rows);
    }

    /// The messages were drawn anew, as `rows`: the one the conversation
    /// opened at is still kept in place, unless it is gone.
    pub fn drawn(self: &Rc<Self>, rows: &[(String, glib::WeakRef<gtk::Box>)]) {
        let start = self.start.take();
        if let Some(Start { id, since, .. }) = start {
            match rows.iter().position(|(of, _)| *of == id) {
                Some(at) => {
                    self.start.replace(Some(Start {
                        id,
                        row: rows[at].1.clone(),
                        first: at == 0,
                        since,
                    }));
                }
                None => self.pinned.set(self.stays_at_end && self.at_end()),
            }
        }
        self.update_after_layout();
    }

    /// Whether what arrives now is to be followed: the view shows the
    /// conversation's end, and has settled since it was opened.
    pub fn follows_end(&self) -> bool {
        let settled = match &*self.start.borrow() {
            Some(start) => start.since.elapsed() >= SETTLES,
            None => true,
        };
        settled && self.at_end()
    }

    /// Whether the view shows the conversation's end. Not before it is laid
    /// out: it has no size yet.
    fn at_end(&self) -> bool {
        self.scroll.upgrade().is_some_and(|scroll| {
            let adjustment = scroll.vadjustment();
            adjustment.page_size() > 0.0
                && adjustment.value() >= adjustment.upper() - adjustment.page_size() - 2.0
        })
    }

    /// Moves the view to the message the conversation opened at, if it is
    /// still kept there.
    fn place_start(&self, scroll: &gtk::ScrolledWindow) {
        let (row, first) = match &*self.start.borrow() {
            Some(start) => (start.row.upgrade(), start.first),
            None => return,
        };
        let adjustment = scroll.vadjustment();
        self.laid_out
            .set((adjustment.upper(), adjustment.page_size()));
        // Closed to a line, it is where its line is.
        let shown = row.and_then(|row| match row.is_visible() {
            true => Some(row.upcast::<gtk::Widget>()),
            false => row.parent(),
        });
        let top = shown.and_then(|shown| {
            let content = scroll
                .child()
                .and_downcast::<gtk::Viewport>()
                .and_then(|viewport| viewport.child())?;
            shown.compute_bounds(&content)
        });
        if let Some(bounds) = top {
            let top = if first { 0.0 } else { f64::from(bounds.y()) };
            self.placing.set(true);
            adjustment.set_value(start_value(
                top,
                f64::from(self.top_cover.get()) + START_GAP,
                adjustment.upper(),
                adjustment.page_size(),
            ));
            self.placing.set(false);
        }
    }

    /// The first of `rows` on screen, and how far down the view it is, unless
    /// the view keeps to its end or to where it opened: for `keep_place`,
    /// once drawn anew.
    pub fn place(&self, rows: &[(String, glib::WeakRef<gtk::Box>)]) -> Option<(String, f32)> {
        if self.start.borrow().is_some() {
            return None;
        }
        let scroll = self.scroll.upgrade().filter(|_| !self.pinned.get())?;
        let covered = self.top_cover.get() as f32;
        rows.iter().find_map(|(id, row)| {
            let row = row.upgrade().filter(|row| row.is_mapped())?;
            let bounds = row.compute_bounds(&scroll)?;
            (bounds.y() + bounds.height() > covered).then(|| (id.clone(), bounds.y()))
        })
    }

    /// Scrolls so `row` is as far down the view as it was, `y`, once laid
    /// out: what came before it moves nothing on screen.
    pub fn keep_place(&self, row: &gtk::Box, y: f32) {
        let (scroll, row) = (self.scroll.clone(), row.downgrade());
        let Some(shown) = scroll.upgrade() else {
            return;
        };
        after_layout(&shown, move || {
            if let (Some(scroll), Some(row)) = (scroll.upgrade(), row.upgrade())
                && let Some(bounds) = row.compute_bounds(&scroll)
            {
                let adjustment = scroll.vadjustment();
                adjustment.set_value(adjustment.value() + f64::from(bounds.y() - y));
            }
        });
    }

    /// Goes to the conversation's end and stays there, as what was just sent
    /// is added to it.
    pub fn go_to_end(self: &Rc<Self>) {
        self.start.replace(None);
        self.pinned.set(self.stays_at_end);
        self.update_after_layout();
    }

    /// Whether `row` can be read to its end as the view stands: clear of what
    /// floats over the bottom, or scrolled past.
    pub fn shows_end_of(&self, row: &gtk::Box) -> bool {
        let Some(scroll) = self.scroll.upgrade().filter(|_| row.is_mapped()) else {
            return false;
        };
        row.compute_bounds(&scroll).is_some_and(|bounds| {
            let bottom = scroll.height() - self.bottom_covered();
            bounds.y() + bounds.height() <= bottom as f32 + 2.0
        })
    }

    /// Keeps the conversation where it is, rather than at its end or where it
    /// opened.
    pub fn hold(&self) {
        self.start.replace(None);
        self.pinned.set(false);
    }

    /// Scrolls so the top of `widget`, with the bubble's head above it,
    /// shows, when it is above the view.
    fn reveal(&self, widget: &gtk::Widget) {
        let Some(scroll) = self.scroll.upgrade() else {
            return;
        };
        // Where it is in the view, which shows the conversation scrolled.
        let Some(bounds) = widget.compute_bounds(&scroll) else {
            return;
        };
        let top = f64::from(bounds.y() as i32 - self.top_cover.get()) - 48.0;
        if top < 0.0 {
            let adjustment = scroll.vadjustment();
            adjustment.set_value((adjustment.value() + top).max(0.0));
        }
    }

    /// Updates once the view is laid out for what changed: where things are
    /// on screen is known only then.
    fn update_after_layout(self: &Rc<Self>) {
        let Some(scroll) = self.scroll.upgrade() else {
            return;
        };
        if self.updating.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        after_layout(&scroll, move || {
            if let Some(this) = weak.upgrade() {
                this.updating.set(false);
                if let Some(scroll) = this.scroll.upgrade() {
                    this.place_start(&scroll);
                }
                if this.pinned.get()
                    && let Some(scroll) = this.scroll.upgrade()
                {
                    let adjustment = scroll.vadjustment();
                    adjustment.set_value(adjustment.upper() - adjustment.page_size());
                }
                this.update();
            }
        });
    }

    /// Floats the "Show less" of the open message running past the bottom of
    /// the view, if one does.
    fn update(&self) {
        let Some(scroll) = self.scroll.upgrade() else {
            return;
        };
        // In the content, which scrolling doesn't move: the view shows it
        // from the adjustment's value on.
        let Some(content) = scroll
            .child()
            .and_downcast::<gtk::Viewport>()
            .and_then(|viewport| viewport.child())
        else {
            return;
        };
        let adjustment = scroll.vadjustment();
        let bottom = adjustment.value() + adjustment.page_size() - f64::from(self.bottom_covered());
        let bodies: Vec<FoldBox> = self
            .bodies
            .borrow()
            .iter()
            .filter_map(|body| body.upgrade())
            .collect();
        bodies.iter().for_each(FoldBox::follow_bar);
        let under = bodies.into_iter().find(|body| {
            let Some(less) = body.showing_less() else {
                return false;
            };
            let top = body
                .compute_bounds(&content)
                .map(|bounds| f64::from(bounds.y()));
            let end = less
                .compute_bounds(&content)
                .map(|bounds| f64::from(bounds.y() + bounds.height()));
            matches!((top, end), (Some(top), Some(end)) if top < bottom - 48.0 && end > bottom)
        });
        self.floating.set_visible(under.is_some());
        // Moved along with its message.
        if under.is_some()
            && let Some(overlay) = self.overlay.upgrade()
        {
            overlay.queue_allocate();
        }
        self.under
            .replace(under.map(|body| body.downgrade()).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent_reply(body: &str, sent_at: i64) -> String {
        let id = stand_in();
        await_copy(&id, body, sent_at);
        id
    }
    use serde_json::Value;

    #[test]
    fn a_sent_replys_copy_keeps_what_was_opened_in_its_stand_in() {
        let local = sent_reply("Thanks, see you then.", 1_000_000);
        Fold::new(&local).more();
        // An older message saying the same is another one.
        adopt_sent_copy("server-0", true, "Thanks, see you then.", 900_000);
        assert!(!Fold::new("server-0").is_open());
        adopt_sent_copy(
            "server-1",
            true,
            "Thanks, see you then.\n\n-- \nMe",
            999_990,
        );
        assert!(Fold::new("server-1").is_open());
        // Taken once: another copy saying the same is another message.
        adopt_sent_copy("server-2", true, "Thanks, see you then.", 1_000_000);
        assert!(!Fold::new("server-2").is_open());
    }

    #[test]
    fn a_stand_in_shown_is_no_copy_of_itself() {
        let local = sent_reply("On my way.", 1_000_000);
        // The stand-in's own bubble goes through here first.
        adopt_sent_copy(&local, true, "On my way.", 1_000_000);
        Fold::new(&local).more();
        adopt_sent_copy("server-3", true, "On my way.", 1_000_000);
        assert!(Fold::new("server-3").is_open());
    }

    #[test]
    fn stand_ins_never_share_an_id() {
        let first = sent_reply("One.", 1_000_000);
        adopt_sent_copy("server-4", true, "One.", 1_000_000);
        assert_ne!(sent_reply("Two.", 1_000_000), first);
    }

    #[test]
    fn a_copy_must_say_the_whole_first_line_in_any_line_ends() {
        let local = sent_reply("Ok\nsee you", 1_000_000);
        Fold::new(&local).more();
        adopt_sent_copy("server-5", true, "Ok\nsee you then", 1_000_000);
        assert!(!Fold::new("server-5").is_open());
        adopt_sent_copy(
            "server-6",
            true,
            "Ok \r\nsee you\r\n\r\n> quoted",
            1_000_000,
        );
        assert!(Fold::new("server-6").is_open());
    }

    #[test]
    fn opens_at_the_first_unread_message_or_the_newest() {
        let message = |id: &str, unread: bool| serde_json::json!({ "id": id, "unread": unread });
        let read = [message("a", false), message("b", false)];
        assert_eq!(opens_at(&read).as_deref(), Some("b"));
        let unread = [message("a", false), message("b", true), message("c", true)];
        assert_eq!(opens_at(&unread).as_deref(), Some("b"));
        assert_eq!(opens_at(&[]), None);
    }

    #[test]
    fn starts_at_a_messages_top_within_the_content() {
        // A long last message shows from its top, clear of the toolbar.
        assert_eq!(start_value(500.0, 72.0, 3000.0, 600.0), 428.0);
        // A short one sits at the end.
        assert_eq!(start_value(900.0, 72.0, 1000.0, 600.0), 400.0);
        // The first, whose top is the content's, or one that fits, at the
        // start.
        assert_eq!(start_value(0.0, 72.0, 3000.0, 600.0), 0.0);
        assert_eq!(start_value(300.0, 72.0, 600.0, 600.0), 0.0);
    }

    #[test]
    fn leaves_a_body_that_fits_whole() {
        assert_eq!(folded_line_count(FOLD_HEIGHT, 20), 0);
        assert_eq!(folded_line_count(100, 20), 0);
    }

    // Folding away a line or two would save less room than the button takes.
    #[test]
    fn leaves_a_body_just_over_the_fold_whole() {
        assert_eq!(folded_line_count(FOLD_HEIGHT + 2 * 20, 20), 0);
        assert_eq!(folded_line_count(FOLD_HEIGHT + 2 * 20 + 1, 20), 3);
    }

    // As in Meron: arrows step, Page Up/Down and Space page, Shift+Space
    // pages back; a modifier leaves the key to its shortcut.
    #[test]
    fn keys_step_and_page_a_conversation() {
        let none = gdk::ModifierType::empty();
        let shift = gdk::ModifierType::SHIFT_MASK;
        assert_eq!(
            key_scroll(gdk::Key::Down, none, None),
            Some(KeyScroll::Lines(1.0))
        );
        assert_eq!(
            key_scroll(gdk::Key::Up, none, None),
            Some(KeyScroll::Lines(-1.0))
        );
        assert_eq!(
            key_scroll(gdk::Key::Page_Down, none, None),
            Some(KeyScroll::Pages(1.0))
        );
        assert_eq!(
            key_scroll(gdk::Key::space, none, None),
            Some(KeyScroll::Pages(1.0))
        );
        assert_eq!(
            key_scroll(gdk::Key::space, shift, None),
            Some(KeyScroll::Pages(-1.0))
        );
        assert_eq!(
            key_scroll(gdk::Key::Down, gdk::ModifierType::CONTROL_MASK, None),
            None
        );
        assert_eq!(key_scroll(gdk::Key::a, none, None), None);
    }

    // In a conversation that fits its view, a folded body scrolls inside
    // itself, from its top to where its end shows, and no further.
    #[test]
    fn scrolls_a_folded_body_between_its_ends() {
        assert_eq!(scrolled_offset(0.0, 50.0, 1000, FOLD_HEIGHT), 50.0);
        assert_eq!(scrolled_offset(10.0, -50.0, 1000, FOLD_HEIGHT), 0.0);
        assert_eq!(
            scrolled_offset(600.0, 100.0, 1000, FOLD_HEIGHT),
            f64::from(1000 - FOLD_HEIGHT)
        );
        assert_eq!(scrolled_offset(0.0, 50.0, 100, FOLD_HEIGHT), 0.0);
    }

    // A search match or focused link in a body scrolling inside its bubble.
    #[test]
    fn scrolls_a_capped_body_to_what_it_must_show() {
        let showing = |offset, top, bottom| offset_showing(offset, top, bottom, 1000, FOLD_HEIGHT);
        // Already in view, it stays.
        assert_eq!(showing(0.0, 100.0, 120.0), 0.0);
        assert_eq!(showing(300.0, 640.0, 660.0), 300.0);
        // Below or above, it comes to the middle, or as near as it can.
        assert_eq!(showing(0.0, 500.0, 520.0), 330.0);
        assert_eq!(showing(640.0, 500.0, 520.0), 330.0);
        assert_eq!(showing(0.0, 980.0, 1000.0), 640.0);
        assert_eq!(showing(300.0, 10.0, 30.0), 0.0);
        // Taller than the body, it shows from its top.
        assert_eq!(showing(0.0, 400.0, 900.0), 400.0);
    }

    #[test]
    fn opening_a_part_opens_only_a_folded_body() {
        set_long(Long::Folds);
        let bubble = Fold::new("part");
        tab_opens_part("part");
        assert_eq!(bubble.shows(true, None), Shows::Folded);
        bubble.open_part();
        assert_eq!(bubble.shows(true, None), Shows::Open);

        set_long(Long::Scrolls);
        let bubble = Fold::new("part-scrolls");
        bubble.open_part();
        assert_eq!(bubble.shows(true, None), Shows::Capped);

        set_long(Long::Whole);
        let bubble = Fold::new("part-whole");
        bubble.header(true, None);
        tab_opens_part("part-whole");
        assert_eq!(bubble.shows(true, None), Shows::Folded);
        bubble.open_part();
        assert_eq!(bubble.shows(true, None), Shows::Whole);
        set_long(Long::Folds);
    }

    // As in Meron: a body opened while folding is still capped once long
    // messages scroll inside, and the other way around.
    #[test]
    fn folding_and_scrolling_inside_keep_apart_what_was_opened() {
        let bubble = Fold::new("switch");
        set_long(Long::Folds);
        bubble.more();
        set_long(Long::Scrolls);
        assert_eq!(bubble.shows(true, None), Shows::Capped);
        bubble.header(true, None);
        assert_eq!(bubble.shows(true, None), Shows::Whole);
        set_long(Long::Folds);
        bubble.less(None);
        assert_eq!(bubble.shows(true, None), Shows::Folded);
        set_long(Long::Scrolls);
        assert_eq!(bubble.shows(true, None), Shows::Whole);
        bubble.header(true, None);
        assert_eq!(bubble.shows(true, None), Shows::Capped);
        set_long(Long::Folds);
    }

    fn tab_opens_part(id: &str) {
        let tab = Fold::new(id);
        tab.set_whole();
        tab.open_part();
    }

    /// Meron's spec/long-message-fold.json, from the checkout this is built
    /// against.
    fn spec() -> Value {
        let path = concat!(env!("MERON_DIR"), "/spec/long-message-fold.json");
        let text = std::fs::read_to_string(path).unwrap_or_else(|err| {
            panic!("{path}: {err}; build against a Meron commit that has it (see meron.rev)")
        });
        serde_json::from_str(&text).expect("spec/long-message-fold.json is JSON")
    }

    fn applies(item: &Value) -> bool {
        item["frontends"]
            .as_array()
            .is_none_or(|names| names.iter().any(|name| name == "gnome"))
    }

    /// Replays each scenario the way a bubble drives its fold: the quote's
    /// state in the fold, a sent reply's copy through record_sent_copy, the
    /// message's own tab as a fold shown whole, and what the conversation
    /// does as [`FoldBox`] does it.
    #[test]
    fn folds_follow_merons_spec() {
        let spec = spec();
        let scenarios = spec["scenarios"].as_array().expect("scenarios");
        assert!(!scenarios.is_empty());
        for (index, scenario) in scenarios.iter().enumerate().filter(|(_, it)| applies(it)) {
            let name = scenario["name"].as_str().unwrap_or_default();
            set_long(match scenario["longMessages"].as_str() {
                None | Some("fold") => Long::Folds,
                Some("scroll") => Long::Scrolls,
                Some("full") => Long::Whole,
                Some(other) => panic!("{name}: unknown longMessages {other}"),
            });
            let conversation_scrolls = scenario["conversation"] != "fits";
            let mail = &scenario["mail"];
            let answer_long = mail["answer"] == "long";
            let quote_long = mail["quote"] == "long";
            let mut id = format!("spec-{index}");
            // One conversation's, kept while it is shown.
            let dismissed = Dismissed::default();
            let bubble = |id: &str| Fold::sharing(id, dismissed.clone());
            let mut fold = bubble(&id);
            if mail["quoteOpen"] == true {
                remember(&QUOTE_OPEN, &fold.key, true);
            }
            let mut search: Option<String> = None;
            let long_now = |fold: &Fold| answer_long || (quote_long && fold.quote_is_open());
            let check = |fold: &Fold,
                         search: &Option<String>,
                         moved: Option<Moved>,
                         want: &Value,
                         at: &str| {
                let long = long_now(fold);
                let shows = fold.shows(long, search.as_deref());
                if let Some(body) = want["body"].as_str() {
                    let have = match shows {
                        Shows::Folded => "folded",
                        Shows::Open => "open",
                        Shows::Capped => "capped",
                        Shows::Whole => "whole",
                    };
                    assert_eq!(have, body, "{name}, {at}: body");
                }
                if let Some(quote) = want["quote"].as_str() {
                    let have = if fold.quote_is_open() {
                        "open"
                    } else {
                        "closed"
                    };
                    assert_eq!(have, quote, "{name}, {at}: quote");
                }
                if let Some(scrolls) = want["scrolls"].as_str() {
                    let have = if scrolls_inside(shows, long, conversation_scrolls) {
                        "bubble"
                    } else {
                        "conversation"
                    };
                    assert_eq!(have, scrolls, "{name}, {at}: scrolls");
                }
                if let Some(place) = want["place"].as_str() {
                    let have = match moved {
                        Some(Moved::Kept) => "kept",
                        Some(Moved::Revealed { .. }) => "revealed",
                        None => "unmoved",
                    };
                    assert_eq!(have, place, "{name}, {at}: place");
                }
            };
            check(&fold, &search, None, &scenario["start"], "start");
            let steps = scenario["steps"].as_array().expect("steps");
            for (number, step) in steps.iter().filter(|step| applies(step)).enumerate() {
                let action = step["do"].as_str().expect("do");
                let mut moved = None;
                match action {
                    "more" => {
                        fold.more();
                        moved = Some(Moved::Kept);
                    }
                    "less" => {
                        let quote_closed = fold.less(search.as_deref());
                        moved = Some(Moved::Revealed { quote_closed });
                    }
                    "quote" => {
                        if fold.quote_is_open() {
                            fold.close_quote();
                        } else {
                            fold.open_quote();
                        }
                    }
                    "header" => moved = fold.header(long_now(&fold), search.as_deref()),
                    "search" => {
                        let at = step["match"].as_u64().unwrap_or(0).to_string();
                        fold.search(Some(&at));
                        search = Some(at);
                    }
                    "searchAway" | "searchEnd" => {
                        fold.search(None);
                        search = None;
                    }
                    "sentCopy" => {
                        let copy = format!("{id}-copy");
                        record_sent_copy(&copy, &id);
                        id = copy;
                        fold = Fold::new(&id);
                    }
                    "focusBelow" | "focusAbove" => {
                        let line = f64::from(FOLD_HEIGHT) / 10.0;
                        let bottom = if action == "focusBelow" {
                            f64::from(FOLD_HEIGHT) + line
                        } else {
                            f64::from(FOLD_HEIGHT) - line
                        };
                        fold.focused_at(bottom, long_now(&fold));
                    }
                    "scrollAway" | "bubble" => fold = bubble(&id),
                    "ownTab" => {
                        fold = Fold::new(&id);
                        fold.set_whole();
                    }
                    other => panic!("unknown step {other}"),
                }
                check(
                    &fold,
                    &search,
                    moved,
                    step,
                    &format!("step {number} ({action})"),
                );
            }
        }
        set_long(Long::Folds);
    }
}
