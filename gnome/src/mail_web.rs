//! HTML mail in a web view: following its links, serving its pictures, fitting the
//! page to its room, and folding what it quotes.

use super::Window;
use super::i18n::t;
use crate::core::Core;
use crate::fold::FoldBox;
use crate::side::Side;
use crate::{fold, thread_search};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use webkit::prelude::*;

/// Where a mail's HTML is loaded from, so the `/media/<key>` addresses the
/// core gives its inline images point at the `meron-media` scheme, which
/// serves the attachment files.
pub const MAIL_BASE: &str = "meron-media://mail/";

/// The least an HTML body of only text is wide, as in Meron.
const LEAST_WIDTH: i32 = 232;

/// The view is as tall as its page, so the page has no scrollbar of its own
/// beside its text, as in Meron: what it measures short is only a margin.
/// Long lines in a `<details>` stay within it: its bubble would grow wide as
/// it is opened (see make_room).
const WHOLE_PAGE_CSS: &str = "
html:not(.meron-tall) { overflow-y: hidden !important; }
html:not(.meron-tall) body { height: auto !important; max-height: none !important; }
details { overflow-wrap: anywhere; }
details pre { overflow-x: auto !important; max-width: 100% !important; box-sizing: border-box; }
";

/// Tells of a page's width as it changes, and with it how tall its text is:
/// the page may load before it has a place, and its pane may be resized.
const WIDTH_SCRIPT: &str = r#"(() => {
  let width = document.documentElement.clientWidth;
  window.addEventListener('resize', () => {
    const now = document.documentElement.clientWidth;
    if (now === width) return;
    width = now;
    window.webkit.messageHandlers.meronWidth.postMessage(true);
  });
})()"#;

/// Shrinks the parts of a mail too wide for its page until they fit, now and
/// as the page's width changes, as Meron does: the outermost part that sticks
/// out, so what already fits keeps its size.
const FIT_WIDE_SCRIPT: &str = r#"(() => {
  const fitted = new Map();
  const blocks = new Set(['block', 'table', 'flow-root', 'flex', 'grid']);
  const find = (parent, limit) => {
    // A flex or grid item is sized by what it is in: look inside it instead.
    const placed = /\b(?:flex|grid)\b/.test(getComputedStyle(parent).display);
    for (const child of parent.children) {
      if (fitted.has(child)) continue;
      const box = child.getBoundingClientRect();
      const sticksOut = box.right > limit + 1;
      if (!sticksOut && child.scrollWidth <= child.clientWidth + 1) continue;
      const style = getComputedStyle(child);
      if (!sticksOut && style.overflowX !== 'visible') continue;
      if (sticksOut && !placed && blocks.has(style.display) && style.float === 'none'
          && (style.position === 'static' || style.position === 'relative')) {
        const side = (name) => Math.max(0, parseFloat(style[name]) || 0);
        fitted.set(child, Math.max(child.scrollWidth, child.offsetWidth)
          + side('marginLeft') + side('marginRight'));
      } else {
        find(child, limit);
      }
    }
  };
  const fit = () => {
    const page = document.documentElement.clientWidth;
    if (!document.body || !page) return;
    find(document.body, page);
    for (const [part, natural] of fitted) {
      const parent = part.parentElement;
      if (!parent) continue;
      const style = getComputedStyle(parent);
      const room = Math.min(parent.clientWidth, page - parent.getBoundingClientRect().left)
        - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0);
      if (!(room > 0 && natural > 0)) continue;
      if (room < natural) part.style.setProperty('zoom', String(room / natural));
      else part.style.removeProperty('zoom');
    }
  };
  fit();
  window.addEventListener('load', fit);
  window.addEventListener('resize', fit);
  document.addEventListener('toggle', fit, true);
})()"#;

/// How wide a page of only text would be with each paragraph on one line, as
/// in Meron; none for one with parts laid out by the width they are given, or
/// shrunk to it (FIT_WIDE_SCRIPT).
const TEXT_WIDTH_SCRIPT: &str = r#"(() => {
  const body = document.body;
  if (!body || document.querySelector(
    'table, img, video, iframe, svg, pre, [width], [style*="width"]')) return 0;
  // One in a closed quote has no say.
  for (const part of document.querySelectorAll('[style*="zoom"]')) {
    if (part.getClientRects().length > 0) return 0;
  }
  const page = document.documentElement;
  const kept = [];
  const set = (part, name, value) => {
    kept.push([part, name, part.style.getPropertyValue(name), part.style.getPropertyPriority(name)]);
    part.style.setProperty(name, value, 'important');
  };
  // What is around the text. The body is wider than its page both times, so
  // what centers it adds nothing.
  const around = () => {
    const look = getComputedStyle(body);
    return ['marginLeft', 'marginRight', 'paddingLeft', 'paddingRight']
      .reduce((sum, name) => sum + (parseFloat(look[name]) || 0), 0);
  };
  set(body, 'max-width', 'none');
  set(page, 'width', '1000px');
  set(body, 'width', '4000px');
  const wide = around();
  set(page, 'width', '0');
  set(body, 'width', 'max-content');
  const fixed = around();
  const look = getComputedStyle(body);
  const text = body.getBoundingClientRect().width
    + (parseFloat(look.marginLeft) || 0) + (parseFloat(look.marginRight) || 0);
  for (const [part, name, value, priority] of kept.reverse()) {
    if (value) part.style.setProperty(name, value, priority);
    else part.style.removeProperty(name);
  }
  // Room given as a share of the page grows with it.
  const share = Math.min(0.8, Math.max(0, (wide - fixed) / 1000));
  return Math.ceil(text / (1 - share));
})()"#;

/// How far down what a page shows reaches. What a closed `<details>` holds is
/// not shown, but WebKit tells its place as if it were.
pub const PAGE_HEIGHT_SCRIPT: &str = r#"(() => {
  const body = document.body;
  if (!body) return document.documentElement.scrollHeight;
  const text = document.createRange();
  // A part may stick out below the one it is in, as a floated picture does,
  // unless that one cuts it off.
  const lowest = (parent) => {
    const closed = parent.localName === 'details' && !parent.open;
    const summary = closed && parent.querySelector(':scope > summary');
    let low = -Infinity;
    for (const part of closed ? (summary ? [summary] : []) : parent.childNodes) {
      if (part.nodeType === Node.TEXT_NODE) {
        text.selectNodeContents(part);
        const box = text.getBoundingClientRect();
        if (box.height > 0) low = Math.max(low, box.bottom);
        continue;
      }
      if (part.nodeType !== Node.ELEMENT_NODE) continue;
      const look = getComputedStyle(part);
      if (look.display === 'none' || look.position === 'fixed') continue;
      const box = part.getBoundingClientRect();
      if (box.height > 0) low = Math.max(low, box.bottom);
      if (look.overflowY === 'visible') low = Math.max(low, lowest(part));
    }
    return low;
  };
  const style = getComputedStyle(body);
  const end = Math.max(lowest(body), body.getBoundingClientRect().top)
    + (parseFloat(style.paddingBottom) || 0) + (parseFloat(style.marginBottom) || 0);
  return Math.ceil(end + window.scrollY);
})()"#;

/// Tells when a `<details>` opens or closes, and the page is as tall as what
/// it shows then; and whether the reader did that, not the mail as it loads or
/// the search.
const TOGGLE_SCRIPT: &str = r#"(() => {
  let clicked = null;
  document.addEventListener('click', (event) => {
    const part = event.target;
    const summary = part.closest && part.closest('summary');
    // One without a summary has WebKit's own, a click on which is on itself.
    clicked = summary ? summary.parentElement : part.localName === 'details' ? part : null;
  }, true);
  document.addEventListener('toggle', (event) => {
    const part = event.target;
    const how = part !== clicked ? '' : part.open ? 'opened' : 'closed';
    if (part === clicked) clicked = null;
    window.webkit.messageHandlers.meronToggle.postMessage(how);
  }, true);
})()"#;

/// Light mail turned dark, its pictures turned back to their own colors.
const DARK_BODY_CSS: &str = "
html:not(.meron-dark) { background: #fff; filter: invert(0.88) hue-rotate(180deg); }
html:not(.meron-dark) :is(img, video, picture, svg) { filter: invert(1) hue-rotate(180deg); }
";

/// Leaves a mail as it is where most of it is on a dark ground of its own.
const DARK_ALREADY_SCRIPT: &str = r#"(() => {
  const body = document.body;
  if (!body) return;
  const page = body.getBoundingClientRect();
  const size = page.width * page.height;
  let ground = null;
  const look = (part, depth) => {
    const [r, g, b, a = 1] = (getComputedStyle(part).backgroundColor.match(/[\d.]+/g) || [])
      .map(Number);
    if (a > 0.5) ground = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if (depth > 20) return;
    for (const child of part.children) {
      const box = child.getBoundingClientRect();
      if (box.width * box.height > size * 0.7) return look(child, depth + 1);
    }
  };
  look(body, 0);
  if (ground !== null && ground < 80) document.documentElement.classList.add('meron-dark');
})()"#;

const QUOTE_FOLD_CSS: &str = "
.meron-quote-folded [data-meron-quote] { display: none !important; }
.meron-quote-toggle {
  display: block; margin: 6px 0; padding: 0; width: 28px; height: 14px;
  border-radius: 999px; border: 1px solid rgba(127, 127, 127, 0.5);
  background: rgba(127, 127, 127, 0.12); color: inherit; cursor: pointer;
  font: bold 10px/12px sans-serif;
}
.meron-quote-toggle::before { content: '\\2022\\2022\\2022'; letter-spacing: 1px; }
";

// The dots are drawn by the style sheet, so the page's text has none.
const QUOTE_FOLD_SCRIPT: &str = "
(function () {
  var root = document.documentElement;
  var first = document.querySelector('[data-meron-quote]');
  if (first && first.parentNode) {
    var toggle = document.createElement('button');
    toggle.type = 'button';
    toggle.className = 'meron-quote-toggle';
    first.parentNode.insertBefore(toggle, first);
    var apply = function (open) {
      root.classList.toggle('meron-quote-folded', !open);
      toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
      toggle.title = open ? HIDE_QUOTED : SHOW_QUOTED;
    };
    toggle.addEventListener('click', function (event) {
      event.preventDefault();
      var open = root.classList.contains('meron-quote-folded');
      apply(open);
      window.webkit.messageHandlers.meronQuote.postMessage(open);
    });
    window.meronCloseQuote = function () { apply(false); };
    apply(OPEN);
  }
  document.addEventListener('focusin', function (event) {
    var target = event.target;
    if (target && target.getBoundingClientRect) {
      window.webkit.messageHandlers.meronFocus.postMessage(target.getBoundingClientRect().bottom + window.scrollY);
    }
  });
})();
";

impl Window {
    /// A message's original formatting, as the core cleaned it: no scripts,
    /// and remote images only where the account allows them. `whole` is what
    /// it loads again should it have to.
    pub(super) fn mail_html_view(
        self: &Rc<Self>,
        whole: Rc<RefCell<String>>,
        account: &str,
        fold: &FoldBox,
    ) -> webkit::WebView {
        serve_media(&self.core);
        let web = webkit::WebView::builder()
            .network_session(&self.mail_session(account))
            .build();
        // The text of a mail that doesn't style its own reads like a plain one's
        // (body_label in reader.rs).
        let (usual, size) = crate::prefs::interface_font();
        let font = match crate::prefs::message_font() {
            chosen if chosen.is_empty() => format!("{usual}, sans-serif"),
            chosen => chosen,
        };
        if let Some(settings) = WebViewExt::settings(&web) {
            // The mail's own scripts never run; only the measuring and the
            // quote toggle below do.
            settings.set_enable_javascript_markup(false);
            // What a table goes back to, in a mail without a doctype.
            settings.set_default_font_size(size.round() as u32);
        }
        web.set_hexpand(true);
        web.set_size_request(-1, 120);
        web.set_zoom_level(self.prefs.message_scale());
        if let Some(content) = web.user_content_manager() {
            // The reader's own style: what the mail sets goes before it.
            content.add_style_sheet(&webkit::UserStyleSheet::new(
                &format!(
                    "html {{ font-size: {size}px; line-height: {}; }}
                    html, body {{ font-family: {}; }}",
                    crate::prefs::MESSAGE_LEADING,
                    crate::prefs::css_families(&font),
                ),
                webkit::UserContentInjectedFrames::TopFrame,
                webkit::UserStyleLevel::User,
                &[],
                &[],
            ));
            content.add_style_sheet(&webkit::UserStyleSheet::new(
                WHOLE_PAGE_CSS,
                webkit::UserContentInjectedFrames::TopFrame,
                webkit::UserStyleLevel::User,
                &[],
                &[],
            ));
            if self.prefs.fits_wide() {
                run_in_page(&content, FIT_WIDE_SCRIPT);
            }
            // After what fits its parts: measured as they are then.
            run_in_page(&content, WIDTH_SCRIPT);
            content.register_script_message_handler("meronWidth", None);
            let page = web.downgrade();
            content.connect_script_message_received(Some("meronWidth"), move |_, _| {
                if let Some(page) = page.upgrade() {
                    fit_page_height(&page);
                }
            });
            run_in_page(&content, TOGGLE_SCRIPT);
            content.register_script_message_handler("meronToggle", None);
            let (weak, page) = (fold.downgrade(), web.downgrade());
            content.connect_script_message_received(Some("meronToggle"), move |_, value| {
                if let Some(fold) = weak.upgrade() {
                    match value.to_str().as_str() {
                        "opened" => fold.part_opened(),
                        "closed" => fold.hold(),
                        _ => {}
                    }
                }
                if let Some(page) = page.upgrade() {
                    fit_page(&page);
                }
            });
        }
        if self.prefs.dark_bodies()
            && adw::StyleManager::default().is_dark()
            && let Some(content) = web.user_content_manager()
        {
            content.add_style_sheet(&webkit::UserStyleSheet::new(
                DARK_BODY_CSS,
                webkit::UserContentInjectedFrames::TopFrame,
                webkit::UserStyleLevel::User,
                &[],
                &[],
            ));
            run_in_page(&content, DARK_ALREADY_SCRIPT);
        }
        // A click (on a link, or the quote's toggle) leaves keyboard focus
        // where it is: focused, the view would scroll the conversation to the
        // top of a message taller than it.
        web.set_focus_on_click(false);
        if let Some(content) = web.user_content_manager() {
            fold_quote_in_page(&content, &web, fold);
            thread_search::searchable(&content);
        }
        self.enlarge_pictures(&web);
        // feature: mail.copy-image
        // WebKit's own menu copies and saves an image. What would open here,
        // where there is nowhere to open it, goes.
        web.connect_context_menu(|_, menu, _| {
            use webkit::ContextMenuAction as Action;
            for item in menu.items() {
                if matches!(
                    item.stock_action(),
                    Action::OpenImageInNewWindow
                        | Action::CopyImageUrlToClipboard
                        | Action::OpenLinkInNewWindow
                        | Action::OpenFrameInNewWindow
                        | Action::DownloadLinkToDisk
                        | Action::GoBack
                        | Action::GoForward
                        | Action::Stop
                        | Action::Reload
                ) {
                    menu.remove(&item);
                }
            }
            // The message's own menu may take its place.
            false
        });
        web.load_html(&whole.borrow(), Some(MAIL_BASE));
        follow_links_within(&web);
        crate::open_links_outside(&web);
        // Its process can end by itself, and leaves a still picture. Not for
        // ever, where the mail is what ends it.
        let again = Cell::new(2);
        web.connect_web_process_terminated(move |web, why| {
            eprintln!("meron-gnome: the process showing a mail ended: {why:?}");
            if again.get() > 0 {
                again.set(again.get() - 1);
                web.load_html(&whole.borrow(), Some(MAIL_BASE));
            }
        });
        // A web view doesn't grow with its page, so it takes the page's height
        // once loaded.
        web.connect_load_changed(|web, event| {
            if event == webkit::LoadEvent::Finished {
                fit_page(web);
            }
        });
        // On another screen it may be another height at most.
        web.connect_scale_factor_notify(fit_page_height);
        fold.set_wanted(None);
        let closing = web.downgrade();
        fold.set_content(&web, move || {
            if let Some(web) = closing.upgrade() {
                web.evaluate_javascript(
                    "window.meronCloseQuote && window.meronCloseQuote()",
                    None,
                    None,
                    None::<&gio::Cancellable>,
                    move |_| {},
                );
                fit_page(&web);
            }
        });
        web
    }
}

/// Links to a part of the same mail, as in "Jump to the terms", go there: the
/// page doesn't scroll itself, but the conversation it is in.
fn follow_links_within(web: &webkit::WebView) {
    web.connect_decide_policy(|web, decision, kind| {
        let to = decision
            .downcast_ref::<webkit::NavigationPolicyDecision>()
            .filter(|_| kind == webkit::PolicyDecisionType::NavigationAction)
            .and_then(|decision| decision.navigation_action())
            .filter(|action| action.navigation_type() == webkit::NavigationType::LinkClicked)
            .and_then(|action| action.request())
            .and_then(|request| request.uri());
        let part = to.and_then(|to| {
            let part = to.strip_prefix(MAIL_BASE)?.strip_prefix('#')?;
            glib::Uri::unescape_string(part, None)
        });
        let Some(part) = part else { return false };
        decision.ignore();
        let script = format!(
            "(() => {{
               const name = {};
               const part = document.getElementById(name) || document.getElementsByName(name)[0];
               return part ? part.getBoundingClientRect().top + window.scrollY : -1;
             }})()",
            json!(part.as_str())
        );
        let page = web.downgrade();
        web.evaluate_javascript(&script, None, None, None::<&gio::Cancellable>, move |top| {
            let top = top.map_or(-1.0, |top| top.to_double());
            if let Some(web) = page.upgrade().filter(|_| top >= 0.0) {
                let top = top * web.zoom_level();
                if let Some(fold) = web.parent().and_downcast::<FoldBox>() {
                    fold.hold();
                    // Opened where that is cut off.
                    fold.focused_at(top + 24.0);
                }
                let laid_out = web.downgrade();
                fold::after_layout(&web, move || {
                    if let Some(web) = laid_out.upgrade() {
                        scroll_to(&web, top);
                    }
                });
            }
        });
        true
    });
}

/// Scroll what `widget` is in to `y` in it, below what floats over the top.
fn scroll_to(widget: &impl IsA<gtk::Widget>, y: f64) {
    const ABOVE: f64 = 72.0;
    let view = widget.ancestor(gtk::Viewport::static_type());
    let Some(view) = view.and_downcast::<gtk::Viewport>() else {
        return;
    };
    let (Some(scroll), Some(content)) = (view.vadjustment(), view.child()) else {
        return;
    };
    if let Some(bounds) = widget.compute_bounds(&content) {
        scroll.set_value(f64::from(bounds.y()) + y - ABOVE);
    }
}

/// The core's name for the file a page has at `address`.
pub fn media_key(address: &str) -> Option<String> {
    let key = address.strip_prefix("meron-media://mail/media/")?;
    glib::Uri::unescape_string(key, None).map(|key| key.to_string())
}

/// Serve the attachment files to the web views showing mail, at
/// meron-media://mail/media/<key>. Set up once, the first time it's needed.
pub fn serve_media(core: &Rc<Core>) {
    thread_local!(static SERVING: Cell<bool> = const { Cell::new(false) });
    if SERVING.replace(true) {
        return;
    }
    let Some(context) = webkit::WebContext::default() else {
        return;
    };
    let core = core.clone();
    context.register_uri_scheme("meron-media", move |request| {
        let path = request
            .path()
            .map(|path| path.to_string())
            .unwrap_or_default();
        let (core, request) = (core.clone(), request.clone());
        glib::spawn_future_local(async move {
            let file = match path.strip_prefix("/media/") {
                Some(key) => core.fetch_media(key).await.ok(),
                None => None,
            };
            match file.and_then(|file| std::fs::read(file).ok()) {
                Some(data) => {
                    let (kind, _) =
                        gio::content_type_guess(Some(path.as_str()), Some(data.as_slice()));
                    let mime = gio::content_type_get_mime_type(&kind);
                    let length = data.len() as i64;
                    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
                    request.finish(&stream, length, mime.as_deref());
                }
                None => {
                    let mut missing = glib::Error::new(
                        gio::IOErrorEnum::NotFound,
                        t("mobile.status.attachmentNotCached"),
                    );
                    request.finish_error(&mut missing);
                }
            }
        });
    });
}

/// How tall a mail's web view gets at most: one of more of the screen's own
/// pixels than graphics drivers have pictures for stays blank.
pub fn tallest(web: &webkit::WebView) -> i32 {
    const PIXELS: i32 = 16_384;
    PIXELS / web.scale_factor().max(1)
}

/// Sizes a mail's web view to its page, which it doesn't grow with by itself.
/// It measures what the page shows rather than how far it scrolls, which is
/// never less than the view's own height: so the view shrinks again when the
/// quote closes.
fn fit_page_height(web: &webkit::WebView) {
    make_room(web);
    let sized = web.clone();
    web.evaluate_javascript(
        PAGE_HEIGHT_SCRIPT,
        None,
        None,
        None::<&gio::Cancellable>,
        move |height| {
            let height = height.map(|value| value.to_int32()).unwrap_or(480);
            let height = (f64::from(height) * sized.zoom_level()).ceil() as i32;
            let tallest = tallest(&sized);
            sized.set_size_request(-1, height.clamp(40, tallest));
            // The rest is reached by scrolling the page itself, which is back
            // at its top once it all fits.
            sized.evaluate_javascript(
                &format!(
                    "document.documentElement.classList.toggle('meron-tall', {}) || scrollTo(0, 0)",
                    height > tallest
                ),
                None,
                None,
                None::<&gio::Cancellable>,
                |_| {},
            );
        },
    );
}

/// Lets the bubble of a page wider than its view, as newsletters are laid
/// out, reach over the free space beside it.
fn make_room(web: &webkit::WebView) {
    const MISSING: &str = "(() => {
      const page = document.documentElement;
      return page.clientWidth ? page.scrollWidth - page.clientWidth : 0;
    })()";
    let sized = web.clone();
    web.evaluate_javascript(
        MISSING,
        None,
        None,
        None::<&gio::Cancellable>,
        move |missing| {
            let missing = missing.map_or(0.0, |missing| missing.to_double());
            let side = sized.ancestor(Side::static_type()).and_downcast::<Side>();
            if let Some(side) = side.filter(|_| missing > 0.0)
                && let Some(bubble) = side.first_child()
            {
                side.make_room(bubble.width() + (missing * sized.zoom_level()).ceil() as i32);
            }
        },
    );
}

/// Sizes a mail's web view to its page, and its bubble to be as wide as its
/// text. Not as the page's width changes: what it is laid out by may change
/// with that, and the two would go on answering each other.
fn fit_page(web: &webkit::WebView) {
    let sized = web.clone();
    web.evaluate_javascript(
        TEXT_WIDTH_SCRIPT,
        None,
        None,
        None::<&gio::Cancellable>,
        move |width| {
            let width = width.map(|value| value.to_int32()).unwrap_or(0);
            if let Some(fold) = sized.parent().and_downcast::<FoldBox>() {
                let width = (f64::from(width) * sized.zoom_level()).ceil() as i32;
                fold.set_wanted((width > 0).then(|| width.max(LEAST_WIDTH)));
            }
        },
    );
    fit_page_height(web);
}

fn run_in_page(content: &webkit::UserContentManager, script: &str) {
    content.add_script(&webkit::UserScript::new(
        script,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        &[],
        &[],
    ));
}

/// Folds the quoted tail the core marked in a mail's page behind a "•••"
/// toggle, as in Meron, and tells `fold` when the reader opens it, or moves
/// keyboard focus below the fold.
fn fold_quote_in_page(content: &webkit::UserContentManager, web: &webkit::WebView, fold: &FoldBox) {
    let open = fold.fold().quote_is_open();
    content.add_style_sheet(&webkit::UserStyleSheet::new(
        QUOTE_FOLD_CSS,
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserStyleLevel::User,
        &[],
        &[],
    ));
    content.add_script(&webkit::UserScript::new(
        &QUOTE_FOLD_SCRIPT
            .replace("OPEN", if open { "true" } else { "false" })
            .replace("HIDE_QUOTED", &json!(t("chat.hideQuotedText")).to_string())
            .replace("SHOW_QUOTED", &json!(t("chat.showQuotedText")).to_string()),
        webkit::UserContentInjectedFrames::TopFrame,
        webkit::UserScriptInjectionTime::End,
        &[],
        &[],
    ));
    content.register_script_message_handler("meronQuote", None);
    content.register_script_message_handler("meronFocus", None);
    let (weak, page) = (fold.downgrade(), web.downgrade());
    content.connect_script_message_received(Some("meronQuote"), move |_, value| {
        let (Some(fold), Some(page)) = (weak.upgrade(), page.upgrade()) else {
            return;
        };
        if value.to_boolean() {
            fold.quote_opened();
        } else {
            fold.fold().close_quote();
            fold.refresh();
        }
        fit_page(&page);
    });
    let (weak, page) = (fold.downgrade(), web.downgrade());
    content.connect_script_message_received(Some("meronFocus"), move |_, value| {
        if let Some(fold) = weak.upgrade() {
            let zoom = page.upgrade().map_or(1.0, |page| page.zoom_level());
            fold.focused_at(value.to_double() * zoom);
        }
    });
}
