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
use manifest_os::alongside::{self, Alongside, Room};
use manifest::follow::{self, Follow, Updates};
use manifest_os::form::{number_row, value_text, Form};
use manifest_os::live;
use manifest::base::{Base, Spec};
use manifest::describe::Summary;
use manifest::disk::Wanted;
use manifest::port::Fit;
use manifest_os::storage::{self, Filesystem, Storage};
use manifest_os::ui::{background, info_row, toast};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const APP_ID: &str = "os.manifest.Installer";

/// Where the live ISO bundles its manifests. `MANIFEST_OS_EXAMPLES` points
/// elsewhere, to try the installer outside the ISO (e.g. a checkout of the
/// engine's `examples/`).
const EXAMPLES: &str = "/usr/share/manifest-os/examples";

fn main() -> glib::ExitCode {
    // Before GTK looks at the screens.
    let scaled = manifest_os::screens::scale();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |app| {
        if !scaled {
            apply_hidpi();
        }
        build_ui(app);
    });
    app.run()
}

fn build_ui(app: &adw::Application) {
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

/// On a high-density panel under a compositor that doesn't scale and couldn't be
/// told to ([`manifest_os::screens`]), the installer would be unreadably small.
/// Then at least scale the text, by the engine's own panel-scale detection. When the compositor already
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
    page_parts(title, tag, body).page
}

/// A page and the parts of it that other code adds to.
struct Page {
    page: adw::NavigationPage,
    /// For buttons of the page's own.
    header: adw::HeaderBar,
    /// Where its toasts go.
    toasts: adw::ToastOverlay,
    /// For a bottom bar.
    view: adw::ToolbarView,
}

/// [`page`], also handing back the parts of it other code adds to.
fn page_parts(title: &str, tag: &str, body: &impl IsA<gtk::Widget>) -> Page {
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
    let page = adw::NavigationPage::builder().title(title).tag(tag).child(&view).build();
    Page { page, header, toasts, view }
}

/// A bar along the bottom of `page` holding its Continue button, so it's
/// always in reach however long the page is.
fn continue_bar(page: &Page, label: &str) -> gtk::Button {
    let next = pill(label, true);
    next.set_margin_top(12);
    next.set_margin_bottom(12);
    let bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bar.append(&next);
    page.view.add_bottom_bar(&bar);
    next
}

/// Why Continue was refused, right above it: a message in the page itself could
/// be scrolled out of sight, and the button would seem to do nothing.
fn problem_above(next: &gtk::Button) -> gtk::Label {
    let problem = gtk::Label::builder().wrap(true).visible(false).margin_top(12).margin_start(24).margin_end(24).build();
    problem.set_justify(gtk::Justification::Center);
    problem.add_css_class("error");
    if let Some(bar) = next.parent().and_downcast::<gtk::Box>() {
        bar.prepend(&problem);
    }
    problem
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
        .label("Build a whole system from a manifest. It can take a whole disk, or go beside the system you have.")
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
                nav.push(&choose_page(&nav));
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
    let Page { page, header, toasts, .. } = page_parts("Connect to the internet", "network", &body);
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
                nav.push(&choose_page(&nav));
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
                    nav.push(&choose_page(&nav));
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
            Ok(true) => wifi.nav.push(&choose_page(&wifi.nav)),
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
    summary: Result<Summary, String>,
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

fn choose_page(nav: &adw::NavigationView) -> adw::NavigationPage {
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
    }

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    for setup in &setups {
        list.append(&setup_row(nav, setup));
    }
    list.set_visible(!setups.is_empty());
    body.append(&list);
    body.append(&from_elsewhere(nav));
    page("Choose a setup", "choose", &body)
}

/// A setup that isn't on the ISO: its address, and a button that gets it.
fn from_elsewhere(nav: &adw::NavigationView) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("From GitHub")
        .description("Your own, or one someone shared: github.com/you/setup, or a link to the file.")
        .build();
    let address = adw::EntryRow::builder().title("Address").input_purpose(gtk::InputPurpose::Url).build();
    let get = gtk::Button::builder().label("Get").valign(gtk::Align::Center).sensitive(false).build();
    address.add_suffix(&get);
    group.add(&address);
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).margin_top(6).visible(false).css_classes(["error"]).build();
    group.add(&problem);

    let (button, wrong) = (get.clone(), problem.clone());
    address.connect_changed(move |row| {
        button.set_sensitive(!row.text().trim().is_empty());
        row.remove_css_class("error");
        wrong.set_visible(false);
    });
    let button = get.clone();
    address.connect_entry_activated(move |_| button.emit_clicked());
    let nav = nav.clone();
    get.connect_clicked(move |button| {
        let from = address.text().trim().to_string();
        if from.is_empty() {
            return;
        }
        let (nav, problem, button, address) = (nav.clone(), problem.clone(), button.clone(), address.clone());
        problem.set_visible(false);
        button.set_sensitive(false);
        button.set_label("Getting…");
        address.set_editable(false);
        let what = from.clone();
        background(move || fetched(&what), move |got| {
            button.set_sensitive(true);
            button.set_label("Get");
            address.set_editable(true);
            match got {
                Ok(setup) => nav.push(&fetched_page(&nav, &setup, &from)),
                Err(e) => {
                    address.add_css_class("error");
                    problem.set_label(&e);
                    problem.set_visible(true);
                }
            }
        });
    });
    group
}

/// Get a setup from somewhere else, and keep it: what's reviewed is what gets
/// installed, even if it changes there meanwhile.
fn fetched(from: &str) -> Result<Setup, String> {
    if !follow::is_remote(from) {
        return Err("That isn't an address. It looks like github.com/you/setup.".into());
    }
    let raw = follow::read(from).map_err(|e| format!("Couldn't get it: {e:#}."))?;
    let summary = manifest::describe::summary(&raw).map_err(|e| format!("It can't be installed: {e:#}."))?;
    let path = glib::user_runtime_dir().join("manifest-setup.json");
    std::fs::write(&path, raw).map_err(|e| format!("Couldn't keep it: {e}."))?;
    Ok(Setup { path, summary: Ok(summary) })
}

/// What a setup from somewhere else is, and what to do when it changes there.
fn fetched_page(nav: &adw::NavigationView, setup: &Setup, from: &str) -> adw::NavigationPage {
    let body = column();
    let title = setup.title();
    body.append(&heading(&title, "A setup can change anything on the computer it's installed on, so only use one from someone you trust."));
    let about = adw::PreferencesGroup::new();
    let Ok(summary) = &setup.summary else { return page(&title, "fetched", &body) };
    about.add(&info_row("From", from));
    let details = [("Author", summary.author.as_str()), ("About", summary.description.as_str())];
    for (name, text) in details.into_iter().filter(|(_, text)| !text.trim().is_empty()) {
        about.add(&info_row(name, text));
    }
    if let Some(desktop) = &summary.desktop {
        about.add(&info_row("Desktop", &desktop.name));
    }
    body.append(&about);

    let ways = [Updates::Ask, Updates::Auto, Updates::Off];
    let when = adw::ComboRow::builder()
        .title("When it changes there")
        .model(&gtk::StringList::new(&["Tell me", "Install the changes", "Do nothing"]))
        .build();
    let says = |n: u32| match n {
        0 => "A notification says so, and you choose when to install it",
        1 => "By itself. Whoever can change it can then change this computer",
        _ => "This computer stays as it is",
    };
    when.set_subtitle(says(0));
    when.connect_selected_notify(move |row| row.set_subtitle(says(row.selected())));
    let can_follow = Follow::at(from, Updates::Ask).is_ok();
    if can_follow {
        let group = adw::PreferencesGroup::builder().title("Changes").build();
        group.add(&when);
        body.append(&group);
    }

    let parts = page_parts(&title, "fetched", &body);
    let next = continue_bar(&parts, "Continue");
    let (nav, path, from) = (nav.clone(), setup.path.clone(), from.to_string());
    let summary = summary.clone();
    next.connect_clicked(move |_| {
        let updates = ways[when.selected() as usize % ways.len()];
        let follow = Follow::at(&from, updates).ok().filter(|_| updates != Updates::Off);
        begin(&nav, &path, follow, &title, &summary);
    });
    parts.page
}

/// Go on with a setup: to what it's built on.
fn begin(nav: &adw::NavigationView, setup: &Path, follow: Option<Follow>, title: &str, summary: &Summary) {
    let choices = Choices {
        manifest: setup.to_path_buf(),
        base: None,
        moved: false,
        follow,
        answers: serde_json::Map::new(),
        disk: None,
        alongside: None,
        kept: Vec::new(),
        disk_changed: Default::default(),
        secure_boot: false,
        storage: Storage::default(),
        account: None,
        hostname: None,
        setup_hostname: summary.hostname.clone(),
        wifi: None,
        forget_wifi: Default::default(),
    };
    nav.push(&base_page(nav, title, summary, choices));
}

/// The distros the system can be built on. Those the setup can't be on are there
/// too, with why. Under them is what's different with the one that's chosen.
fn base_page(nav: &adw::NavigationView, title: &str, summary: &Summary, choices: Choices) -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        "Choose a base",
        "The distribution the system is built on: its kernel and most of its software come from there. It can't be changed later, but software from the others can be added.",
    ));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    body.append(&list);
    let changes = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    body.append(&changes);

    let fits = Rc::new(summary.bases.clone());
    // One it needs nothing changed for: what it's written for.
    let first = fits.iter().position(|f| f.problem.is_none() && f.changes.is_empty()).or_else(|| fits.iter().position(|f| f.problem.is_none()));
    let chosen = Rc::new(Cell::new(first));
    let show: Rc<dyn Fn()> = {
        let (fits, chosen, changes) = (fits.clone(), chosen.clone(), changes.clone());
        Rc::new(move || {
            while let Some(old) = changes.first_child() {
                changes.remove(&old);
            }
            let Some(fit) = chosen.get().map(|n| &fits[n]).filter(|f| f.base != Base::Arch || !f.changes.is_empty()) else { return };
            let group = adw::PreferencesGroup::builder().title(format!("This setup on {}", fit.name)).build();
            for change in &fit.changes {
                group.add(&info_row(&sentence(change), ""));
            }
            if fit.base != Base::Arch {
                group.add(&info_row("Without System Snapshots and new versions of manifest", NO_REPOSITORY));
            }
            changes.append(&group);
        })
    };
    let mut others: Option<gtk::CheckButton> = None;
    for (n, fit) in fits.iter().enumerate() {
        let about = fit.problem.as_ref().map_or_else(|| fit.about.to_string(), |p| format!("Not with this setup: {}", plain(p)));
        let row = info_row(&fit.name, &about);
        let radio = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
        radio.set_group(others.as_ref());
        others.get_or_insert_with(|| radio.clone());
        radio.set_active(first == Some(n));
        row.add_prefix(&radio);
        row.set_activatable_widget(Some(&radio));
        row.set_sensitive(fit.problem.is_none());
        let (chosen, show) = (chosen.clone(), show.clone());
        radio.connect_toggled(move |r| {
            if r.is_active() {
                chosen.set(Some(n));
                show();
            }
        });
        list.append(&row);
    }
    show();

    let parts = page_parts("Choose a base", "base", &body);
    let next = continue_bar(&parts, "Continue");
    next.set_sensitive(first.is_some());
    let (nav, title, survey) = (nav.clone(), title.to_string(), summary.survey.clone());
    next.connect_clicked(move |_| {
        let Some(n) = chosen.get() else { return };
        let mut choices = choices.clone();
        choices.base = Some(fits[n].clone());
        choices.moved = Some(n) != first;
        if survey.is_empty() {
            nav.push(&disk_page(&nav, choices, Vec::new()));
        } else {
            nav.push(&questions_page(&nav, &title, survey.clone(), choices));
        }
    });
    parts.page
}

/// Until Manifest OS's own packages come for the other bases too (HANDOFF.md):
/// assets/base.json has its repository, which is Arch's.
const NO_REPOSITORY: &str = "Those come from a package repository that's only for Arch so far. Everything else is updated";

/// What the engine says in a log, as text on a page.
fn plain(text: &str) -> String {
    text.replace('`', "")
}

/// [`plain`], from the middle of a line to one of its own.
fn sentence(text: &str) -> String {
    let text = plain(text);
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

fn setup_row(nav: &adw::NavigationView, setup: &Setup) -> adw::ActionRow {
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
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);
            let (nav, path, title, summary) = (nav.clone(), setup.path.clone(), setup.title(), s.clone());
            row.connect_activated(move |_| begin(&nav, &path, None, &title, &summary));
        }
        Err(e) => {
            row.set_subtitle(&glib::markup_escape_text(&format!("Can't be installed: {e}")));
            row.set_subtitle_lines(2);
            row.set_sensitive(false);
        }
    }
    row
}

// ---------------------------------------------------------------------------
// The setup's questions
// ---------------------------------------------------------------------------

use manifest::manifest::Question;
use manifest::survey;
use serde_json::{Map, Value};
use std::cell::Cell;

/// What the person has chosen so far: what becomes the install plan.
#[derive(Clone)]
struct Choices {
    manifest: PathBuf,
    /// What it's built on, once chosen, and whether that's another base than the
    /// one the setup is written for.
    base: Option<Fit>,
    moved: bool,
    /// The repository it's from, if the system is to follow that.
    follow: Option<Follow>,
    answers: Map<String, Value>,
    /// The disk to install to, once chosen.
    disk: Option<live::Disk>,
    /// Where on it, if what's there stays. Otherwise it's erased.
    alongside: Option<Alongside>,
    /// The other systems this computer goes on having.
    kept: Vec<String>,
    /// Set by an install that failed after changing the disk's partitions: the
    /// disk page looks at the disks again when it's next shown.
    disk_changed: Rc<Cell<bool>>,
    /// How it's laid out.
    storage: Storage,
    /// Whether it should start with Secure Boot on.
    secure_boot: bool,
    /// The person's account and the computer's name, once given.
    account: Option<manifest_os::plan::Account>,
    hostname: Option<String>,
    /// The setup's own computer name, to suggest.
    setup_hostname: Option<String>,
    /// The Wi-Fi network this computer is on, and whether the installed system is to
    /// go without it.
    wifi: Option<live::JoinedWifi>,
    forget_wifi: Rc<Cell<bool>>,
}

/// The setup's survey, drawn and checked by the engine's rules: questions
/// under their section headings, each asked only `when` earlier answers
/// match, recomputed as answers change (docs/installer-plan.md, D3 and D4).
fn questions_page(nav: &adw::NavigationView, setup: &str, questions: Vec<Question>, choices: Choices) -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        &format!("Set up {setup}"),
        "Your answers decide what's installed and how it's set up. Nothing changes on this computer until you start the install.",
    ));
    let form = Form::new(questions);
    for group in form.groups() {
        body.append(group);
    }
    let parts = page_parts("Questions", "questions", &body);
    let next = continue_bar(&parts, "Continue");
    let (nav, toasts) = (nav.clone(), parts.toasts.clone());
    next.connect_clicked(move |_| {
        let Some(answers) = form.checked() else {
            toast(&toasts, "Some answers need another look.");
            return;
        };
        let mut choices = choices.clone();
        choices.answers = answers;
        nav.push(&disk_page(&nav, choices, form.questions.clone()));
    });
    parts.page
}

// ---------------------------------------------------------------------------
// The disk
// ---------------------------------------------------------------------------

/// Choose the disk to install to, and whether what's on it stays. Nothing
/// happens to it until the install starts, after the review page.
fn disk_page(nav: &adw::NavigationView, choices: Choices, questions: Vec<Question>) -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        "Choose a disk",
        "Manifest OS can take a whole disk, or go beside the system that's on it. Nothing changes until you start the install, after reviewing it.",
    ));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    body.append(&list);
    let place = Rc::new(PlaceRows::new());
    body.append(&place.group);
    let warning = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    warning.add_css_class("warning");
    body.append(&warning);

    // What the setup would like, with these answers. One that can't be read says
    // so on the review page.
    let wants = std::fs::read_to_string(&choices.manifest)
        .ok()
        .and_then(|raw| manifest_os::plan::wanted(&raw, &choices.answers).ok())
        .unwrap_or_default();
    let layout = Rc::new(LayoutRows::new(wants));
    body.append(&layout.group);
    let secure = secure_boot_row(choices.secure_boot);
    if manifest_os::installer::is_uefi() {
        let group = adw::PreferencesGroup::builder().title("Starting the computer").build();
        group.add(&secure);
        body.append(&group);
    }

    let parts = page_parts("Choose a disk", "disk", &body);
    let next = continue_bar(&parts, "Continue");
    let problem = problem_above(&next);
    next.set_sensitive(false);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Look for disks again"));
    parts.header.pack_end(&refresh);

    let picker = Rc::new(DiskPicker {
        list,
        warning,
        next: next.clone(),
        refresh: refresh.clone(),
        layout: layout.clone(),
        place,
        disks: Default::default(),
        chosen: Default::default(),
    });
    load_disks(picker.clone());
    let p = picker.clone();
    refresh.connect_clicked(move |_| load_disks(p.clone()));
    let (p, changed) = (picker.clone(), choices.disk_changed.clone());
    parts.page.connect_showing(move |_| {
        if changed.take() {
            load_disks(p.clone());
        }
    });

    let nav = nav.clone();
    next.connect_clicked(move |_| {
        let Some(disk) = picker.chosen.borrow().clone() else { return };
        let Some(place) = picker.place.chosen() else { return };
        let found = layout.read().and_then(|storage| {
            let mut choices = choices.clone();
            choices.kept = live::systems_kept(&picker.disks.borrow(), &disk.path, place.is_some());
            choices.alongside = place;
            choices.storage = storage;
            choices.secure_boot = secure.is_active();
            match choices.plan().layout_problem(Some(&disk), manifest_os::installer::is_uefi()) {
                Some(problem) => Err(problem),
                None => {
                    choices.disk = Some(disk);
                    Ok(choices)
                }
            }
        });
        match found {
            Ok(choices) => {
                problem.set_visible(false);
                nav.push(&account_page(&nav, choices, questions.clone()));
            }
            Err(p) => {
                problem.set_text(&p);
                problem.set_visible(true);
            }
        }
    });
    parts.page
}

/// Whether to work with Secure Boot. If it's on now there's no choice: the
/// computer wouldn't start the system otherwise.
fn secure_boot_row(chosen: bool) -> adw::SwitchRow {
    let on = manifest::secureboot::on();
    let subtitle = if on {
        "It's on, so Manifest OS is set up for it. The first start asks you to approve a key, with a code you'll get here"
    } else {
        "It's off now. Choose this to turn it on later. The first start asks you to approve a key, with a code you'll get here"
    };
    let row = adw::SwitchRow::builder().title("Work with Secure Boot").subtitle(subtitle).active(on || chosen).sensitive(!on).build();
    row.set_subtitle_lines(0);
    row
}

/// The choices about the disk's layout. They start as the setup asks for. One that
/// doesn't gets a filesystem filling the disk, and nothing else.
struct LayoutRows {
    group: adw::PreferencesGroup,
    encrypt: adw::ExpanderRow,
    passphrase: adw::PasswordEntryRow,
    confirm: adw::PasswordEntryRow,
    home: adw::ExpanderRow,
    root_size: gtk::SpinButton,
    swap: adw::ExpanderRow,
    swap_size: gtk::SpinButton,
    filesystem: adw::ComboRow,
    filesystems: Vec<Filesystem>,
    /// Whether the person picked it. Until then it's what suits the disk.
    picked: Rc<Cell<bool>>,
    /// The sizes last filled in for the chosen disk, for the system and swap.
    suggested: std::cell::Cell<(u32, u32)>,
    /// What the setup would like.
    wants: Wanted,
}

impl LayoutRows {
    fn new(wants: Wanted) -> LayoutRows {
        let disk = &wants.disk;
        let option = |title: &str, subtitle: &str, on: bool| {
            adw::ExpanderRow::builder()
                .title(title)
                .subtitle(subtitle)
                .show_enable_switch(true)
                .enable_expansion(on)
                .expanded(on)
                .build()
        };
        let size = |title: &str, subtitle: &str, value: u32, min: u32| {
            let (row, number) = number_row(title, subtitle, f64::from(min), 100_000.0, 1.0);
            number.set_value(f64::from(value));
            (row, number)
        };
        let encrypt = option(
            "Encrypt the disk",
            "Your files can't be read without a passphrase, which you type each time the computer starts",
            disk.encrypted == Some(true),
        );
        let passphrase = adw::PasswordEntryRow::builder().title("Passphrase").build();
        let confirm = adw::PasswordEntryRow::builder().title("Confirm passphrase").build();
        let forget = adw::ActionRow::builder()
            .title("If you forget it, nothing on the disk can be recovered")
            .build();
        forget.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        encrypt.add_row(&passphrase);
        encrypt.add_row(&confirm);
        encrypt.add_row(&forget);

        let home = option("Separate /home", "Keeps your files on their own partition, apart from the system", disk.separate_home == Some(true));
        let (root_row, root_size) =
            size("Size of the system, in GB", "/home gets the rest", 80, storage::MIN_ROOT_GB);
        home.add_row(&root_row);

        let swap_wanted = disk.swap_gb.filter(|gb| *gb > 0);
        let swap = option("Swap partition", "More room when memory runs out. Compressed swap in memory is always on", swap_wanted.is_some());
        let (swap_row, swap_size) = size("Size of the swap partition, in GB", "", swap_wanted.unwrap_or(8), 1);
        swap.add_row(&swap_row);

        // btrfs needs UEFI (see manifest_os::storage), so BIOS isn't offered it.
        let mut filesystems = vec![Filesystem::Ext4];
        if manifest_os::installer::is_uefi() {
            filesystems.push(Filesystem::Btrfs);
        }
        filesystems.push(Filesystem::Xfs);
        let names: Vec<&str> = filesystems.iter().map(|f| f.name()).collect();
        let filesystem = adw::ComboRow::builder().title("Filesystem").model(&gtk::StringList::new(&names)).build();
        let describe = |f: Filesystem| match f {
            Filesystem::Ext4 => "Simple and proven. Works beside another system",
            Filesystem::Btrfs => "The boot menu can go back to before an update. Compresses files",
            Filesystem::Xfs => "Fast with large files. Can't be made smaller later",
        };
        filesystem.set_subtitle(describe(filesystems[0]));
        let picked = Rc::new(Cell::new(false));
        let (all, by_person) = (filesystems.clone(), picked.clone());
        filesystem.connect_selected_notify(move |row| {
            row.set_subtitle(all.get(row.selected() as usize).map(|f| describe(*f)).unwrap_or_default());
            by_person.set(true);
        });

        let group = adw::PreferencesGroup::builder().title("Layout").build();
        let asks = disk.asks();
        if !asks.is_empty() {
            group.set_description(Some(&format!("This setup asks for {}. You can change it.", in_words(&asks))));
        }
        group.add(&encrypt);
        group.add(&home);
        group.add(&swap);
        group.add(&filesystem);
        // A size the setup asks for isn't a suggestion: 0 matches none.
        let suggested = std::cell::Cell::new((80, swap_wanted.map_or(8, |_| 0)));
        LayoutRows { group, encrypt, passphrase, confirm, home, root_size, swap, swap_size, filesystem, filesystems, picked, suggested, wants }
    }

    /// Fill in sizes that suit a disk, except where the person has set one.
    fn suggest(&self, disk_bytes: u64) {
        let (root, swap) = self.suggested.get();
        let fitting = Storage::suggested_sizes(disk_bytes);
        if self.root_size.value() as u32 == root {
            self.root_size.set_value(f64::from(fitting.0));
        }
        if self.swap_size.value() as u32 == swap {
            self.swap_size.set_value(f64::from(fitting.1));
        }
        self.suggested.set((if root == 0 { 0 } else { fitting.0 }, if swap == 0 { 0 } else { fitting.1 }));
    }

    /// Show the filesystem that fits what's chosen above, unless the person
    /// picked one.
    fn suggest_filesystem(&self, uefi: bool, kept: bool) {
        if self.picked.get() {
            return;
        }
        let suits = Storage::fitting_filesystem(uefi, kept, &self.wants);
        if let Some(n) = self.filesystems.iter().position(|f| *f == suits) {
            self.filesystem.set_selected(n as u32);
        }
        self.picked.set(false);
    }

    /// What's chosen, or why it can't be used. Sizes are checked against the
    /// disk by `Storage::problem`.
    fn read(&self) -> Result<Storage, String> {
        let passphrase = if self.encrypt.enables_expansion() {
            let typed = self.passphrase.text().to_string();
            let problem = storage::passphrase_problem(&typed)
                .map(|p| (&self.passphrase, p))
                .or_else(|| (typed != self.confirm.text()).then(|| (&self.confirm, "The passphrases don't match.".to_string())));
            if let Some((row, message)) = problem {
                self.encrypt.set_expanded(true);
                row.grab_focus();
                return Err(message);
            }
            Some(typed)
        } else {
            None
        };
        Ok(Storage {
            filesystem: self.filesystems.get(self.filesystem.selected() as usize).copied(),
            passphrase,
            root_gb: self.home.enables_expansion().then(|| self.root_size.value() as u32),
            swap_gb: self.swap.enables_expansion().then(|| self.swap_size.value() as u32),
            settled: true,
        })
    }
}

/// "a", "a and b", "a, b and c".
fn in_words(items: &[String]) -> String {
    match items {
        [first @ .., b, c] if !first.is_empty() => format!("{}, {b} and {c}", first.join(", ")),
        _ => items.join(" and "),
    }
}

/// What happens to what's on the chosen disk: erased, or kept with Manifest OS
/// beside it. Not shown for a disk where there's nothing to keep.
struct PlaceRows {
    group: adw::PreferencesGroup,
    rows: std::cell::RefCell<Vec<PlaceRow>>,
    size_row: adw::ActionRow,
    size: gtk::SpinButton,
}

struct PlaceRow {
    row: adw::ActionRow,
    check: gtk::CheckButton,
    /// `None` erases the disk.
    room: Option<Room>,
}

impl PlaceRows {
    fn new() -> PlaceRows {
        let (size_row, size) = number_row("Size of Manifest OS, in GB", "", f64::from(alongside::MIN_GB), 100_000.0, 1.0);
        let group = adw::PreferencesGroup::builder().title("What's on it now").visible(false).build();
        PlaceRows { group, rows: Default::default(), size_row, size }
    }

    /// Offer what `disk` allows. A disk with a system that could stay has
    /// nothing chosen: whether to erase that is no default's to say.
    fn offer(self: &Rc<Self>, disk: Option<&live::Disk>, picker: &Rc<DiskPicker>) {
        for old in self.rows.borrow_mut().drain(..) {
            self.group.remove(&old.row);
        }
        if self.size_row.parent().is_some() {
            self.group.remove(&self.size_row);
        }
        let Some(disk) = disk else {
            self.group.set_visible(false);
            return;
        };
        let mut offers: Vec<(String, String, Option<Room>)> = disk
            .room
            .iter()
            .map(|r| match &r.shrink {
                Some(_) => (
                    format!("Keep {}", r.holds),
                    format!("Its drive gets smaller, by up to {}, and Manifest OS goes beside it", live::human_size(r.most_bytes)),
                    Some(r.clone()),
                ),
                None => (
                    "Use the free space".to_string(),
                    format!("{} is free. Everything on the disk stays", live::human_size(r.most_bytes)),
                    Some(r.clone()),
                ),
            })
            .collect();
        offers.push(("Erase the whole disk".to_string(), erase_warning(disk), None));

        let mut rows = self.rows.borrow_mut();
        let mut first: Option<gtk::CheckButton> = None;
        for (title, subtitle, room) in offers {
            let row = info_row(&title, &subtitle);
            let check = gtk::CheckButton::builder().valign(gtk::Align::Center).build();
            check.set_group(first.as_ref());
            first.get_or_insert_with(|| check.clone());
            row.add_suffix(&check);
            row.set_activatable_widget(Some(&check));
            let (me, picker) = (Rc::downgrade(self), Rc::downgrade(picker));
            let most = room.as_ref().filter(|r| r.shrink.is_some()).map(|r| r.most_bytes);
            check.connect_toggled(move |c| {
                let (Some(me), Some(picker), true) = (me.upgrade(), picker.upgrade(), c.is_active()) else { return };
                me.size_row.set_visible(most.is_some());
                if let Some(most) = most {
                    let most = (most / 1_000_000_000) as f64;
                    me.size.set_range(f64::from(alongside::MIN_GB), most);
                    me.size.set_value((most / 2.0).floor());
                    me.size_row.set_subtitle(&format!("Up to {most}. The rest stays with the other system"));
                }
                picker.placed();
            });
            self.group.add(&row);
            rows.push(PlaceRow { row, check, room });
        }
        if let Some(why) = disk.no_room.as_ref().filter(|_| !disk.systems.is_empty()) {
            let row = info_row(&format!("Keep {}", disk.systems.join(" and ")), why);
            row.set_sensitive(false);
            self.group.add(&row);
            // Never chosen: there's nothing to keep it by.
            rows.push(PlaceRow { row, check: gtk::CheckButton::new(), room: None });
        }
        self.group.add(&self.size_row);
        self.size_row.set_visible(false);
        self.group.set_visible(!disk.room.is_empty() || disk.no_room.as_ref().is_some_and(|_| !disk.systems.is_empty()));
        let erase = rows.iter().find(|r| r.room.is_none()).map(|r| r.check.clone());
        drop(rows);
        if disk.room.is_empty() || disk.systems.is_empty() {
            if let Some(erase) = erase {
                erase.set_active(true);
            }
        }
    }

    /// What's chosen, if anything is: `Some(None)` erases the disk.
    fn chosen(&self) -> Option<Option<Alongside>> {
        let rows = self.rows.borrow();
        let row = rows.iter().find(|r| r.check.is_active())?;
        Some(row.room.as_ref().map(|room| Alongside {
            shrink: room.shrink.clone(),
            gb: room.shrink.is_some().then(|| self.size.value() as u32),
        }))
    }
}

struct DiskPicker {
    list: gtk::ListBox,
    /// What will be lost, or what's at risk, once that's chosen.
    warning: gtk::Label,
    next: gtk::Button,
    refresh: gtk::Button,
    layout: Rc<LayoutRows>,
    place: Rc<PlaceRows>,
    disks: std::cell::RefCell<Vec<live::Disk>>,
    chosen: std::cell::RefCell<Option<live::Disk>>,
}

impl DiskPicker {
    fn choose(self: &Rc<Self>, disk: Option<live::Disk>) {
        *self.chosen.borrow_mut() = disk.clone();
        self.place.offer(disk.as_ref(), self);
        self.placed();
    }

    /// Bring the rest of the page in line with the disk and what happens to it.
    fn placed(&self) {
        let chosen = self.chosen.borrow();
        let place = chosen.as_ref().and_then(|d| Some((d, self.place.chosen()?)));
        self.next.set_sensitive(place.is_some());
        self.warning.set_visible(place.is_some());
        if let Some((disk, beside)) = place {
            let bytes = beside.as_ref().and_then(|b| b.bytes(disk).ok()).unwrap_or(disk.size_bytes);
            self.layout.suggest(bytes);
            let kept = !live::systems_kept(&self.disks.borrow(), &disk.path, beside.is_some()).is_empty();
            let uefi = manifest_os::installer::is_uefi();
            self.layout.suggest_filesystem(uefi, beside.is_some() || kept);
            self.warning.set_text(&match beside {
                Some(_) => KEEP_WARNING.to_string(),
                None => erase_warning(disk),
            });
        }
    }
}

const KEEP_WARNING: &str =
    "What's on the disk stays. Still, copy anything you can't lose somewhere else first: changing a disk's partitions is never without risk.";

/// What happens to the disk, for the review: "Windows stays, 80 GB smaller…"
fn keep_summary(disk: &live::Disk, beside: &Alongside) -> String {
    let holds = disk.room.iter().find(|r| r.shrink == beside.shrink).map(|r| r.holds.as_str()).unwrap_or_default();
    match beside.gb {
        Some(gb) => format!("{holds} stays, and its drive gets {gb} GB smaller. Manifest OS goes in that room."),
        None => "Everything on it stays. Manifest OS goes in the free space.".to_string(),
    }
}

/// The plain statement of what's lost: "Everything on Samsung SSD 980
/// (500 GB) will be erased, including Windows."
fn erase_warning(disk: &live::Disk) -> String {
    let title = disk.title();
    match disk.systems.as_slice() {
        [] if disk.partitions.is_empty() => format!("{title} will be erased."),
        [] => format!("Everything on {title} will be erased."),
        [one] => format!("Everything on {title} will be erased, including {one}."),
        [rest @ .., last] => format!("Everything on {title} will be erased, including {} and {last}.", rest.join(", ")),
    }
}

/// What's on a disk now, in a line: "Windows · 4 partitions", "Empty".
fn disk_contents(disk: &live::Disk) -> String {
    let parts = match disk.partitions.len() {
        0 => return "Empty".to_string(),
        1 => "1 partition".to_string(),
        n => format!("{n} partitions"),
    };
    if disk.systems.is_empty() {
        let labels: Vec<&str> = disk.partitions.iter().map(|p| p.label.as_str()).collect();
        format!("{parts}: {}", labels.join(", "))
    } else {
        format!("{} · {parts}", disk.systems.join(", "))
    }
}

fn load_disks(picker: Rc<DiskPicker>) {
    picker.choose(None);
    picker.refresh.set_sensitive(false);
    while let Some(row) = picker.list.row_at_index(0) {
        picker.list.remove(&row);
    }
    let looking = adw::ActionRow::builder().title("Looking for disks…").build();
    looking.add_suffix(&gtk::Spinner::builder().spinning(true).build());
    picker.list.append(&looking);
    background(live::disks, move |found| {
        picker.list.remove(&looking);
        picker.refresh.set_sensitive(true);
        let disks = match found {
            Ok(d) => d,
            Err(e) => {
                let row = adw::ActionRow::builder()
                    .title("Couldn't list the disks")
                    .subtitle(glib::markup_escape_text(&format!("{e:#}")))
                    .build();
                picker.list.append(&row);
                return;
            }
        };
        if disks.is_empty() {
            let row = adw::ActionRow::builder()
                .title("No disks found")
                .subtitle(format!("Connect a disk of at least {}, then look again.", live::human_size(live::MIN_DISK_BYTES)))
                .build();
            picker.list.append(&row);
            return;
        }
        *picker.disks.borrow_mut() = disks.clone();
        let usable = disks.iter().filter(|d| d.problem.is_none()).count();
        let mut group: Option<gtk::CheckButton> = None;
        for disk in disks {
            let row = disk_row(&picker, &disk, &mut group);
            picker.list.append(&row);
            // One disk to choose from: it's chosen.
            if usable == 1 && disk.problem.is_none() {
                if let Some(check) = &group {
                    check.set_active(true);
                }
            }
        }
    });
}

fn disk_row(picker: &Rc<DiskPicker>, disk: &live::Disk, group: &mut Option<gtk::CheckButton>) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(&disk.title())).build();
    let external = disk.removable || disk.transport == "usb";
    row.add_prefix(&gtk::Image::from_icon_name(if external { "drive-removable-media-symbolic" } else { "drive-harddisk-symbolic" }));
    if let Some(problem) = &disk.problem {
        row.set_subtitle(&glib::markup_escape_text(&format!("Can't be used: {problem}")));
        row.set_sensitive(false);
        return row;
    }
    row.set_subtitle(&glib::markup_escape_text(&disk_contents(disk)));
    if external {
        let tag = gtk::Label::new(Some("External"));
        tag.add_css_class("dim-label");
        row.add_suffix(&tag);
    }
    let check = gtk::CheckButton::new();
    check.set_valign(gtk::Align::Center);
    match group {
        Some(first) => check.set_group(Some(first)),
        None => *group = Some(check.clone()),
    }
    row.add_suffix(&check);
    row.set_activatable_widget(Some(&check));
    let (picker, disk) = (picker.clone(), disk.clone());
    check.connect_toggled(move |c| {
        if c.is_active() {
            picker.choose(Some(disk.clone()));
        }
    });
    // The newest check is the one the caller selects for a lone disk.
    *group = Some(check);
    row
}

// ---------------------------------------------------------------------------
// The account
// ---------------------------------------------------------------------------

/// The person's account and the computer's name. The account administers
/// the system (sudo); root is locked (docs/installer-plan.md, D7). The
/// checks are `manifest_os::plan`'s, the same `provision` uses.
fn account_page(nav: &adw::NavigationView, choices: Choices, questions: Vec<Question>) -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        "Your account",
        "You sign in with this account. It can install software and change the system's settings.",
    ));

    let entry = |title: &str| adw::EntryRow::builder().title(title).build();
    let full_name = entry("Full name");
    let username = entry("Username");
    let password: adw::EntryRow = adw::PasswordEntryRow::builder().title("Password").build().upcast();
    let confirm: adw::EntryRow = adw::PasswordEntryRow::builder().title("Confirm password").build().upcast();
    let hostname = entry("Computer name");

    let person = adw::PreferencesGroup::new();
    for r in [&full_name, &username, &password, &confirm] {
        person.add(r);
    }
    let computer = adw::PreferencesGroup::builder()
        .title("This computer")
        .description("How it's known on the network.")
        .build();
    computer.add(&hostname);
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    problem.add_css_class("error");
    body.append(&person);
    body.append(&computer);
    body.append(&problem);

    // Filled in from the full name until edited by hand.
    let username_typed = Rc::new(Cell::new(false));
    let hostname_typed = Rc::new(Cell::new(false));
    let suggest_hostname = {
        let setup = choices.setup_hostname.clone();
        move |user: &str| match &setup {
            Some(h) => h.clone(),
            None if user.is_empty() => "manifest-os".to_string(),
            None => format!("{user}-pc"),
        }
    };
    hostname.set_text(&suggest_hostname(""));
    if let Some(acct) = &choices.account {
        full_name.set_text(acct.full_name.as_deref().unwrap_or_default());
        username.set_text(&acct.username);
        username_typed.set(true);
    }
    if let Some(h) = &choices.hostname {
        hostname.set_text(h);
        hostname_typed.set(true);
    }

    {
        let (username, hostname, ut, ht) = (username.clone(), hostname.clone(), username_typed.clone(), hostname_typed.clone());
        let suggest = suggest_hostname.clone();
        full_name.connect_changed(move |f| {
            if !ut.get() {
                let user = manifest_os::plan::username_for(&f.text());
                username.set_text(&user);
                if !ht.get() {
                    hostname.set_text(&suggest(&user));
                }
            }
        });
    }
    // A change the page made itself (above) runs these too, while the
    // person's focus is elsewhere: only a change typed into the row counts.
    for (row, typed) in [(&username, &username_typed), (&hostname, &hostname_typed)] {
        let typed = typed.clone();
        row.connect_changed(move |r| {
            if r.has_focus() || r.focus_child().is_some() {
                typed.set(true);
            }
        });
    }

    let parts = page_parts("Your account", "account", &body);
    let next = continue_bar(&parts, "Continue");
    let nav = nav.clone();
    next.connect_clicked(move |_| {
        for r in [&username, &password, &confirm, &hostname] {
            r.remove_css_class("error");
        }
        let (user, pass, again, host) = (username.text(), password.text(), confirm.text(), hostname.text());
        let found = if let Some(p) = manifest_os::plan::username_problem(&user) {
            Some((&username, p))
        } else if pass.is_empty() {
            Some((&password, "Choose a password.".to_string()))
        } else if pass != again {
            Some((&confirm, "The passwords don't match.".to_string()))
        } else {
            manifest_os::plan::hostname_problem(&host).map(|p| (&hostname, p))
        };
        if let Some((row, message)) = found {
            row.add_css_class("error");
            row.grab_focus();
            problem.set_text(&message);
            problem.set_visible(true);
            return;
        }
        problem.set_visible(false);
        let mut choices = choices.clone();
        let full = full_name.text().trim().to_string();
        choices.account = Some(manifest_os::plan::Account {
            username: user.to_string(),
            password: pass.to_string(),
            full_name: (!full.is_empty()).then_some(full),
        });
        choices.hostname = Some(host.trim().to_string());
        nav.push(&review_page(&nav, choices, questions.clone()));
    });
    parts.page
}

// ---------------------------------------------------------------------------
// Review
// ---------------------------------------------------------------------------

/// The plan the review page writes and `provision` reads. It holds the
/// password, so it's readable only by root and deleted when the install ends.
const PLAN_FILE: &str = "/run/manifest-os/plan.json";
const MASK: &str = "••••••";

impl Choices {
    /// Whether Manifest OS's boot menu can list the systems that stay: only
    /// GRUB can, which not every system starts with.
    fn menu_lists_others(&self) -> bool {
        let installed = std::fs::read_to_string(&self.manifest).ok().and_then(|raw| self.plan().installed_manifest(&raw, &self.kept).ok());
        !manifest_os::installer::is_uefi() || installed.is_none_or(|m| m["boot"]["loader"] == "grub")
    }

    fn plan(&self) -> manifest_os::plan::InstallPlan {
        manifest_os::plan::InstallPlan {
            disk: self.disk.as_ref().map(|d| d.path.clone()).unwrap_or_default(),
            alongside: self.alongside.clone(),
            storage: self.storage.clone(),
            manifest: self.manifest.to_string_lossy().into_owned(),
            base: self.base.as_ref().filter(|_| self.moved).map(|f| Spec { distro: f.base, ..Spec::default() }),
            account: self.account.clone(),
            hostname: self.hostname.clone(),
            answers: self.answers.clone(),
            // Off here isn't a no to a setup that asks for it.
            secure_boot: self.secure_boot.then_some(true),
            mirror: None,
            follow: self.follow.clone(),
            keep_wifi: self.forget_wifi.get().then_some(false),
        }
    }
}

/// The manifest as it will be installed (docs/installer-plan.md, D8), with
/// the passwords and every `secret` answer hidden.
fn shown_manifest(choices: &Choices, questions: &[Question]) -> Result<String, String> {
    let raw = std::fs::read_to_string(&choices.manifest)
        .map_err(|e| format!("Can't read {}: {e}", choices.manifest.display()))?;
    let mut m = choices.plan().installed_manifest(&raw, &choices.kept).map_err(|e| format!("{e:#}"))?;
    choices.plan().write_wifi_into(&mut m, choices.wifi.as_ref());
    for at in ["/users", "/network/wifi"] {
        for u in m.pointer_mut(at).and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
            if u.contains_key("password") {
                u.insert("password".into(), MASK.into());
            }
        }
    }
    for q in questions.iter().filter(|q| q.qtype == "secret") {
        if let Some(Value::String(secret)) = choices.answers.get(&q.id).filter(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
            mask_strings(&mut m, secret);
        }
    }
    Ok(serde_json::to_string_pretty(&m).unwrap_or_default())
}

/// Whether the engine would still say this of the manifest that's installed, which
/// the setup alone gave a reason to.
fn still_warned(installed: Option<&str>, warning: &str) -> bool {
    let installed = installed.and_then(|text| manifest::manifest::Manifest::from_str(text).ok());
    installed.is_none_or(|m| manifest::advice::warnings(&m).iter().any(|w| w == warning))
}

fn mask_strings(v: &mut Value, secret: &str) {
    match v {
        Value::String(s) if s.contains(secret) => *s = s.replace(secret, MASK),
        Value::Array(a) => a.iter_mut().for_each(|v| mask_strings(v, secret)),
        Value::Object(o) => o.values_mut().for_each(|v| mask_strings(v, secret)),
        _ => {}
    }
}

/// An answer as the review shows it.
fn answer_text(q: &Question, v: &Value) -> String {
    match v {
        _ if q.qtype == "secret" => MASK.to_string(),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        Value::Array(items) if items.is_empty() => "None".into(),
        Value::Array(items) => items.iter().map(value_text).collect::<Vec<_>>().join(", "),
        other => value_text(other),
    }
}

/// Everything chosen, and the manifest that will be installed. The button
/// erases the disk: once the install starts it can't be stopped (D9), and
/// the page says so first.
fn review_page(nav: &adw::NavigationView, mut choices: Choices, questions: Vec<Question>) -> adw::NavigationPage {
    choices.wifi = live::joined_wifi();
    let shown = shown_manifest(&choices, &questions);
    let body = column();
    body.append(&heading("Review", "Check what will be installed. Nothing has been changed yet."));

    let summary = std::fs::read_to_string(&choices.manifest).ok().and_then(|raw| manifest::describe::summary(&raw).ok());
    let stem = choices.manifest.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let setup_name = summary.as_ref().map(|s| s.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or(stem);

    let setup = adw::PreferencesGroup::builder().title("Setup").build();
    setup.add(&info_row(&setup_name, summary.as_ref().map(|s| s.description.as_str()).unwrap_or_default()));
    // What the choices take care of is only said while they do.
    let mut warned: Vec<(String, adw::ActionRow)> = Vec::new();
    for w in summary.iter().flat_map(|s| &s.warnings) {
        let row = info_row("Before you install", w);
        row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        row.set_visible(still_warned(shown.as_deref().ok(), w));
        setup.add(&row);
        warned.push((w.clone(), row));
    }
    if let Some(base) = &choices.base {
        let changes: Vec<String> = base.changes.iter().map(|c| sentence(c) + ".").collect();
        setup.add(&info_row(&format!("Built on {}", base.name), &changes.join(" ")));
    }
    if let Some(follow) = &choices.follow {
        let how = match follow.updates {
            Updates::Auto => "Changes made there are installed by themselves.",
            _ => "You're told when it changes there.",
        };
        setup.add(&info_row(&format!("From {}", follow.source), how));
    }
    body.append(&setup);

    let disk_title = choices.disk.as_ref().map(|d| d.title()).unwrap_or_default();
    if let Some(d) = &choices.disk {
        let group = adw::PreferencesGroup::builder().title("Disk").build();
        let row = info_row(&d.title(), &choices.alongside.as_ref().map_or_else(|| erase_warning(d), |b| keep_summary(d, b)));
        row.add_prefix(&gtk::Image::from_icon_name("drive-harddisk-symbolic"));
        group.add(&row);
        group.add(&info_row("Layout", &choices.plan().storage.summary()));
        if choices.alongside.is_some() {
            let row = info_row("Before you install", KEEP_WARNING);
            row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            group.add(&row);
        }
        if !choices.kept.is_empty() {
            let others = choices.kept.join(", ");
            let how = if choices.menu_lists_others() {
                format!("A menu lets you choose between Manifest OS and {others}.")
            } else {
                format!("Manifest OS's menu can't list {others}. Choose that in the computer's own boot menu.")
            };
            group.add(&info_row("Starting the computer", &how));
        }
        if choices.secure_boot {
            group.add(&info_row("Secure Boot", "The first start shows a blue screen that asks for a code. You'll get the code here when the install is done."));
        }
        body.append(&group);
    }

    if let Some(a) = &choices.account {
        let group = adw::PreferencesGroup::builder().title("Account").build();
        let who = a.full_name.clone().unwrap_or_else(|| a.username.clone());
        group.add(&info_row(&who, &format!("Username {}. Can administer the system; root is locked.", a.username)));
        if let Some(h) = &choices.hostname {
            group.add(&info_row("Computer name", h));
        }
        body.append(&group);
    }

    let keep_wifi = choices.wifi.as_ref().map(|joined| {
        let group = adw::PreferencesGroup::builder().title("Wi-Fi").build();
        let row = adw::SwitchRow::builder().title(format!("Join {} by itself", joined.ssid)).use_markup(false).build();
        match &joined.entry {
            Ok(_) => {
                row.set_subtitle("The installed system gets this network and its password, so you don't have to join it again.");
                row.set_active(!choices.forget_wifi.get());
            }
            Err(why) => {
                row.set_subtitle(&format!("Not possible: {why}. Join it again on the installed system."));
                row.set_sensitive(false);
            }
        }
        group.add(&row);
        body.append(&group);
        row
    });

    let asked = survey::asked(&questions, &choices.answers);
    let answered: Vec<(&Question, &Value)> = questions
        .iter()
        .zip(asked)
        .filter(|(_, asked)| *asked)
        .filter_map(|(q, _)| choices.answers.get(&q.id).map(|v| (q, v)))
        .collect();
    if !answered.is_empty() {
        let group = adw::PreferencesGroup::builder().title("Your answers").build();
        for (q, v) in answered {
            group.add(&info_row(&q.label, &answer_text(q, v)));
        }
        body.append(&group);
    }

    match &shown {
        Ok(text) => {
            let json = gtk::Label::builder().label(text).xalign(0.0).yalign(0.0).selectable(true).build();
            json.add_css_class("monospace");
            json.set_margin_top(12);
            json.set_margin_bottom(12);
            json.set_margin_start(12);
            json.set_margin_end(12);
            let scroller = gtk::ScrolledWindow::builder().min_content_height(320).max_content_height(480).child(&json).build();
            scroller.add_css_class("card");
            let expander = gtk::Expander::builder()
                .label("The manifest that will be installed")
                .child(&scroller)
                .build();
            body.append(&expander);
            if let Some(row) = keep_wifi {
                let (choices, questions) = (choices.clone(), questions.clone());
                row.connect_active_notify(move |row| {
                    choices.forget_wifi.set(!row.is_active());
                    let shown = shown_manifest(&choices, &questions).ok();
                    json.set_label(shown.as_deref().unwrap_or_default());
                    for (w, row) in &warned {
                        row.set_visible(still_warned(shown.as_deref(), w));
                    }
                });
            }
        }
        Err(e) => {
            let problem = gtk::Label::builder()
                .label(format!("This can't be installed yet: {e}"))
                .xalign(0.0)
                .wrap(true)
                .build();
            problem.add_css_class("error");
            body.append(&problem);
        }
    }
    let note = gtk::Label::builder()
        .label("Once the install starts it can't be stopped. It takes a few minutes and needs the internet.")
        .xalign(0.0)
        .wrap(true)
        .build();
    note.add_css_class("dim-label");
    body.append(&note);

    let parts = page_parts("Review", "review", &body);
    let install = continue_bar(
        &parts,
        &match &choices.alongside {
            Some(_) => format!("Install on {disk_title}"),
            None => format!("Erase {disk_title} and install"),
        },
    );
    install.remove_css_class("suggested-action");
    install.add_css_class("destructive-action");
    install.set_sensitive(shown.is_ok() && choices.disk.is_some());
    let (nav, toasts) = (nav.clone(), parts.toasts.clone());
    install.connect_clicked(move |_| match write_plan(&choices.plan()) {
        Ok(()) => nav.push(&installing_page(&nav, &setup_name, &choices)),
        Err(e) => toast(&toasts, &format!("Couldn't write the install plan: {e}")),
    });
    parts.page
}

fn write_plan(plan: &manifest_os::plan::InstallPlan) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all("/run/manifest-os")?;
    let mut f = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(PLAN_FILE)?;
    f.write_all(serde_json::to_string(plan)?.as_bytes())
}

// ---------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------

/// What the install sends the page, from the threads reading `provision`.
enum Progress {
    Event(Value),
    Log(String),
    Exited(Option<i32>),
}

/// How the install ended, once it has.
enum Outcome {
    Finished,
    Failed(String),
}

/// `manifest-os provision` with the plan, its progress events on a pipe as
/// fd 3 and its log on another (docs/installer-plan.md, D1). It runs with
/// `--no-reboot`: the done page restarts.
fn start_install(tx: std::sync::mpsc::Sender<Progress>) -> std::io::Result<()> {
    use std::io::{BufRead, Read};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (events_r, events_w) = std::io::pipe()?;
    let (log_r, log_w) = std::io::pipe()?;
    let bin = std::env::var_os("MANIFEST_OS_BIN").unwrap_or_else(|| "manifest-os".into());
    let mut cmd = std::process::Command::new(bin);
    cmd.args(["provision", "--plan", PLAN_FILE, "--events", "/dev/fd/3", "--no-reboot"])
        .stdin(std::process::Stdio::null())
        .stdout(log_w.try_clone()?)
        .stderr(log_w);
    let fd = events_w.as_raw_fd();
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            let ok = if fd == 3 {
                libc::fcntl(3, libc::F_SETFD, 0) >= 0
            } else {
                libc::dup2(fd, 3) >= 0
            };
            if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        });
    }
    let mut child = cmd.spawn()?;
    // The child has its own copies: without closing ours, the readers would
    // never see the end.
    drop(cmd);
    drop(events_w);

    let log_tx = tx.clone();
    std::thread::spawn(move || {
        let mut log_r = log_r;
        let mut buf = [0u8; 8192];
        while let Ok(n) = log_r.read(&mut buf) {
            if n == 0 || log_tx.send(Progress::Log(String::from_utf8_lossy(&buf[..n]).into_owned())).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(events_r).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let _ = tx.send(Progress::Event(v));
            }
        }
        let code = child.wait().ok().and_then(|s| s.code());
        let _ = tx.send(Progress::Exited(code));
    });
    Ok(())
}

/// One stage's row: a number while it waits, a spinner while it runs, a
/// check when done.
struct StageRow {
    row: adw::ActionRow,
    mark: gtk::Stack,
}

impl StageRow {
    fn new(index: usize, title: &str) -> StageRow {
        let mark = gtk::Stack::builder().width_request(24).build();
        let number = gtk::Label::new(Some(&index.to_string()));
        number.add_css_class("dim-label");
        mark.add_named(&number, Some("waiting"));
        mark.add_named(&gtk::Spinner::builder().spinning(true).build(), Some("running"));
        mark.add_named(&gtk::Image::from_icon_name("object-select-symbolic"), Some("done"));
        let failed = gtk::Image::from_icon_name("dialog-error-symbolic");
        failed.add_css_class("error");
        mark.add_named(&failed, Some("failed"));
        let row = adw::ActionRow::builder().title(title).use_markup(false).build();
        row.add_prefix(&mark);
        StageRow { row, mark }
    }

    fn set(&self, state: &str) {
        self.mark.set_visible_child_name(state);
        if state != "running" {
            self.row.set_subtitle("");
        }
    }
}

/// The install, drawn from `provision`'s events only (never its log): the
/// six stages, the current step, the time so far, and the log behind an
/// expander. No Back, and no cancel (D9).
fn installing_page(nav: &adw::NavigationView, setup: &str, choices: &Choices) -> adw::NavigationPage {
    let body = column();
    body.append(&heading("Installing", "This takes a few minutes. Keep the computer on and connected."));

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    let stages: Vec<StageRow> = manifest_os::events::STAGES
        .iter()
        .enumerate()
        .map(|(i, title)| StageRow::new(i + 1, title))
        .collect();
    for s in &stages {
        list.append(&s.row);
    }
    body.append(&list);

    let bar = gtk::ProgressBar::new();
    let elapsed = gtk::Label::builder().xalign(0.0).label("0:00").build();
    elapsed.add_css_class("dim-label");
    elapsed.add_css_class("numeric");
    body.append(&bar);
    body.append(&elapsed);

    let log = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    let end = log.buffer().create_mark(None, &log.buffer().end_iter(), false);
    let scroller = gtk::ScrolledWindow::builder().min_content_height(260).child(&log).build();
    scroller.add_css_class("card");
    body.append(&gtk::Expander::builder().label("Details").child(&scroller).build());

    let parts = page_parts("Installing", "installing", &body);
    parts.page.set_can_pop(false);
    parts.header.set_show_back_button(false);

    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(e) = start_install(tx) {
        let _ = std::fs::remove_file(PLAN_FILE);
        let (nav, choices) = (nav.clone(), choices.clone());
        let message = format!("The installer couldn't start: {e}");
        glib::idle_add_local_once(move || nav.push(&failed_page(&nav, &message, "", &saved_with_disk(&[], &choices, false))));
        return parts.page;
    }

    // Closing the window would leave the install running unseen: not while
    // it runs.
    let installing = Rc::new(Cell::new(true));
    if let Some(window) = nav.root().and_downcast::<gtk::Window>() {
        let installing = installing.clone();
        window.connect_close_request(move |_| {
            if installing.get() { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
    }

    let began = std::time::Instant::now();
    let mut outcome: Option<Outcome> = None;
    let mut current = 0usize;
    let mut tail = String::new();
    let mut saved: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut key_code: Option<String> = None;
    let (nav, setup, choices) = (nav.clone(), setup.to_string(), choices.clone());
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let secs = began.elapsed().as_secs();
        elapsed.set_label(&format!("{}:{:02}", secs / 60, secs % 60));
        while let Ok(message) = rx.try_recv() {
            match message {
                Progress::Log(text) => {
                    let text = text.replace("\r\n", "\n").replace('\r', "\n");
                    let buffer = log.buffer();
                    buffer.insert(&mut buffer.end_iter(), &text);
                    log.scroll_mark_onscreen(&end);
                    tail.push_str(&text);
                    if tail.len() > 64_000 {
                        let cut = tail.len() - 32_000;
                        let cut = (cut..tail.len()).find(|&i| tail.is_char_boundary(i)).unwrap_or(cut);
                        tail.drain(..cut);
                    }
                }
                Progress::Event(e) => match e["event"].as_str().unwrap_or_default() {
                    "stage" => {
                        let index = e["index"].as_u64().unwrap_or(1) as usize;
                        let total = e["total"].as_u64().unwrap_or(stages.len() as u64).max(1) as f64;
                        for (i, s) in stages.iter().enumerate() {
                            s.set(if i + 1 < index { "done" } else if i + 1 == index { "running" } else { "waiting" });
                        }
                        current = index;
                        bar.set_fraction((index - 1) as f64 / total);
                    }
                    "step" => {
                        if let Some(s) = current.checked_sub(1).and_then(|i| stages.get(i)) {
                            s.row.set_subtitle(e["title"].as_str().unwrap_or_default());
                        }
                    }
                    "warning" => warnings.push(e["message"].as_str().unwrap_or_default().to_string()),
                    "secure_boot" => key_code = e["code"].as_str().map(str::to_string),
                    "log_saved" => {
                        let (path, place) = (e["path"].as_str().unwrap_or_default(), e["place"].as_str().unwrap_or_default());
                        saved.push((place.to_string(), path.to_string()));
                    }
                    "finished" => {
                        stages.iter().for_each(|s| s.set("done"));
                        bar.set_fraction(1.0);
                        outcome = Some(Outcome::Finished);
                    }
                    "failed" => {
                        if let Some(s) = current.checked_sub(1).and_then(|i| stages.get(i)) {
                            s.set("failed");
                        }
                        outcome = Some(Outcome::Failed(e["message"].as_str().unwrap_or("The install failed.").to_string()));
                    }
                    _ => {}
                },
                Progress::Exited(code) => {
                    installing.set(false);
                    let _ = std::fs::remove_file(PLAN_FILE);
                    let touched = current >= 2;
                    let next = match outcome.take() {
                        Some(Outcome::Finished) if code == Some(0) => done_page(&setup, &choices.kept, choices.menu_lists_others(), key_code.as_deref(), &warnings),
                        Some(Outcome::Failed(message)) => {
                            failed_page(&nav, &message, &last_lines(&tail, 40), &saved_with_disk(&saved, &choices, touched))
                        }
                        _ => failed_page(
                            &nav,
                            &format!("The installer stopped without finishing (exit code {}).", code.map_or("none".into(), |c| c.to_string())),
                            &last_lines(&tail, 40),
                            &saved_with_disk(&saved, &choices, touched),
                        ),
                    };
                    nav.push(&next);
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
    parts.page
}

/// The log copies `provision` made, plus the disk it installed to, which
/// the failed page needs to save another copy without touching it.
struct Saved {
    copies: Vec<(String, String)>,
    disk: String,
    /// Whether the install got as far as the disk (stage 2).
    touched: bool,
    /// Set if it was going beside another system: to tell the disk page.
    beside: Option<Rc<Cell<bool>>>,
}

fn saved_with_disk(copies: &[(String, String)], choices: &Choices, touched: bool) -> Saved {
    Saved {
        copies: copies.to_vec(),
        disk: choices.disk.as_ref().map(|d| d.path.clone()).unwrap_or_default(),
        touched,
        beside: choices.alongside.as_ref().map(|_| choices.disk_changed.clone()),
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

// ---------------------------------------------------------------------------
// Done, or failed
// ---------------------------------------------------------------------------

/// `kept` are the systems that stayed, `listed` whether the boot menu has them, `code` what the first start asks for
/// ([`manifest::secureboot`]), and `warnings` what the install carried on
/// without, each saying what to do.
fn done_page(setup: &str, kept: &[String], listed: bool, code: Option<&str>, warnings: &[String]) -> adw::NavigationPage {
    let restart = pill("Restart", true);
    restart.connect_clicked(|b| {
        b.set_sensitive(false);
        background(manifest_os::installer::reboot, |_| {});
    });
    let status = adw::StatusPage::builder()
        .icon_name("object-select-symbolic")
        .title("Manifest OS is installed")
        .description(glib::markup_escape_text(&format!(
            "Remove the installation media, then restart to start using {setup}. The install log is kept in /var/log/manifest-install.log."
        )))
        .build();
    let below = gtk::Box::new(gtk::Orientation::Vertical, 24);
    if let Some(code) = code {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        list.add_css_class("boxed-list");
        // In two halves, which is easier to copy down. The screen takes only digits.
        let (a, b) = code.split_at_checked(4).unwrap_or((code, ""));
        let row = adw::ActionRow::builder()
            .title("Write this code down")
            .subtitle(
                "For Secure Boot, a blue screen shows first. Choose “Enroll MOK”, then “Continue”, then “Yes”, and type the code \
                 without the space. Nothing shows while you type. Then choose “Reboot”.",
            )
            .build();
        let number = gtk::Label::builder().label(format!("{a} {b}")).selectable(true).build();
        number.add_css_class("title-1");
        number.add_css_class("numeric");
        row.add_suffix(&number);
        list.append(&row);
        below.append(&list);
    }
    if !kept.is_empty() {
        let checks = if kept.iter().any(|s| s == "Windows") { " Windows may check its drive the first time it starts. Let it finish." } else { "" };
        let menu = if listed { "the menu that shows first" } else { "the computer's own boot menu" };
        let text = format!("To start {} instead, pick it from {menu}.{checks}", kept.join(" or "));
        let label = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
        below.append(&label);
    }
    if !warnings.is_empty() {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        list.add_css_class("boxed-list");
        for w in warnings {
            let row = adw::ActionRow::builder().title(w).use_markup(false).title_selectable(true).build();
            row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            list.append(&row);
        }
        below.append(&list);
    }
    below.append(&restart);
    status.set_child(Some(&below));
    let parts = page_parts("Installed", "done", &status);
    parts.page.set_can_pop(false);
    parts.header.set_show_back_button(false);
    parts.page
}

/// Where the log went, in a sentence.
fn saved_text(copies: &[(String, String)]) -> String {
    let usb: Vec<String> = copies
        .iter()
        .filter(|(place, _)| place == "usb")
        .map(|(_, path)| path.clone())
        .collect();
    if usb.is_empty() {
        "To keep the log, plug in a USB stick and save it.".to_string()
    } else {
        format!("A copy of the log is on your USB stick: {}.", usb.join(", "))
    }
}

/// The error, the end of the log, and where the log was saved (D10: on a
/// failure it's copied to every writable USB stick). Try again goes back to
/// the review page; the disk may be half-written, and the page says so. After
/// an install beside another system it goes back to the disk page instead: the
/// room is made by now, and the same plan would make it again.
fn failed_page(nav: &adw::NavigationView, message: &str, tail: &str, saved: &Saved) -> adw::NavigationPage {
    let body = column();
    let status = adw::StatusPage::builder()
        .icon_name("dialog-error-symbolic")
        .title("The install didn't finish")
        .description(glib::markup_escape_text(message))
        .build();
    body.append(&status);
    let note = |text: &str| {
        let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
        l.add_css_class("dim-label");
        l
    };
    let beside = saved.beside.clone().filter(|_| saved.touched);
    body.append(&note(if beside.is_some() {
        "What was on the disk is still there. If room was made for Manifest OS, it's free space now: choose that when you try again."
    } else if saved.touched {
        "The disk may be partly written. It won't start a working system until an install finishes."
    } else {
        "Nothing on the disk was changed."
    }));
    let where_label = note(&saved_text(&saved.copies));
    body.append(&where_label);

    if !tail.is_empty() {
        let text = gtk::Label::builder().label(tail).xalign(0.0).selectable(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build();
        text.add_css_class("monospace");
        text.set_margin_top(12);
        text.set_margin_bottom(12);
        text.set_margin_start(12);
        text.set_margin_end(12);
        let scroller = gtk::ScrolledWindow::builder().min_content_height(260).child(&text).build();
        scroller.add_css_class("card");
        body.append(&gtk::Expander::builder().label("The end of the log").child(&scroller).build());
    }

    let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
    let save = pill("Save the log to a USB stick", false);
    let again = pill("Try again", true);
    buttons.append(&save);
    buttons.append(&again);
    body.append(&buttons);

    let parts = page_parts("Not installed", "failed", &body);
    parts.page.set_can_pop(false);
    parts.header.set_show_back_button(false);

    let (toasts, disk) = (parts.toasts.clone(), saved.disk.clone());
    save.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (b, toasts, where_label, disk) = (b.clone(), toasts.clone(), where_label.clone(), disk.clone());
        background(
            move || {
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
                live::save_to_usb(Path::new(manifest_os::log::LOG), &format!("manifest-install-{stamp}.log"), &disk)
            },
            move |copies| {
                b.set_sensitive(true);
                if copies.is_empty() {
                    toast(&toasts, "No writable USB stick found. Plug one in and try again.");
                } else {
                    let copies: Vec<(String, String)> = copies.into_iter().map(|(_, path)| ("usb".to_string(), path)).collect();
                    where_label.set_label(&saved_text(&copies));
                    toast(&toasts, "Saved the log.");
                }
            },
        );
    });
    let nav = nav.clone();
    again.connect_clicked(move |_| match &beside {
        Some(changed) => {
            changed.set(true);
            nav.pop_to_tag("disk");
        }
        None => {
            nav.pop_to_tag("review");
        }
    });
    parts.page
}
