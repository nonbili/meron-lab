//! A web page in a column of the board: where it may go, the windows it may
//! open, and the cookies and storage it keeps.

use super::here::WEB_NOTIFIERS;
use super::i18n::{because, t};
use super::web_columns::Spec;
use super::{ICON_NAME, Window, ask, notifies_by_freedesktop, open_uri, str_of};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use webkit::prelude::*;

/// The action a page's notification opens its column with.
pub const SHOW_WEB_COLUMN: &str = "show-web-column";

/// On every web view of a column, whose page has the keys pressed in it.
const PAGE: &str = "web-page";

/// Hosts that only pass a link on, with the address it is really to.
const PASSING_ON: [&str; 3] = ["l.instagram.com", "l.facebook.com", "l.threads.com"];

/// Addresses as pages have them, whose escapes may be wrong or not of text.
const AS_FOUND: glib::UriFlags = glib::UriFlags::PARSE_RELAXED.union(glib::UriFlags::ENCODED);

/// The host of a web address.
pub fn host(url: &str) -> Option<String> {
    let url = glib::Uri::parse(url, AS_FOUND).ok()?;
    let web = matches!(url.scheme().as_str(), "http" | "https");
    let host = url.host().filter(|host| web && !host.is_empty())?;
    Some(host.to_lowercase())
}

/// The site an address is of: `x.com` for `https://api.x.com/1`.
pub fn site(url: &str) -> Option<String> {
    let host = host(url)?;
    if glib::hostname_is_ip_address(&host) {
        return Some(host);
    }
    // One label more than a suffix anyone can register under. soup's
    // tld_get_base_domain says so itself, but its binding reads freed memory.
    let mut site = host.as_str();
    while let Some((_, parent)) = site.split_once('.') {
        if soup::tld_domain_is_public_suffix(parent) {
            break;
        }
        site = parent;
    }
    // Not under any known suffix, such as a machine of the local network.
    Some(if site.contains('.') { site } else { &host }.to_string())
}

/// Where a link leads, past the page some sites put before it.
fn led_to(url: &str) -> String {
    if !host(url).is_some_and(|host| PASSING_ON.contains(&host.as_str())) {
        return url.to_string();
    }
    let query = glib::Uri::parse(url, glib::UriFlags::ENCODED_QUERY)
        .ok()
        .and_then(|url| url.query());
    query
        .and_then(|query| {
            let to = query.split('&').find_map(|part| part.strip_prefix("u="))?;
            glib::Uri::unescape_string(to, None).map(|to| to.to_string())
        })
        .filter(|to| host(to).is_some())
        .unwrap_or_else(|| url.to_string())
}

#[derive(Debug, PartialEq)]
enum Goes {
    /// On in the page, or wherever its link is to open.
    Here,
    /// To another app.
    Outside,
    Nowhere,
}

/// Where a link opens, when not in the page it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aside {
    Column,
    Window,
}

/// Opens a web address aside of the page it is on.
pub type Open = Rc<dyn Fn(&webkit::WebView, &str, Aside)>;

/// Where a clicked link goes by how it was clicked, as in browsers with a
/// column for a tab. `new` is whether it asks for a window itself.
fn aside(new: bool, button: u32, keys: gdk::ModifierType) -> Option<Aside> {
    let tab = keys.contains(gdk::ModifierType::CONTROL_MASK) || button == gdk::BUTTON_MIDDLE;
    if !tab && keys.contains(gdk::ModifierType::SHIFT_MASK) {
        Some(Aside::Window)
    } else {
        (tab || new).then_some(Aside::Column)
    }
}

/// Where a page may go: anywhere on the web, and to write or call someone if
/// the user asked for it.
fn goes(url: &str, gesture: bool) -> Goes {
    let scheme = url.split(':').next().unwrap_or_default().to_lowercase();
    match scheme.as_str() {
        "http" | "https" | "about" | "blob" | "data" | "javascript" => Goes::Here,
        "mailto" | "tel" if gesture => Goes::Outside,
        // Any other would start an app with what the page chose.
        _ => Goes::Nowhere,
    }
}

/// Whether `focus` is a column's page, which takes the keys pressed.
pub fn is_page(focus: &gtk::Widget) -> bool {
    focus.has_css_class(PAGE)
}

/// Has a page think it is on screen, before any of its own scripts run.
const ALWAYS_SEEN: &str = "
for (const [name, value] of [['hidden', false], ['visibilityState', 'visible']])
    Object.defineProperty(Document.prototype, name, { get: () => value, configurable: true });
window.addEventListener('visibilitychange', event => event.stopImmediatePropagation(), true);
";

/// Never tell `web` that it is out of sight: a site such as X loads its
/// timeline anew once seen again, and the place in it is lost. Another board
/// or window in front is enough for that.
pub fn seem_seen(web: &webkit::WebView) {
    if let Some(scripts) = web.user_content_manager() {
        scripts.add_script(&webkit::UserScript::new(
            ALWAYS_SEEN,
            webkit::UserContentInjectedFrames::AllFrames,
            webkit::UserScriptInjectionTime::Start,
            &[],
            &[],
        ));
    }
}

/// What a page for phones is asked for as: Safari, whose engine this is too.
const PHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

/// Have sites send `web` their pages for phones.
pub fn as_on_phone(web: &webkit::WebView) {
    if let Some(settings) = WebViewExt::settings(web) {
        settings.set_user_agent(Some(PHONE));
    }
}

/// Keep the page to what a column is for, its links opened aside by `open`.
pub fn guard(web: &webkit::WebView, open: &Open) {
    web.add_css_class(PAGE);
    // Cameras and microphones are refused below, but a page asking which there
    // are is enough for WebKit to ask the desktop, and to spin until it
    // answers.
    if let Some(settings) = WebViewExt::settings(web) {
        settings.set_enable_media_stream(false);
    }
    offer_for_links(web, open);
    let opens = open.clone();
    web.connect_decide_policy(move |web, decision, kind| {
        use webkit::PolicyDecisionType::{NavigationAction, NewWindowAction, Response};
        // WebKit would drop a file it can't show, unless it is sent as an
        // attachment.
        if kind == Response && is_file(decision) {
            decision.download();
            return true;
        }
        if kind != NavigationAction && kind != NewWindowAction {
            return false;
        }
        let action = decision
            .downcast_ref::<webkit::NavigationPolicyDecision>()
            .and_then(|navigation| navigation.navigation_action());
        let Some(action) = action else {
            return false;
        };
        let Some(url) = action.request().and_then(|request| request.uri()) else {
            return false;
        };
        let clicked = action.navigation_type() == webkit::NavigationType::LinkClicked;
        let gesture = action.is_user_gesture();
        let new = kind == NewWindowAction;
        let keys = gdk::ModifierType::from_bits_truncate(action.modifiers());
        // What a script opens gets its window (see `popup`).
        let to = aside(new, action.mouse_button(), keys).filter(|_| clicked);
        match (goes(&url, gesture), to) {
            (Goes::Here, None) => return false,
            // A script clicked it, maybe an ad's: that opens nothing more, but
            // may lead on in the site.
            (Goes::Here, Some(_)) if !gesture => {
                if !new {
                    return false;
                }
                let there = site(&url);
                if there.is_none() || there == web.uri().and_then(|at| site(&at)) {
                    web.load_uri(&url);
                }
            }
            (Goes::Here, Some(to)) if host(&url).is_some() => opens(web, &led_to(&url), to),
            // Of this page alone, such as a blob.
            (Goes::Here, Some(_)) if new => web.load_uri(&url),
            (Goes::Here, Some(_)) => return false,
            (Goes::Outside, _) => open_outside(web, &url),
            (Goes::Nowhere, _) => {}
        }
        decision.ignore();
        true
    });
    let opens = open.clone();
    web.connect_create(move |web, _| popup(web, &opens).map(|page| page.upcast()));
    // Notifying is allowed before this (see `pass_on_notices`).
    web.connect_permission_request(|_, request| {
        request.deny();
        true
    });
}

fn open_outside(web: &webkit::WebView, url: &str) {
    if let Some(window) = web.root().and_downcast::<gtk::Window>() {
        open_uri(&window, url);
    }
}

/// Have the menu of a link open it as a click would. WebKit's own items open
/// windows, and don't say that the user chose them.
fn offer_for_links(web: &webkit::WebView, open: &Open) {
    let open = open.clone();
    web.connect_context_menu(move |web, menu, hit| {
        use webkit::ContextMenuAction::{OpenLink, OpenLinkInNewWindow};
        let Some(link) = hit.link_uri().filter(|_| hit.context_is_link()) else {
            return false;
        };
        let goes = goes(&link, true);
        let on_web = host(&link).is_some();
        for item in menu.items() {
            let stock = item.stock_action();
            // WebKit's own does for what is of this page alone.
            let kept = goes == Goes::Here && !on_web;
            if stock == OpenLinkInNewWindow || (stock == OpenLink && !kept) {
                menu.remove(&item);
            }
        }
        let item = |at: i32, says: &str, run: Box<dyn Fn(&webkit::WebView)>| {
            let action = gio::SimpleAction::new(&format!("link-{at}"), None);
            let web = web.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(web) = web.upgrade() {
                    run(&web);
                }
            });
            menu.insert(
                &webkit::ContextMenuItem::from_gaction(&action, says, None),
                at,
            );
        };
        let url = link.to_string();
        match goes {
            Goes::Here if on_web => {
                let to = led_to(&link);
                let (open, column) = (open.clone(), to.clone());
                item(
                    0,
                    t("chat.actions.openLink"),
                    Box::new(move |web| web.load_uri(&url)),
                );
                item(
                    1,
                    t("gnome.web.openInColumn"),
                    Box::new(move |web| open(web, &column, Aside::Column)),
                );
                item(
                    2,
                    t("gnome.web.openInBrowser"),
                    Box::new(move |web| open_outside(web, &to)),
                );
            }
            Goes::Outside => item(
                0,
                t("chat.actions.openLink"),
                Box::new(move |web| open_outside(web, &url)),
            ),
            _ => {}
        }
        // Nothing left to offer: no empty menu.
        menu.n_items() == 0
    });
}

/// `shown` with a place in its corner for where links go.
pub fn with_address(shown: &impl IsA<gtk::Widget>) -> (gtk::Overlay, gtk::Label) {
    let address = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::End)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .can_target(false)
        .visible(false)
        .css_classes(["link-address"])
        .build();
    let over = gtk::Overlay::builder().child(shown).build();
    over.add_overlay(&address);
    (over, address)
}

/// How much of an address is said: more than there is room for.
const LONGEST_ADDRESS: usize = 500;

/// Say in `address` where the link under the pointer in `web` goes.
pub fn say_where_links_go(web: &webkit::WebView, address: &gtk::Label) {
    let says = address.downgrade();
    web.connect_mouse_target_changed(move |_, target, _| {
        let Some(says) = says.upgrade() else { return };
        let link = target.link_uri().filter(|_| target.context_is_link());
        says.set_visible(link.is_some());
        if let Some(link) = link {
            // One may hold a whole file.
            says.set_label(&link.chars().take(LONGEST_ADDRESS).collect::<String>());
        }
    });
    let hide = |address: &gtk::Label| {
        let says = address.downgrade();
        move || {
            if let Some(says) = says.upgrade() {
                says.set_visible(false);
            }
        }
    };
    let left = gtk::EventControllerMotion::new();
    let gone = hide(address);
    left.connect_leave(move |_| gone());
    web.add_controller(left);
    // Its link may be gone with the page.
    let gone = hide(address);
    web.connect_load_changed(move |_, now| {
        if now == webkit::LoadEvent::Committed {
            gone();
        }
    });
    let gone = hide(address);
    web.connect_unmap(move |_| gone());
}

/// Whether what a page goes to is a file to save, as WebKit can't show it.
fn is_file(decision: &webkit::PolicyDecision) -> bool {
    let Some(decision) = decision.downcast_ref::<webkit::ResponsePolicyDecision>() else {
        return false;
    };
    // An answer without content leaves the page as it is.
    let empty = decision
        .response()
        .is_some_and(|response| matches!(response.status_code(), 204 | 205));
    decision.is_main_frame_main_resource() && !decision.is_mime_type_supported() && !empty
}

/// A window a page opened, such as to sign in with another site: with the
/// cookies of the page, which it can answer to.
/// Never as on a phone, even from a page that is: passing for another browser
/// may have a sign-in refused.
fn popup(web: &webkit::WebView, open: &Open) -> Option<webkit::WebView> {
    let over = web.root().and_downcast::<gtk::Window>()?;
    let page = webkit::WebView::builder().related_view(web).build();
    guard(&page, open);
    let (shown, address) = with_address(&page);
    say_where_links_go(&page, &address);
    let header = adw::HeaderBar::new();
    let content = adw::ToolbarView::new();
    content.add_top_bar(&header);
    content.set_content(Some(&shown));
    let window = adw::Window::builder()
        .transient_for(&over)
        .default_width(520)
        .default_height(680)
        .content(&content)
        .build();
    // Whose page it is, as a password may be asked for.
    let titled = window.downgrade();
    page.connect_uri_notify(move |page| {
        if let Some(window) = titled.upgrade() {
            let host = page.uri().and_then(|url| host(&url));
            window.set_title(host.as_deref());
        }
    });
    let shown = window.downgrade();
    page.connect_ready_to_show(move |_| {
        if let Some(window) = shown.upgrade() {
            window.present();
        }
    });
    let closed = window.downgrade();
    page.connect_close(move |_| {
        if let Some(window) = closed.upgrade() {
            window.close();
        }
    });
    // It runs in the process of the page that opened it, and goes with it.
    let ended = window.downgrade();
    page.connect_web_process_terminated(move |_, _| {
        if let Some(window) = ended.upgrade() {
            window.close();
        }
    });
    Some(page)
}

/// The address of a proxy as Meron's settings have it, or None for none.
fn proxy_address(proxy: &Value) -> Option<String> {
    let scheme = match proxy["mode"].as_str()? {
        "http" => "http",
        "socks5" => "socks5",
        _ => return None,
    };
    let host = str_of(proxy, "host");
    let port = proxy["port"].as_u64().unwrap_or_default();
    if host.is_empty() || port == 0 {
        return None;
    }
    let host = match host.contains(':') && !host.starts_with('[') {
        true => format!("[{host}]"),
        false => host,
    };
    let escaped = |key: &str| glib::Uri::escape_string(&str_of(proxy, key), None, false);
    let user = match escaped("username") {
        user if user.is_empty() => String::new(),
        user => format!("{user}:{}@", escaped("password")),
    };
    Some(format!("{scheme}://{user}{host}:{port}"))
}

/// Connect through `proxy`, or without one as this computer does, unless an
/// account is set to connect directly.
pub fn follow_proxy(session: &webkit::NetworkSession, proxy: &Value) {
    match proxy_address(proxy) {
        Some(address) => session.set_proxy_settings(
            webkit::NetworkProxyMode::Custom,
            Some(&webkit::NetworkProxySettings::new(Some(&address), &[])),
        ),
        None if proxy["mode"] == "direct" => {
            session.set_proxy_settings(webkit::NetworkProxyMode::NoProxy, None);
        }
        None => session.set_proxy_settings(webkit::NetworkProxyMode::Default, None),
    }
}

/// The proxy the mail of `account` goes through: its own where it has one,
/// else the app's.
fn proxy_of<'a>(account: &'a Value, app: &'a Value) -> &'a Value {
    match account["proxy"]["mode"].as_str() {
        None | Some("" | "global") => app,
        Some(_) => &account["proxy"],
    }
}

/// Clear all that a profile keeps.
pub async fn clear(kept: &webkit::WebsiteDataManager) -> Result<(), String> {
    let (done, cleared) = async_channel::bounded(1);
    kept.clear(
        webkit::WebsiteDataTypes::all(),
        glib::TimeSpan::from_seconds(0),
        None::<&gio::Cancellable>,
        move |result| {
            let _ = done.try_send(result.map_err(|err| err.to_string()));
        },
    );
    cleared.recv().await.unwrap_or(Ok(()))
}

/// The origin of a web address, as "https://x.com" or with its port.
pub fn origin(url: &str) -> Option<String> {
    let host = host(url)?;
    let url = glib::Uri::parse(url, AS_FOUND).ok()?;
    let port = match url.port() {
        port if port > 0 => format!(":{port}"),
        _ => String::new(),
    };
    Some(format!("{}://{host}{port}", url.scheme()))
}

/// An origin that asked to notify.
#[derive(Clone, Debug, PartialEq)]
pub struct Notifier {
    pub origin: String,
    pub allowed: bool,
    /// Refused without the user saying so, as a link led to it.
    unasked: bool,
}

/// The origins kept.
fn read_notifiers(kept: &Value) -> Vec<Notifier> {
    let kept = kept.as_array().into_iter().flatten();
    kept.filter_map(|one| {
        let allowed = one["allowed"] == true;
        Some(Notifier {
            origin: origin(one["origin"].as_str()?)?,
            allowed,
            unasked: !allowed && one["unasked"] == true,
        })
    })
    .collect()
}

/// The site the address of `home` leads `page` to as it is first loaded, such
/// as x.com for twitter.com: as much the user's choice.
fn lands_on(page: &webkit::WebView, home: Option<String>) -> Rc<RefCell<Option<String>>> {
    let landed = Rc::new(RefCell::new(None));
    let (found, on_its_way) = (landed.clone(), Cell::new(false));
    page.connect_load_changed(move |page, now| {
        let at = page.uri().and_then(|url| site(&url));
        match now {
            webkit::LoadEvent::Started => {
                on_its_way.set(shows_nothing(page) && at.is_some() && at == home);
            }
            webkit::LoadEvent::Committed if on_its_way.take() => {
                found.replace(at);
            }
            _ => {}
        }
    });
    landed
}

/// What a notification opens: its column or window, and its ID among those shown.
fn read_target(target: &str) -> Option<(String, String)> {
    let target: Value = serde_json::from_str(target).ok()?;
    let part = |at: usize| target[at].as_str().map(str::to_string);
    Some((part(0)?, part(1)?))
}

impl Window {
    /// The origins that asked to notify.
    pub(super) fn web_notifiers(&self) -> Vec<Notifier> {
        read_notifiers(&self.here.get(WEB_NOTIFIERS))
    }

    /// Whether `origin` may notify; None when nothing decided it for good.
    fn may_notify(&self, origin: &str) -> Option<bool> {
        let known = self.web_notifiers();
        let known = known.into_iter().find(|one| one.origin == origin);
        known.filter(|one| !one.unasked).map(|one| one.allowed)
    }

    pub(super) fn let_notify(&self, origin: &str, allowed: bool) {
        self.keep_notifier(Notifier {
            origin: origin.to_string(),
            allowed,
            unasked: false,
        });
    }

    fn keep_notifier(&self, now: Notifier) {
        let mut known = self.web_notifiers();
        match known.iter_mut().find(|one| one.origin == now.origin) {
            Some(one) => *one = now,
            None => known.push(now),
        }
        let known: Vec<Value> = known
            .iter()
            .map(|one| json!({ "origin": one.origin, "allowed": one.allowed, "unasked": one.unasked }))
            .collect();
        if let Err(err) = self.here.set(WEB_NOTIFIERS, json!(known)) {
            eprintln!("meron-gnome: cannot save who may notify: {err}");
        }
    }

    /// Tell WebKit who may notify, as it starts a page's process: a page can
    /// only ask once it was clicked in.
    pub(super) fn tell_web_notifiers(self: &Rc<Self>) {
        let Some(context) = webkit::WebContext::default() else {
            return;
        };
        let w = Rc::downgrade(self);
        context.connect_initialize_notification_permissions(move |context| {
            let Some(w) = w.upgrade() else { return };
            let known = w.web_notifiers();
            let those = |may: bool| -> Vec<_> {
                // One refused unasked may ask again, from a page of the user's.
                let known = known
                    .iter()
                    .filter(|one| one.allowed == may && !one.unasked);
                known
                    .map(|one| webkit::SecurityOrigin::for_uri(&one.origin))
                    .collect()
            };
            let (allowed, refused) = (those(true), those(false));
            context.initialize_notification_permissions(
                &allowed.iter().collect::<Vec<_>>(),
                &refused.iter().collect::<Vec<_>>(),
            );
        });
    }

    /// Let a page of `spec` notify, and show what it does as the app's own, to
    /// open the column or window `shown_in` when clicked.
    pub(super) fn pass_on_notices(
        self: &Rc<Self>,
        page: &webkit::WebView,
        spec: &Spec,
        shown_in: &str,
    ) {
        let chosen = spec.chosen_site();
        let landed = lands_on(page, chosen.clone());
        let w = Rc::downgrade(self);
        page.connect_permission_request(move |page, request| {
            if !request.is::<webkit::NotificationPermissionRequest>() {
                return false;
            }
            let from = page.uri().and_then(|url| origin(&url));
            let (Some(w), Some(from)) = (w.upgrade(), from) else {
                return false;
            };
            match w.may_notify(&from) {
                Some(false) => request.deny(),
                known => {
                    // Only the site the user put on the board may by itself.
                    // One a link led to waits for the user in Settings.
                    let of = site(&from);
                    let theirs = chosen.is_some() && (chosen == of || *landed.borrow() == of);
                    let may = known.is_some() || theirs;
                    if known.is_none() {
                        w.keep_notifier(Notifier {
                            origin: from,
                            allowed: may,
                            unasked: !may,
                        });
                    }
                    match may {
                        true => request.allow(),
                        false => request.deny(),
                    }
                }
            }
            true
        });
        let (w, shown_in) = (Rc::downgrade(self), shown_in.to_string());
        let (home, name) = (site(&spec.url), spec.title());
        page.connect_show_notification(move |page, notice| {
            let Some(w) = w.upgrade() else { return false };
            // Turned off since the page was loaded.
            let from = page.uri().and_then(|url| origin(&url));
            if from.as_ref().and_then(|from| w.may_notify(from)) == Some(false) {
                return true;
            }
            let Some(app) = w.window.application() else {
                return false;
            };
            // The page may have gone on to another site.
            let at = from.as_deref();
            let whose = match at.and_then(site) == home {
                true => name.clone(),
                false => at.and_then(host).unwrap_or_default(),
            };
            // GLib takes no NUL inside a string, and a page may send one.
            let text = |text: Option<glib::GString>| text.unwrap_or_default().replace('\0', "");
            // One of the same tag takes the place of the last.
            let tag = match text(notice.tag()) {
                tag if tag.is_empty() => notice.id().to_string(),
                tag => format!("tag-{tag}"),
            };
            let id = format!("web-{shown_in}-{tag}");
            // Whose it is comes last, as the page writes the rest.
            let body = format!("{}\n{}", text(notice.body()), whose);
            let body = match notifies_by_freedesktop() {
                // The freedesktop service may read the body as markup.
                true => glib::markup_escape_text(body.trim()).to_string(),
                false => body.trim().to_string(),
            };
            let says = gio::Notification::new(&text(notice.title()));
            says.set_body(Some(&body));
            says.set_icon(&gio::ThemedIcon::new(ICON_NAME));
            let target = json!([shown_in, id]).to_string().to_variant();
            says.set_default_action_and_target_value(
                &format!("app.{SHOW_WEB_COLUMN}"),
                Some(&target),
            );
            app.send_notification(Some(&id), &says);
            let (weak, gone) = (Rc::downgrade(&w), id.clone());
            notice.connect_closed(move |closed| {
                let Some(w) = weak.upgrade() else { return };
                let mut notices = w.board.web.notices.borrow_mut();
                // Unless another took its place.
                if notices.get(&gone) == Some(closed) {
                    notices.remove(&gone);
                    if let Some(app) = w.window.application() {
                        app.withdraw_notification(&gone);
                    }
                }
            });
            w.board.web.notices.borrow_mut().insert(id, notice.clone());
            true
        });
    }

    /// Open the column or window a notification is of, and tell its page.
    pub fn show_notified_page(self: &Rc<Self>, target: &str) {
        let target = read_target(target);
        let window = target.as_ref().and_then(|(of, _)| self.web_window(of));
        match &window {
            Some(window) => window.present(),
            None => self.window.present(),
        }
        let Some((column, id)) = target else {
            return;
        };
        if window.is_none() {
            self.show_web_column(&column);
        }
        let notice = self.board.web.notices.borrow_mut().remove(&id);
        if let Some(notice) = notice {
            notice.clicked();
        }
    }

    /// The app's proxy, as set in Meron: this computer's, whatever is open,
    /// as the pages are loaded from here.
    pub(super) async fn app_proxy(&self) -> Result<Value, String> {
        let wanted = json!({ "keys": ["proxy"] });
        let prefs = self.core.call_here("app.prefsGet", wanted).await?;
        Ok(prefs["prefs"]["proxy"].clone())
    }

    /// What the pages of `account`'s mail and feeds load through. It goes the
    /// way their mail does, and keeps nothing: neither cookies nor pictures
    /// outlast the app.
    pub(super) fn mail_session(&self, account: &str) -> webkit::NetworkSession {
        // A server's accounts connect from there; what is loaded here goes
        // the app's own way.
        let of = if self.server().is_none() { account } else { "" };
        let mut sessions = self.mail_sessions.borrow_mut();
        let session = sessions.entry(of.to_string()).or_insert_with(|| {
            let session = webkit::NetworkSession::new_ephemeral();
            self.mail_follows_proxy(&session, of);
            session
        });
        session.clone()
    }

    fn mail_follows_proxy(&self, session: &webkit::NetworkSession, account: &str) {
        let account = self.account(account).unwrap_or_default();
        let app = self.mail_proxy.borrow();
        // Not known: nowhere, rather than around one that is set.
        let nowhere = json!({ "mode": "http", "host": "127.0.0.1", "port": 9 });
        follow_proxy(
            session,
            proxy_of(&account, app.as_ref().unwrap_or(&nowhere)),
        );
    }

    /// The app's proxy or an account's may have changed: mail open already
    /// goes that way too, as its remote pictures may be asked for yet.
    pub(super) fn mail_proxies_changed(&self) {
        for (account, session) in self.mail_sessions.borrow().iter() {
            // One whose account is gone keeps its way.
            if account.is_empty() || self.account(account).is_some() {
                self.mail_follows_proxy(session, account);
            }
        }
    }

    /// What keeps cookies and storage in `folder`, which only the user may
    /// read.
    pub(super) fn web_session(
        self: &Rc<Self>,
        folder: &Path,
    ) -> std::io::Result<webkit::NetworkSession> {
        use std::os::unix::fs::DirBuilderExt;
        let (data, cache) = (folder.join("data"), folder.join("cache"));
        for folder in [&data, &cache] {
            let mut made = std::fs::DirBuilder::new();
            made.recursive(true).mode(0o700).create(folder)?;
        }
        let session = webkit::NetworkSession::new(data.to_str(), cache.to_str());
        // Cookies are only kept in memory unless told otherwise.
        if let Some(cookies) = session.cookie_manager() {
            cookies.set_persistent_storage(
                &data.join("cookies.sqlite").to_string_lossy(),
                webkit::CookiePersistentStorage::Sqlite,
            );
        }
        if let Some(kept) = session.website_data_manager() {
            kept.set_favicons_enabled(true);
        }
        let w = Rc::downgrade(self);
        session.connect_download_started(move |_, download| {
            if let Some(w) = w.upgrade() {
                w.ask_where_to_save(download);
            }
        });
        Ok(session)
    }

    /// A page could otherwise save files without asking.
    fn ask_where_to_save(self: &Rc<Self>, download: &webkit::Download) {
        let w = Rc::downgrade(self);
        download.connect_decide_destination(move |download, name| {
            let Some(w) = w.upgrade() else {
                download.cancel();
                return true;
            };
            // Opened for the file alone, a page has nothing to show.
            // The window it is in stays while it asks.
            let empty = download.web_view().filter(shows_nothing);
            let own = empty.as_ref().and_then(|page| page.root());
            let own = own.and_downcast::<adw::Window>();
            let own = own.filter(|window| window.is_visible());
            let (over, asking) = match (own, empty) {
                (Some(own), asking) => (own.upcast(), asking),
                (None, Some(page)) => {
                    w.drop_empty_page(page);
                    (w.front_window(), None)
                }
                (None, None) => (w.front_window(), None),
            };
            let (download, name) = (download.clone(), crate::files::plain_name(name));
            glib::spawn_future_local(async move {
                match ask::save_as(&over, t("chats.download"), &name).await {
                    Some(path) => {
                        // The dialog asked about a file already there.
                        download.set_allow_overwrite(true);
                        download.set_destination(&path.to_string_lossy());
                    }
                    None => download.cancel(),
                }
                if let Some(page) = asking {
                    w.drop_empty_page(page);
                }
            });
            true
        });
        let w = Rc::downgrade(self);
        download.connect_failed(move |_, err| {
            if err.matches(webkit::DownloadError::CancelledByUser) {
                return;
            }
            if let Some(w) = w.upgrade() {
                w.say(&because(t("common.downloadFailed"), err));
            }
        });
    }
}

/// Whether nothing was ever loaded in `page`.
fn shows_nothing(page: &webkit::WebView) -> bool {
    let been = page.back_forward_list();
    been.is_none_or(|been| been.current_item().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_its_registered_domain() {
        assert_eq!(site("https://www.bbc.co.uk/news").unwrap(), "bbc.co.uk");
        assert_eq!(site("http://127.0.0.1:80/").unwrap(), "127.0.0.1");
        assert_eq!(site("https://api.x.com/1").unwrap(), "x.com");
        assert_eq!(site("http://localhost:3000/").unwrap(), "localhost");
        assert_eq!(site("mailto:a@b.c"), None);
        for odd in ["https://a.example.org/?q=50%", "https://example.org/caf%E9"] {
            assert_eq!(site(odd).unwrap(), "example.org", "{odd}");
        }
    }

    #[test]
    fn mail_goes_through_its_accounts_proxy_else_the_apps() {
        let app = json!({ "mode": "socks5", "host": "app", "port": 1080 });
        let way = |account: Value| proxy_address(proxy_of(&account, &app));
        assert_eq!(way(json!({})).unwrap(), "socks5://app:1080");
        let inherits = json!({ "proxy": { "mode": "global" } });
        assert_eq!(way(inherits).unwrap(), "socks5://app:1080");
        assert_eq!(way(json!({ "proxy": { "mode": "direct" } })), None);
        let own = json!({ "proxy": { "mode": "http", "host": "own", "port": 8080 } });
        assert_eq!(way(own).unwrap(), "http://own:8080");
    }

    #[test]
    fn a_page_goes_anywhere_on_the_web() {
        assert_eq!(goes("https://example.org/", false), Goes::Here);
        assert_eq!(goes("blob:https://x.com/1", true), Goes::Here);
        assert_eq!(goes("mailto:a@b.c", true), Goes::Outside);
        assert_eq!(goes("mailto:a@b.c", false), Goes::Nowhere);
        assert_eq!(goes("steam://run/1", true), Goes::Nowhere);
    }

    #[test]
    fn a_link_passed_on_leads_past_that() {
        let passed = "https://l.instagram.com/?u=https%3A%2F%2Fexample.org%2F&e=1";
        assert_eq!(led_to(passed), "https://example.org/");
        assert_eq!(led_to("https://x.com/?u=a"), "https://x.com/?u=a");
    }

    #[test]
    fn a_link_opens_aside_as_it_is_clicked() {
        use gdk::ModifierType as Keys;
        let (none, ctrl, shift) = (Keys::empty(), Keys::CONTROL_MASK, Keys::SHIFT_MASK);
        assert_eq!(aside(false, 1, none), None);
        assert_eq!(aside(true, 1, none), Some(Aside::Column));
        assert_eq!(aside(false, 2, none), Some(Aside::Column));
        assert_eq!(aside(false, 1, ctrl), Some(Aside::Column));
        assert_eq!(aside(false, 1, ctrl | shift), Some(Aside::Column));
        assert_eq!(aside(false, 1, shift), Some(Aside::Window));
        assert_eq!(aside(true, 1, shift), Some(Aside::Window));
    }

    #[test]
    fn an_origin_has_no_path() {
        assert_eq!(origin("https://X.com/home?a").unwrap(), "https://x.com");
        assert_eq!(origin("http://a.test:81/b").unwrap(), "http://a.test:81");
        assert_eq!(origin("data:text/html,hi"), None);
    }

    #[test]
    fn who_may_notify_is_kept() {
        let kept = json!([
            { "origin": "https://a.test", "allowed": true },
            { "origin": "https://b.test", "allowed": false },
            { "origin": "https://c.test", "allowed": false, "unasked": true },
            { "origin": "nonsense", "allowed": true },
        ]);
        let known = [
            ("https://a.test", true, false),
            ("https://b.test", false, false),
            ("https://c.test", false, true),
        ]
        .map(|(origin, allowed, unasked)| Notifier {
            origin: origin.into(),
            allowed,
            unasked,
        });
        assert_eq!(read_notifiers(&kept), known);
        assert!(read_notifiers(&Value::Null).is_empty());
    }

    #[test]
    fn a_proxy_is_an_address() {
        let proxy = json!({
            "mode": "socks5", "host": "::1", "port": 1080, "username": "me", "password": "a:b@c",
        });
        let address = proxy_address(&proxy).unwrap();
        assert_eq!(address, "socks5://me:a%3Ab%40c@[::1]:1080");
        let plain = json!({ "mode": "http", "host": "proxy.test", "port": 8080 });
        assert_eq!(proxy_address(&plain).unwrap(), "http://proxy.test:8080");
        assert_eq!(proxy_address(&json!({ "mode": "off" })), None);
        assert_eq!(proxy_address(&Value::Null), None);
    }
}
