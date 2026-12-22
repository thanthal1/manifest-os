//! `manifest-gui`: the graphical installer.
//!
//! A front-end only (docs/front-ends.md). It shows manifests through the
//! engine's `describe` functions, collects a disk, an account and survey
//! answers into an install plan, and runs `manifest-os provision --plan` on
//! it. It never reads a manifest or runs an install step itself.
//!
//! It looks the way docs/design.md says: GTK 4 and libadwaita as they ship,
//! stock widgets and style classes, no colours of its own.
//!
//! The rewrite brings its pages back one at a time. So far: welcome, the
//! network, and choosing a setup. The plan is docs/installer-plan.md.

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use manifest_os::live;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const APP_ID: &str = "os.manifest.Installer";

/// Where the live ISO bundles its manifests. `MANIFEST_OS_EXAMPLES` points
/// elsewhere, to try the installer outside the ISO (e.g. a checkout of the
/// engine's `examples/`).
const EXAMPLES: &str = "/usr/share/manifest-os/examples";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}

fn build_ui(app: &adw::Application) {
    apply_hidpi();
    let nav = adw::NavigationView::new();
    nav.add(&welcome_page(app, &nav));
    adw::ApplicationWindow::builder()
        .application(app)
        .title("Install Manifest OS")
        .default_width(960)
        .default_height(680)
        .content(&nav)
        .build()
        .present();
}

/// On a high-density panel under a compositor that doesn't scale (cage, on the
/// live ISO), the installer would be unreadably small. Then scale the font DPI
/// by the engine's own panel-scale detection. When the compositor already
/// scales the display (a desktop session), do nothing: scaling again would
/// make everything too big.
fn apply_hidpi() {
    let already_scaled = gtk::gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_then(|m| m.downcast::<gtk::gdk::Monitor>().ok())
        .is_some_and(|m| m.scale_factor() > 1);
    if already_scaled {
        return;
    }
    let scale = manifest::conditions::default_scale();
    if scale > 1.0 {
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_xft_dpi((96.0 * scale * 1024.0) as i32);
        }
    }
}

// ---------------------------------------------------------------------------
// Page scaffolding
// ---------------------------------------------------------------------------

/// A page: a header bar (NavigationView adds the Back button), and the body in
/// a scrolled, width-clamped column.
fn page(title: &str, tag: &str, body: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    page_parts(title, tag, body).0
}

/// [`page`], also handing back its header bar (for buttons of its own) and
/// the overlay its toasts go in.
fn page_parts(title: &str, tag: &str, body: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar, adw::ToastOverlay) {
    let clamp = adw::Clamp::builder().maximum_size(720).child(body).build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&scroller));
    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    (adw::NavigationPage::builder().title(title).tag(tag).child(&view).build(), header, toasts)
}

/// Run `job` on a worker thread, then `done` with its result on the GTK main
/// loop, so the window never freezes on a scan, a join or an online check.
fn background<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    glib::spawn_future_local(async move {
        if let Ok(value) = gtk::gio::spawn_blocking(job).await {
            done(value);
        }
    });
}

fn toast(toasts: &adw::ToastOverlay, text: &str) {
    toasts.add_toast(adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(5).build());
}

/// A column with the spacing every page uses.
fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build()
}

/// A page's heading: its title and the one sentence that says what it's for.
fn heading(title: &str, sentence: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let t = gtk::Label::builder().label(title).xalign(0.0).wrap(true).build();
    t.add_css_class("title-1");
    let s = gtk::Label::builder().label(sentence).xalign(0.0).wrap(true).build();
    s.add_css_class("dim-label");
    b.append(&t);
    b.append(&s);
    b
}

fn pill(label: &str, suggested: bool) -> gtk::Button {
    let b = gtk::Button::builder().label(label).halign(gtk::Align::Center).build();
    b.add_css_class("pill");
    if suggested {
        b.add_css_class("suggested-action");
    }
    b
}

// ---------------------------------------------------------------------------
// Welcome
// ---------------------------------------------------------------------------

fn welcome_page(app: &adw::Application, nav: &adw::NavigationView) -> adw::NavigationPage {
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .valign(gtk::Align::Center)
        .vexpand(true)
        .margin_top(48)
        .margin_bottom(48)
        .build();

    // The logo is the manifest's braces, set in the UI font, so it takes the
    // theme's own foreground colour, light or dark (docs/design.md).
    let logo = gtk::Label::new(Some("{ }"));
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrFloat::new_scale(5.0));
    logo.set_attributes(Some(&attrs));
    logo.set_accessible_role(gtk::AccessibleRole::Img);
    logo.update_property(&[gtk::accessible::Property::Label("Manifest OS logo")]);

    let name = gtk::Label::new(Some("Manifest OS"));
    name.add_css_class("title-1");
    let sentence = gtk::Label::builder()
        .label("Build a whole system from a manifest. Installing erases the disk you choose.")
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    sentence.add_css_class("dim-label");

    let install = pill("Install Manifest OS", true);
    install.set_margin_top(18);
    let nav_ = nav.clone();
    install.connect_clicked(move |button| {
        // The network page only shows when there's no connection.
        button.set_sensitive(false);
        button.set_label("Checking the connection…");
        let (nav, button) = (nav_.clone(), button.clone());
        background(live::network_status, move |status| {
            button.set_sensitive(true);
            button.set_label("Install Manifest OS");
            if status.online {
                nav.push(&choose_page());
            } else {
                nav.push(&network_page(&nav, status));
            }
        });
    });

    // Quitting returns to the live system's command line (root/.zlogin).
    let shell = pill("Use the command line instead", false);
    let app_ = app.clone();
    shell.connect_clicked(move |_| app_.quit());

    for w in [logo.upcast_ref::<gtk::Widget>(), name.upcast_ref(), sentence.upcast_ref(), install.upcast_ref(), shell.upcast_ref()] {
        body.append(w);
    }
    page("Welcome", "welcome", &body)
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

/// Shown only when the machine is offline. The install downloads the package
/// databases and the setup's packages, so there's no going on without a
/// connection. Joining a network here is for the live system only.
fn network_page(nav: &adw::NavigationView, status: live::NetworkStatus) -> adw::NavigationPage {
    let body = column();
    let (page, header, toasts) = page_parts("Connect to the internet", "network", &body);
    match &status.wifi {
        None => body.append(&no_connection(
            nav,
            &toasts,
            &status,
            "No internet connection",
            "Plug in an Ethernet cable, then try again. The install downloads the package databases and your setup's packages.",
        )),
        Some(w) if w.hard_blocked => body.append(&no_connection(
            nav,
            &toasts,
            &status,
            "Wi-Fi is turned off",
            "Turn it on with the switch or key on this computer, or plug in an Ethernet cable, then try again.",
        )),
        Some(w) => wifi_networks(nav, &body, &header, &toasts, &w.name),
    }
    page
}

/// A status page with a Try again button, which checks again and moves on
/// once the machine is online.
fn no_connection(
    nav: &adw::NavigationView,
    toasts: &adw::ToastOverlay,
    status: &live::NetworkStatus,
    title: &str,
    sentence: &str,
) -> adw::StatusPage {
    let again = pill("Try again", true);
    let (nav, toasts, before) = (nav.clone(), toasts.clone(), status.wifi.is_some());
    again.connect_clicked(move |button| {
        button.set_sensitive(false);
        let (nav, toasts, button) = (nav.clone(), toasts.clone(), button.clone());
        background(live::network_status, move |now| {
            button.set_sensitive(true);
            if now.online {
                nav.push(&choose_page());
            } else if now.wifi.is_some() != before || now.wifi.as_ref().is_some_and(|w| !w.hard_blocked) {
                // Something changed (a Wi-Fi device appeared, or was turned
                // on): show the page for what's there now.
                nav.pop();
                nav.push(&network_page(&nav, now));
            } else {
                toast(&toasts, "Still no connection.");
            }
        });
    });
    adw::StatusPage::builder()
        .icon_name("network-offline-symbolic")
        .title(title)
        .description(sentence)
        .child(&again)
        .vexpand(true)
        .build()
}

/// The Wi-Fi networks in range, scanned when the page opens and again with
/// the header's refresh button.
fn wifi_networks(nav: &adw::NavigationView, body: &gtk::Box, header: &adw::HeaderBar, toasts: &adw::ToastOverlay, dev: &str) {
    body.append(&heading(
        "Connect to the internet",
        "Choose a Wi-Fi network, or plug in an Ethernet cable. The install downloads the package databases and your setup's packages.",
    ));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    body.append(&list);

    let wired = gtk::Button::builder().label("I plugged in a cable").halign(gtk::Align::Center).build();
    wired.add_css_class("flat");
    body.append(&wired);
    {
        let (nav, toasts) = (nav.clone(), toasts.clone());
        wired.connect_clicked(move |button| {
            button.set_sensitive(false);
            let (nav, toasts, button) = (nav.clone(), toasts.clone(), button.clone());
            background(live::is_online, move |online| {
                button.set_sensitive(true);
                if online {
                    nav.push(&choose_page());
                } else {
                    toast(&toasts, "Still no connection.");
                }
            });
        });
    }

    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Scan again"));
    header.pack_end(&refresh);

    let wifi = Rc::new(Wifi { nav: nav.clone(), list, toasts: toasts.clone(), dev: dev.to_string(), refresh: refresh.clone() });
    {
        let wifi = wifi.clone();
        refresh.connect_clicked(move |_| scan_networks(wifi.clone()));
    }
    scan_networks(wifi);
}

/// What the Wi-Fi list's scan, rows and joins share.
struct Wifi {
    nav: adw::NavigationView,
    list: gtk::ListBox,
    toasts: adw::ToastOverlay,
    dev: String,
    refresh: gtk::Button,
}

fn scan_networks(wifi: Rc<Wifi>) {
    wifi.refresh.set_sensitive(false);
    wifi.list.remove_all();
    let looking = adw::ActionRow::builder().title("Looking for networks…").build();
    looking.add_suffix(&gtk::Spinner::builder().spinning(true).build());
    wifi.list.append(&looking);
    let dev = wifi.dev.clone();
    background(move || live::wifi_scan(&dev), move |found| {
        wifi.refresh.set_sensitive(true);
        wifi.list.remove_all();
        match found {
            Ok(nets) if nets.is_empty() => {
                wifi.list.append(&adw::ActionRow::builder().title("No networks found").subtitle("Move closer to the router, or scan again.").build());
            }
            Ok(nets) => {
                for n in nets {
                    wifi.list.append(&network_row(wifi.clone(), n));
                }
            }
            Err(e) => {
                wifi.list.append(&adw::ActionRow::builder().title("Couldn't scan").subtitle(glib::markup_escape_text(&format!("{e:#}"))).build());
            }
        }
    });
}

fn signal_icon(bars: u8) -> &'static str {
    match bars {
        4 => "network-wireless-signal-excellent-symbolic",
        3 => "network-wireless-signal-good-symbolic",
        2 => "network-wireless-signal-ok-symbolic",
        1 => "network-wireless-signal-weak-symbolic",
        _ => "network-wireless-signal-none-symbolic",
    }
}

fn network_row(wifi: Rc<Wifi>, net: live::WifiNetwork) -> adw::ActionRow {
    let (subtitle, joinable) = match net.security.as_str() {
        _ if net.connected => ("Connected, but no internet", true),
        "open" => ("Open", true),
        "psk" if net.known => ("Saved", true),
        "psk" => ("Secured", true),
        "8021x" => ("Enterprise: join it from the command line with iwctl", false),
        _ => ("Uses security iwd doesn't support", false),
    };
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&net.ssid))
        .subtitle(subtitle)
        .activatable(joinable)
        .sensitive(joinable)
        .build();
    row.add_prefix(&gtk::Image::from_icon_name(signal_icon(net.bars)));
    if net.security == "psk" {
        row.add_suffix(&gtk::Image::from_icon_name("network-wireless-encrypted-symbolic"));
    }
    row.connect_activated(move |row| {
        if net.security == "psk" && !net.known {
            let (wifi, ssid) = (wifi.clone(), net.ssid.clone());
            ask_password(row, &net.ssid, move |pass| join(wifi.clone(), &ssid, Some(pass)));
        } else {
            join(wifi.clone(), &net.ssid, None);
        }
    });
    row
}

fn ask_password(parent: &impl IsA<gtk::Widget>, ssid: &str, then: impl Fn(String) + 'static) {
    let dialog = adw::AlertDialog::new(Some(&format!("Join {ssid}")), Some("Enter the network's password."));
    let entry = adw::PasswordEntryRow::builder().title("Password").build();
    let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    rows.add_css_class("boxed-list");
    rows.append(&entry);
    dialog.set_extra_child(Some(&rows));
    dialog.add_responses(&[("cancel", "Cancel"), ("join", "Join")]);
    dialog.set_response_appearance("join", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("join"));
    dialog.set_close_response("cancel");
    // Enter in the password field presses Join, the default response.
    entry.set_activates_default(true);
    let entry_ = entry.clone();
    dialog.connect_response(None, move |_, response| {
        if response == "join" {
            then(entry_.text().to_string());
        }
    });
    dialog.present(Some(parent));
    entry.grab_focus();
}

/// Joins `ssid` in the background. Online afterwards: on to choosing a setup.
fn join(wifi: Rc<Wifi>, ssid: &str, pass: Option<String>) {
    wifi.list.set_sensitive(false);
    toast(&wifi.toasts, &format!("Joining {ssid}…"));
    let (dev, ssid, s) = (wifi.dev.clone(), ssid.to_string(), ssid.to_string());
    background(move || live::wifi_connect(&dev, &s, pass.as_deref()), move |joined| {
        wifi.list.set_sensitive(true);
        match joined {
            Ok(true) => wifi.nav.push(&choose_page()),
            Ok(false) => {
                toast(&wifi.toasts, &format!("Joined {ssid}, but there's no internet yet. Try again in a moment."));
                scan_networks(wifi.clone());
            }
            Err(e) => toast(&wifi.toasts, &format!("{e:#}")),
        }
    });
}

// ---------------------------------------------------------------------------
// Choose a setup
// ---------------------------------------------------------------------------

/// One bundled manifest, as the engine describes it.
struct Setup {
    path: PathBuf,
    summary: Result<manifest::describe::Summary, String>,
}

impl Setup {
    fn title(&self) -> String {
        match &self.summary {
            Ok(s) if !s.name.trim().is_empty() => s.name.clone(),
            _ => self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
}

fn examples_dir() -> PathBuf {
    std::env::var_os("MANIFEST_OS_EXAMPLES").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(EXAMPLES))
}

/// Every `*.json` in `dir`, described by the engine, sorted by title.
fn bundled_setups(dir: &Path) -> Vec<Setup> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut setups: Vec<Setup> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|path| {
            let summary = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|raw| manifest::describe::summary(&raw).map_err(|e| format!("{e:#}")));
            Setup { path, summary }
        })
        .collect();
    setups.sort_by_key(|s| s.title().to_lowercase());
    setups
}

fn choose_page() -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        "Choose a setup",
        "A setup is a manifest: it says what the installed system is. You can review it before anything is erased.",
    ));

    let dir = examples_dir();
    let setups = bundled_setups(&dir);
    if setups.is_empty() {
        let empty = adw::StatusPage::builder()
            .title("No setups found")
            .description(format!("There are no manifests in {}.", dir.display()))
            .build();
        body.append(&empty);
        return page("Choose a setup", "choose", &body);
    }

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    for setup in &setups {
        list.append(&setup_row(setup));
    }
    body.append(&list);
    page("Choose a setup", "choose", &body)
}

fn setup_row(setup: &Setup) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&setup.title())).build();
    match &setup.summary {
        Ok(s) => {
            row.set_subtitle(&glib::markup_escape_text(&s.description));
            row.set_subtitle_lines(2);
            if let Some(desktop) = &s.desktop {
                let tag = gtk::Label::new(Some(&desktop.name));
                tag.add_css_class("dim-label");
                row.add_suffix(&tag);
            }
        }
        Err(e) => {
            row.set_subtitle(&glib::markup_escape_text(&format!("Can't be installed: {e}")));
            row.set_subtitle_lines(2);
            row.set_sensitive(false);
        }
    }
    row
}
