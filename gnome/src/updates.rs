//! Updates from within the app, as in Meron: a banner tells of a new release,
//! and it is downloaded and installed only when asked for.

use super::here::{DISMISSED_UPDATE, UPDATE_CHECKS};
use super::server_profiles::ServerProfile;
use super::update_install::{Asset, Channel, is_newer, offered, proxy_address, start_after_exit};
use super::{Window, label};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;
use soup::prelude::*;
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// GitHub leads this to the latest release's own.
const MANIFEST: &str = "https://github.com/nonbili/meron-lab/releases/latest/download/latest.json";
const RELEASES: &str = "https://github.com/nonbili/meron-lab/releases";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// As in Meron: not in the first minute of use, then daily.
const FIRST_CHECK: Duration = Duration::from_secs(30);
const NEXT_CHECK: Duration = Duration::from_secs(24 * 60 * 60);
/// In the About dialog's link, taken by the app itself.
pub const UPDATES_LINK: &str = "meron-gnome:updates";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Checking,
    Available,
    Downloading,
    Ready,
    Installing,
    Failed,
}

pub struct Updates {
    channel: Option<Channel>,
    /// Whoever packaged this copy updates it, and said so.
    managed: bool,
    http: soup::Session,
    state: Cell<State>,
    /// A check runs, maybe with a download ready meanwhile.
    checking: Cell<bool>,
    /// The latest release, once known.
    version: RefCell<String>,
    asset: RefCell<Option<Asset>>,
    downloaded: Cell<u64>,
    payload: RefCell<Option<PathBuf>>,
    error: RefCell<String>,
    /// Installed, and to be started as this one ends.
    restart: Cell<bool>,
    /// The server to start again with; empty for this computer's mail.
    server: RefCell<Option<String>>,
    /// A sign-in to end before the app goes, and whether its server leaves
    /// the list with it.
    ending: RefCell<Option<(ServerProfile, bool)>>,
    /// Counts the times automatic checks were turned on or off.
    schedule: Cell<u64>,
    /// One below the header bar of each view.
    banners: Vec<Banner>,
    page: RefCell<Option<Page>>,
}

struct Banner {
    root: gtk::Revealer,
    text: gtk::Label,
    go: gtk::Button,
}

/// The dialog's widgets.
struct Page {
    dialog: adw::Dialog,
    row: adw::ActionRow,
    spinner: adw::Spinner,
    go: gtk::Button,
    progress: gtk::ProgressBar,
    error: gtk::Label,
    by_hand: gtk::Button,
}

impl Banner {
    fn new() -> Banner {
        let text = label("", &[]);
        let go = gtk::Button::builder()
            .css_classes(["flat", "accent"])
            .action_name("win.update-go")
            .build();
        let details = gtk::Button::builder()
            .label("Details")
            .css_classes(["flat"])
            .action_name("win.update-details")
            .build();
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Dismiss")
            .css_classes(["flat", "circular"])
            .action_name("win.update-dismiss")
            .build();
        let row = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();
        row.append(&text);
        row.append(&go);
        row.append(&details);
        row.append(&close);
        // Its child fills the width, for the color behind the row.
        let bar = gtk::Box::builder().css_classes(["update-banner"]).build();
        row.set_hexpand(true);
        bar.append(&row);
        let root = gtk::Revealer::builder().child(&bar).build();
        Banner { root, text, go }
    }
}

impl Updates {
    /// With a banner in each of `views`.
    pub fn new(views: &[&adw::ToolbarView]) -> Updates {
        let http = soup::Session::new();
        http.set_user_agent(&format!("MeronGNOME/{VERSION}"));
        // Without an answer, or with one that stalls.
        http.set_timeout(60);
        let banners = views.iter().map(|view| {
            let banner = Banner::new();
            view.add_top_bar(&banner.root);
            banner
        });
        let off = std::env::var("MERON_DISABLE_SELF_UPDATE").unwrap_or_default();
        let off = off.trim().to_lowercase();
        Updates {
            channel: Channel::detect(),
            managed: ["1", "true", "yes", "on"].contains(&off.as_str()),
            http,
            state: Cell::default(),
            checking: Cell::default(),
            version: RefCell::default(),
            asset: RefCell::default(),
            downloaded: Cell::default(),
            payload: RefCell::default(),
            error: RefCell::default(),
            restart: Cell::default(),
            server: RefCell::default(),
            ending: RefCell::default(),
            schedule: Cell::default(),
            banners: banners.collect(),
            page: RefCell::default(),
        }
    }

    /// How this copy is updated, if it can do so itself.
    fn channel(&self) -> Option<&Channel> {
        self.channel.as_ref().filter(|_| !self.managed)
    }

    pub fn supported(&self) -> bool {
        self.channel().is_some()
    }

    /// Whether there is anything to say about updates. A build from source is
    /// left alone.
    pub fn shown(&self) -> bool {
        self.managed || self.supported()
    }

    /// Have the app start again as it quits, with `server` open if given.
    pub fn start_again(&self, server: Option<&str>) {
        self.restart.set(true);
        self.server.replace(server.map(String::from));
    }

    /// Have it end `profile`'s sign-in as it quits.
    pub fn end_after(&self, profile: ServerProfile) {
        self.ending.replace(Some((profile, false)));
    }

    /// The same for the server that is open, which leaves the list, and start
    /// again with this computer's mail.
    pub fn sign_out_after(&self, profile: ServerProfile) {
        self.ending.replace(Some((profile, true)));
        self.start_again(Some(""));
    }

    pub fn ends_sign_in(&self) -> bool {
        self.ending.borrow().is_some()
    }

    pub fn ending(&self) -> Option<(ServerProfile, bool)> {
        self.ending.take()
    }

    /// The server to open next, if another was chosen.
    pub fn next_server(&self) -> Option<String> {
        self.server.take()
    }

    /// Start the app once this one ended, if that was asked for: the new
    /// version if one is in place.
    pub fn leave(&self) {
        if !self.restart.get() {
            return;
        }
        let program = match &self.channel {
            Some(channel) => Ok(channel.program()),
            None => std::env::current_exe(),
        };
        if let Err(err) = program.and_then(|program| start_after_exit(&program)) {
            eprintln!("meron-gnome: cannot start again: {err}");
        }
    }
}

/// What the state is called, with the version it is about.
fn title(state: State, version: &str, failed: bool) -> String {
    match state {
        State::Idle => "Meron GNOME is up to date".into(),
        State::Checking => "Checking for updates…".into(),
        State::Available => format!("Meron GNOME {version} is available"),
        State::Downloading => format!("Downloading Meron GNOME {version}…"),
        State::Ready if failed => "Update failed".into(),
        State::Ready => format!("Meron GNOME {version} is ready to install"),
        State::Installing => "Installing…".into(),
        State::Failed => "Update failed".into(),
    }
}

/// What can be done about it.
fn choice(state: State) -> Option<&'static str> {
    match state {
        State::Idle => Some("Check Now"),
        State::Available => Some("Download"),
        State::Ready => Some("Restart and Install"),
        State::Failed => Some("Try Again"),
        State::Checking | State::Downloading | State::Installing => None,
    }
}

/// Only for a release that wasn't dismissed, and with something to do.
fn announced(state: State, version: &str, dismissed: Option<&str>) -> bool {
    matches!(state, State::Available | State::Ready) && dismissed != Some(version)
}

fn release_page(version: &str) -> String {
    if version.is_empty() {
        return RELEASES.into();
    }
    format!("{RELEASES}/tag/gnome/v{version}")
}

impl Window {
    // feature: app.updates
    pub fn wire_updates(self: &Rc<Self>) {
        if self.updates.shown() {
            self.action("updates", |w| {
                w.show_updates();
                w.check_for_update();
            });
        }
        self.action("update-details", |w| w.show_updates());
        self.action("update-go", |w| w.go_on_updating());
        self.action("update-dismiss", |w| {
            let version = w.updates.version.borrow().clone();
            w.keep_here(DISMISSED_UPDATE, json!(version));
            w.show_update_state();
        });
        // Left from the last time: installed since, or given up.
        let _ = std::fs::remove_dir_all(self.core.profile.updates());
        self.schedule_update_checks();
    }

    /// Look for releases now and then, if the user lets it.
    fn schedule_update_checks(self: &Rc<Self>) {
        let turn = self.updates.schedule.get() + 1;
        self.updates.schedule.set(turn);
        if !self.updates.supported() || self.here.get(UPDATE_CHECKS) == false {
            return;
        }
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut wait = FIRST_CHECK;
            loop {
                glib::timeout_future(wait).await;
                wait = NEXT_CHECK;
                match w.upgrade() {
                    Some(w) if w.updates.schedule.get() == turn => w.check_for_update(),
                    _ => return,
                }
            }
        });
    }

    /// The switch in Preferences, where there is anything to switch.
    pub fn update_checks_row(self: &Rc<Self>) -> Option<adw::SwitchRow> {
        if !self.updates.supported() {
            return None;
        }
        let row = adw::SwitchRow::builder()
            .title("Check for Updates Automatically")
            .subtitle(
                "Look for new releases in the background. Updates are never installed without \
                 asking.",
            )
            .active(self.here.get(UPDATE_CHECKS) != false)
            .build();
        let w = Rc::downgrade(self);
        row.connect_active_notify(move |row| {
            if let Some(w) = w.upgrade() {
                w.keep_here(UPDATE_CHECKS, json!(row.is_active()));
                w.schedule_update_checks();
            }
        });
        Some(row)
    }

    /// The one next step, wherever it was chosen.
    fn go_on_updating(self: &Rc<Self>) {
        match self.updates.state.get() {
            State::Idle | State::Failed => self.check_for_update(),
            State::Available => self.download_update(),
            State::Ready => self.install_update(),
            State::Checking | State::Downloading | State::Installing => {}
        }
    }

    fn set_update_state(&self, state: State, error: &str) {
        self.updates.state.set(state);
        self.updates.error.replace(error.to_string());
        self.show_update_state();
    }

    /// Ask for `url` the way the app is to go online.
    async fn fetch(&self, url: &str) -> Result<gio::InputStream, String> {
        // Not known, it isn't guessed: the proxy may be there for a reason.
        let read = json!({ "keys": ["proxy"] });
        // This computer's, whatever is open.
        let prefs = self.core.call_here("app.prefsGet", read).await?;
        let resolver = match proxy_address(&prefs["prefs"]["proxy"]) {
            Some(proxy) => gio::SimpleProxyResolver::new(Some(&proxy), [] as [&str; 0]),
            None => gio::ProxyResolver::default(),
        };
        self.updates.http.set_proxy_resolver(Some(&resolver));
        let message = soup::Message::new("GET", url)
            .map_err(|_| "The update's address isn't valid".to_string())?;
        let stream = self
            .updates
            .http
            .send_future(&message, glib::Priority::DEFAULT)
            .await
            .map_err(|err| err.message().to_string())?;
        match message.status_code() {
            200 => Ok(stream),
            status => Err(format!("The server answered with {status}")),
        }
    }

    fn check_for_update(self: &Rc<Self>) {
        let u = &self.updates;
        let Some(channel) = u.channel().cloned() else {
            return;
        };
        if u.checking.get() || matches!(u.state.get(), State::Downloading | State::Installing) {
            return;
        }
        u.checking.set(true);
        // One that is ready stays so, whatever comes of this.
        if u.state.get() != State::Ready {
            self.set_update_state(State::Checking, "");
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let found = w.latest_release(channel.kind()).await;
            let u = &w.updates;
            u.checking.set(false);
            let state = u.state.get();
            if !matches!(state, State::Checking | State::Ready) {
                return;
            }
            let (version, asset) = match found {
                Ok(found) => found,
                Err(_) if state == State::Ready => return,
                Err(err) => return w.set_update_state(State::Failed, &err),
            };
            let newer = is_newer(&version, VERSION);
            u.version.replace(version);
            let asset = asset.filter(|_| newer);
            if state == State::Ready && asset.is_some() && asset == *u.asset.borrow() {
                return w.show_update_state();
            }
            u.payload.replace(None);
            let next = match asset {
                Some(_) => State::Available,
                None => State::Idle,
            };
            u.asset.replace(asset);
            w.set_update_state(next, "");
        });
    }

    async fn latest_release(&self, kind: &str) -> Result<(String, Option<Asset>), String> {
        // For trying a release out before it is one.
        let url = std::env::var("MERON_UPDATE_MANIFEST_URL").unwrap_or(MANIFEST.into());
        let stream = self.fetch(&url).await?;
        let mut manifest = Vec::new();
        loop {
            let read = stream.read_bytes_future(64 * 1024, glib::Priority::DEFAULT);
            let bytes = read.await.map_err(|err| err.message().to_string())?;
            if bytes.is_empty() {
                return offered(&manifest, kind);
            }
            manifest.extend_from_slice(&bytes);
            if manifest.len() > 1024 * 1024 {
                return Err("The release's description is too long".into());
            }
        }
    }

    fn download_update(self: &Rc<Self>) {
        let Some(asset) = self.updates.asset.borrow().clone() else {
            return;
        };
        self.updates.downloaded.set(0);
        self.set_update_state(State::Downloading, "");
        let w = self.clone();
        glib::spawn_future_local(async move {
            match w.download(&asset).await {
                Ok(payload) => {
                    w.updates.payload.replace(Some(payload));
                    w.set_update_state(State::Ready, "");
                }
                Err(err) => {
                    let _ = std::fs::remove_dir_all(w.core.profile.updates());
                    w.set_update_state(State::Failed, &err);
                }
            }
        });
    }

    /// The file, once it is all there and the one the release tells of.
    async fn download(&self, asset: &Asset) -> Result<PathBuf, String> {
        let folder = self.core.profile.updates();
        let said = |err: std::io::Error| format!("Couldn't save the update: {err}");
        std::fs::create_dir_all(&folder).map_err(said)?;
        let path = folder.join("update");
        let mut file = std::fs::File::create(&path).map_err(said)?;
        let mut sum = glib::Checksum::new(glib::ChecksumType::Sha256).expect("SHA-256 is known");
        let stream = self.fetch(&asset.url).await?;
        let mut had = 0;
        loop {
            let read = stream.read_bytes_future(256 * 1024, glib::Priority::DEFAULT);
            let bytes = read.await.map_err(|err| err.message().to_string())?;
            if bytes.is_empty() {
                break;
            }
            had += bytes.len() as u64;
            if had > asset.size {
                break;
            }
            sum.update(&bytes);
            file.write_all(&bytes).map_err(said)?;
            self.updates.downloaded.set(had);
            self.show_update_state();
        }
        if had != asset.size || sum.string().as_deref() != Some(asset.sha256.as_str()) {
            return Err("The download isn't the file the release tells of".into());
        }
        Ok(path)
    }

    fn install_update(self: &Rc<Self>) {
        let payload = self.updates.payload.borrow().clone();
        let (Some(payload), Some(channel)) = (payload, self.updates.channel().cloned()) else {
            return;
        };
        self.set_update_state(State::Installing, "");
        let w = self.clone();
        glib::spawn_future_local(async move {
            let replaced = gio::spawn_blocking(move || channel.replace(&payload)).await;
            match replaced.unwrap_or_else(|_| Err("The installation broke off".into())) {
                Ok(()) => {
                    w.updates.restart.set(true);
                    w.quit();
                }
                // The download is kept, to try again.
                Err(err) => w.set_update_state(State::Ready, &err),
            }
        });
    }

    /// The user stays after all, with something unsaved. The new version is
    /// in place, for whenever they quit.
    pub fn stay(&self) {
        self.quitting.set(false);
        // One already replaced is of no use, and still ends as the app goes.
        self.updates
            .ending
            .borrow_mut()
            .take_if(|(_, remove)| *remove);
        // Not for an update, there is none to go back to.
        if self.updates.server.take().is_some() {
            self.updates.restart.set(false);
            return;
        }
        if self.updates.restart.replace(false) {
            self.set_update_state(State::Ready, "");
        }
    }

    pub fn show_updates(self: &Rc<Self>) {
        if !self.updates.shown() {
            return;
        }
        if let Some(page) = &*self.updates.page.borrow() {
            page.dialog.present(Some(&self.window));
            return;
        }
        let row = adw::ActionRow::builder().title_lines(2).build();
        let spinner = adw::Spinner::new();
        let go = gtk::Button::builder()
            .valign(gtk::Align::Center)
            .action_name("win.update-go")
            .build();
        row.add_suffix(&spinner);
        row.add_suffix(&go);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&row);
        let progress = gtk::ProgressBar::new();
        let error = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .selectable(true)
            .css_classes(["error", "caption"])
            .build();
        let by_hand = gtk::Button::builder()
            .label("Download Manually")
            .css_classes(["flat"])
            .halign(gtk::Align::Center)
            .build();
        let w = Rc::downgrade(self);
        by_hand.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let page = release_page(&w.updates.version.borrow());
                gtk::UriLauncher::new(&page).launch(
                    Some(&w.window),
                    None::<&gio::Cancellable>,
                    |_| {},
                );
            }
        });
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(18)
            .margin_end(18)
            .build();
        content.append(&list);
        content.append(&progress);
        content.append(&error);
        content.append(&by_hand);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&content));
        let dialog = adw::Dialog::builder()
            .title("Updates")
            .content_width(460)
            .child(&view)
            .build();
        let w = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(w) = w.upgrade() {
                w.updates.page.replace(None);
            }
        });
        self.updates.page.replace(Some(Page {
            dialog: dialog.clone(),
            row,
            spinner,
            go,
            progress,
            error,
            by_hand,
        }));
        self.show_update_state();
        dialog.present(Some(&self.window));
    }

    /// Bring the banners and the dialog up to date with the state.
    fn show_update_state(&self) {
        let u = &self.updates;
        let (state, version, error) = (u.state.get(), u.version.borrow(), u.error.borrow());
        let title = title(state, &version, !error.is_empty());
        let dismissed = self.here.get(DISMISSED_UPDATE);
        let announced = announced(state, &version, dismissed.as_str());
        for banner in &u.banners {
            // It leaves with what it said.
            if announced {
                banner.text.set_label(&title);
                banner.text.set_tooltip_text(Some(&title));
                banner.go.set_label(choice(state).unwrap_or_default());
            }
            banner.root.set_reveal_child(announced);
        }
        let page = u.page.borrow();
        let Some(page) = &*page else { return };
        if u.managed {
            page.row
                .set_title("Updates for this build are handled by your package manager.");
            for part in [
                page.spinner.upcast_ref::<gtk::Widget>(),
                page.go.upcast_ref(),
                page.progress.upcast_ref(),
                page.error.upcast_ref(),
                page.by_hand.upcast_ref(),
            ] {
                part.set_visible(false);
            }
            return;
        }
        page.row.set_title(&title);
        let size = u.asset.borrow().as_ref().map_or(0, |asset| asset.size);
        let downloading = state == State::Downloading;
        page.row.set_subtitle(&if downloading {
            let had = glib::format_size(u.downloaded.get());
            format!("{had} of {}", glib::format_size(size))
        } else {
            format!("You have {VERSION}")
        });
        page.spinner
            .set_visible(matches!(state, State::Checking | State::Installing));
        page.go.set_visible(choice(state).is_some());
        page.go.set_label(choice(state).unwrap_or_default());
        if matches!(state, State::Available | State::Ready) {
            page.go.add_css_class("suggested-action");
        } else {
            page.go.remove_css_class("suggested-action");
        }
        page.progress.set_visible(downloading);
        page.progress
            .set_fraction(u.downloaded.get() as f64 / size.max(1) as f64);
        page.error.set_visible(!error.is_empty());
        page.error.set_label(&error);
        page.by_hand.set_visible(matches!(
            state,
            State::Failed | State::Ready | State::Installing
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_banner_waits_for_something_to_do() {
        assert!(announced(State::Available, "0.6.1", None));
        assert!(announced(State::Ready, "0.6.1", Some("0.6.0")));
        assert!(!announced(State::Available, "0.6.1", Some("0.6.1")));
        for state in [State::Idle, State::Checking, State::Downloading] {
            assert!(!announced(state, "0.6.1", None), "{state:?}");
        }
    }

    #[test]
    fn a_release_has_a_page() {
        assert_eq!(release_page(""), RELEASES);
        assert!(release_page("0.6.1").ends_with("/releases/tag/gnome/v0.6.1"));
    }
}
