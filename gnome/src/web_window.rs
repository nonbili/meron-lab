//! A web page in a window of its own, opened from a column of the board. It
//! is as signed in as the column is, and gone once closed.

use super::i18n::t;
use super::web_columns::{Left, Spec, go_on};
use super::web_page::{
    as_on_phone, follow_proxy, guard, host, origin, say_where_links_go, seem_seen, with_address,
};
use super::{APP_NAME, Window};
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use webkit::prelude::*;

/// Not Escape: pages have uses of their own for it.
const CLOSING: &str = "<Control>w";

/// A window showing a page.
pub struct WebWindow {
    /// What its page's notifications find it by.
    id: String,
    /// Where its cookies and storage are.
    folder: String,
    window: glib::WeakRef<adw::Window>,
    page: glib::WeakRef<webkit::WebView>,
}

impl Window {
    pub(super) fn web_window(&self, id: &str) -> Option<adw::Window> {
        let windows = self.board.web.windows.borrow();
        windows.iter().find(|one| one.id == id)?.window.upgrade()
    }

    /// Open a page in a window, to go on from where it was `left`. `spec` has
    /// the ID of the column it is from.
    pub(super) fn open_web_window(self: &Rc<Self>, spec: Spec, left: Option<Left>) {
        let folder = spec.folder();
        let session = match self.web_session_in(&folder) {
            Ok(session) => session,
            Err(err) => return self.say(&err.to_string()),
        };
        let page = webkit::WebView::builder()
            .network_session(&session)
            .vexpand(true)
            .build();
        let id = glib::uuid_string_random().to_string();
        self.pass_on_notices(&page, &spec, &id);
        guard(&page, &self.opens_aside(&spec));
        seem_seen(&page);
        page.set_zoom_level(spec.zoom);
        let size = match spec.mobile {
            true => (520, 800),
            false => (1000, 760),
        };
        if spec.mobile {
            as_on_phone(&page);
        }
        let (window, view) = self.beside_window(&spec.title(), size, "", CLOSING);
        {
            let mut windows = self.board.web.windows.borrow_mut();
            windows.retain(|one| one.window.upgrade().is_some());
            windows.push(WebWindow {
                id,
                folder,
                window: window.downgrade(),
                page: page.downgrade(),
            });
        }

        let button = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .build()
        };
        let back = button("go-previous-symbolic", t("buttons.back"));
        back.set_sensitive(false);
        let reload = button("view-refresh-symbolic", t("gnome.web.reload"));
        let keep = button("view-dual-symbolic", t("gnome.web.openInColumn"));
        let title = adw::WindowTitle::new(&spec.title(), "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&back);
        header.pack_start(&reload);
        header.pack_end(&keep);
        view.add_top_bar(&header);
        let (shown, address) = with_address(&page);
        say_where_links_go(&page, &address);
        view.set_content(Some(&shown));

        type Go = fn(&webkit::WebView);
        let goes: [(&gtk::Button, Go); 2] = [
            (&back, |page| page.go_back()),
            (&reload, |page| page.reload()),
        ];
        for (button, go) in goes {
            let (of, over, whole) = (page.downgrade(), view.downgrade(), shown.downgrade());
            button.connect_clicked(move |_| {
                if let (Some(page), Some(view), Some(shown)) =
                    (of.upgrade(), over.upgrade(), whole.upgrade())
                {
                    // Something else is there once the page stopped working.
                    view.set_content(Some(&shown));
                    go(&page);
                }
            });
        }
        // Where it goes on from, until it does.
        let left = Rc::new(RefCell::new(left));
        let (w, of, over) = (Rc::downgrade(self), page.downgrade(), window.downgrade());
        let (from, before) = (spec.clone(), left.clone());
        keep.connect_clicked(move |_| {
            if let (Some(w), Some(page), Some(window)) = (w.upgrade(), of.upgrade(), over.upgrade())
            {
                let left = Left::of(&page).or_else(|| before.take());
                window.close();
                w.put_beside(w.as_it_is(&from), left);
            }
        });

        // Whose page it is, too, as a page may be titled anything.
        let (called, over, name) = (title.downgrade(), window.downgrade(), spec.title());
        let show_title = Rc::new(move |page: &webkit::WebView| {
            let (Some(title), Some(window)) = (called.upgrade(), over.upgrade()) else {
                return;
            };
            let titled = page.title().filter(|title| !title.trim().is_empty());
            let titled = titled.map_or_else(|| name.clone(), |title| title.trim().to_string());
            title.set_title(&titled);
            let at = page.uri().and_then(|url| host(&url)).unwrap_or_default();
            title.set_subtitle(&at);
            window.set_title(Some(&format!("{titled} — {APP_NAME}")));
        });
        let shows = show_title.clone();
        page.connect_title_notify(move |page| shows(page));
        let goes_back = back.downgrade();
        // A page may change its address without a load.
        page.connect_uri_notify(move |page| {
            show_title(page);
            if let Some(back) = goes_back.upgrade() {
                back.set_sensitive(page.can_go_back());
            }
        });
        let goes_back = back.downgrade();
        page.connect_load_changed(move |page, _| {
            if let Some(back) = goes_back.upgrade() {
                back.set_sensitive(page.can_go_back());
            }
        });
        // WebKit has the window fill the screen, as for a video.
        for (enters, over) in [(true, view.downgrade()), (false, view.downgrade())] {
            let bars = move |_: &webkit::WebView| {
                if let Some(view) = over.upgrade() {
                    view.set_reveal_top_bars(!enters);
                }
                false
            };
            match enters {
                true => page.connect_enter_fullscreen(bars),
                false => page.connect_leave_fullscreen(bars),
            };
        }
        let over = window.downgrade();
        page.connect_close(move |_| {
            if let Some(window) = over.upgrade() {
                window.close();
            }
        });
        let over = view.downgrade();
        page.connect_web_process_terminated(move |_, why| {
            if why == webkit::WebProcessTerminationReason::TerminatedByApi {
                return;
            }
            if let Some(view) = over.upgrade() {
                let says = adw::StatusPage::builder()
                    .icon_name("dialog-warning-symbolic")
                    .title(t("gnome.web.stopped"))
                    .build();
                view.set_content(Some(&says));
                // It may have filled the screen.
                view.set_reveal_top_bars(true);
                if let Some(window) = view.root().and_downcast::<gtk::Window>() {
                    window.unfullscreen();
                }
            }
        });
        // Kept through a crash, when it isn't in the window; and WebKit would
        // keep its process a while, for another page.
        let ends = page.clone();
        window.connect_destroy(move |_| ends.terminate_web_process());
        window.present();
        page.grab_focus();

        let w = self.clone();
        glib::spawn_future_local(async move {
            // Never around a proxy that is set.
            match w.app_proxy().await {
                Ok(proxy) => {
                    follow_proxy(&session, &proxy);
                    // Closed meanwhile.
                    if window.is_visible() {
                        let left = left.take();
                        go_on(&page, left, &spec.url);
                    }
                }
                Err(err) => {
                    window.close();
                    w.say(&err);
                }
            }
        });
    }

    /// Load the pages of `from` in windows anew.
    pub(super) fn reload_web_windows_of(&self, from: &str) {
        let pages: Vec<_> = {
            let windows = self.board.web.windows.borrow();
            windows
                .iter()
                .filter_map(|one| one.page.upgrade())
                .collect()
        };
        for page in pages {
            if page.uri().and_then(|url| origin(&url)).as_deref() == Some(from) {
                page.reload();
            }
        }
    }

    /// Close the windows whose pages keep their cookies in `folders`.
    pub(super) fn close_web_windows(&self, folders: &[String]) {
        let windows: Vec<_> = {
            let windows = self.board.web.windows.borrow();
            let of_them = windows.iter().filter(|one| folders.contains(&one.folder));
            of_them.filter_map(|one| one.window.upgrade()).collect()
        };
        for window in windows {
            window.close();
        }
    }
}
