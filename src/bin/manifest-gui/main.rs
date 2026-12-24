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
use manifest_os::live;
use manifest::disk::Disk;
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

/// A row holding a number. Not an `adw::SpinRow`: as of libadwaita 1.10 that
/// one is missing from what a screen reader is given.
fn number_row(title: &str, subtitle: &str, min: f64, max: f64, step: f64) -> (adw::ActionRow, gtk::SpinButton) {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(title)).subtitle(glib::markup_escape_text(subtitle)).build();
    let number = gtk::SpinButton::with_range(min, max, step);
    number.set_valign(gtk::Align::Center);
    number.update_property(&[gtk::accessible::Property::Label(title)]);
    row.add_suffix(&number);
    row.set_activatable_widget(Some(&number));
    (row, number)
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
        return page("Choose a setup", "choose", &body);
    }

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    for setup in &setups {
        list.append(&setup_row(nav, setup));
    }
    body.append(&list);
    page("Choose a setup", "choose", &body)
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
            let (nav, path, title, survey) = (nav.clone(), setup.path.clone(), setup.title(), s.survey.clone());
            let setup_hostname = s.hostname.clone();
            row.connect_activated(move |_| {
                let choices = Choices {
                    manifest: path.clone(),
                    answers: serde_json::Map::new(),
                    disk: None,
                    alongside: None,
                    kept: Vec::new(),
                    disk_changed: Default::default(),
                    secure_boot: false,
                    storage: Storage::default(),
                    account: None,
                    hostname: None,
                    setup_hostname: setup_hostname.clone(),
                };
                if survey.is_empty() {
                    nav.push(&disk_page(&nav, choices, Vec::new()));
                } else {
                    nav.push(&questions_page(&nav, &title, survey.clone(), choices));
                }
            });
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
    for (group, _) in &form.groups {
        body.append(group);
    }
    let parts = page_parts("Questions", "questions", &body);
    let next = continue_bar(&parts, "Continue");
    let (nav, toasts) = (nav.clone(), parts.toasts.clone());
    next.connect_clicked(move |_| {
        let answers = form.asked_answers();
        let problems = survey::check_answers(&form.questions, &answers);
        for i in 0..form.items.len() {
            form.show_problem(i, None);
        }
        let mut first = None;
        for p in &problems {
            if let Some(i) = form.questions.iter().position(|q| q.id == p.id) {
                form.show_problem(i, Some(&p.message));
                first = first.or(Some(i));
            }
        }
        if let Some(i) = first {
            // Focusing the row scrolls it into view.
            form.items[i].row.grab_focus();
            toast(&toasts, "Some answers need another look.");
            return;
        }
        let mut choices = choices.clone();
        choices.answers = answers;
        nav.push(&disk_page(&nav, choices, form.questions.clone()));
    });
    parts.page
}

/// The questions on the page and what's drawn for each.
struct Form {
    questions: Vec<Question>,
    items: Vec<Item>,
    /// Each section's group and the questions in it.
    groups: Vec<(adw::PreferencesGroup, Vec<usize>)>,
}

/// One question's widgets.
struct Item {
    /// The question's row, hidden while the question isn't asked.
    row: gtk::Widget,
    /// The line under the row: its problem, if it has one, or else (for
    /// entries, which have no subtitle) its description.
    note: adw::PreferencesRow,
    note_label: gtk::Label,
    /// An entry, typed into: its problem shows once the person leaves it, not
    /// mid-word, and its description goes in the note.
    entry: bool,
    description: Option<String>,
    has_problem: Cell<bool>,
    /// The answer as the plan holds it (types kept), or `None` when empty.
    value: Box<dyn Fn() -> Option<Value>>,
}

#[derive(Clone, Copy)]
enum Change {
    /// The answer changed.
    Edited,
    /// The person left an entry.
    Left,
}

impl Form {
    fn new(questions: Vec<Question>) -> Rc<Form> {
        Rc::new_cyclic(|form: &std::rc::Weak<Form>| {
            let mut items = Vec::new();
            let mut groups: Vec<(adw::PreferencesGroup, Vec<usize>)> = Vec::new();
            let mut i = 0;
            for section in survey::sections(&questions) {
                let group = adw::PreferencesGroup::new();
                if let Some(title) = section.title {
                    group.set_title(&glib::markup_escape_text(title));
                }
                let mut members = Vec::new();
                for q in section.questions {
                    let form = form.clone();
                    let changed = Rc::new(move |change| {
                        if let Some(form) = form.upgrade() {
                            form.changed(i, change);
                        }
                    });
                    let item = question_row(q, changed);
                    group.add(&item.row);
                    group.add(&item.note);
                    items.push(item);
                    members.push(i);
                    i += 1;
                }
                groups.push((group, members));
            }
            let form = Form { questions, items, groups };
            for i in 0..form.items.len() {
                form.show_problem(i, None);
            }
            form.refresh();
            form
        })
    }

    /// Every answer given, asked or not.
    fn answers(&self) -> Map<String, Value> {
        self.questions
            .iter()
            .zip(&self.items)
            .filter_map(|(q, item)| (item.value)().map(|v| (q.id.clone(), v)))
            .collect()
    }

    /// The answers to the questions that are asked: what goes in the plan.
    fn asked_answers(&self) -> Map<String, Value> {
        let all = self.answers();
        let asked = survey::asked(&self.questions, &all);
        self.questions
            .iter()
            .zip(asked)
            .filter(|(_, shown)| *shown)
            .filter_map(|(q, _)| all.get(&q.id).map(|v| (q.id.clone(), v.clone())))
            .collect()
    }

    /// Show the questions that are asked, given the answers now, and hide
    /// the rest (and any section left empty).
    fn refresh(&self) {
        let asked = survey::asked(&self.questions, &self.answers());
        for (i, (item, shown)) in self.items.iter().zip(&asked).enumerate() {
            item.row.set_visible(*shown);
            if !shown && item.has_problem.get() {
                self.show_problem(i, None);
            }
            item.note.set_visible(*shown && !item.note_label.text().is_empty());
        }
        for (group, members) in &self.groups {
            group.set_visible(members.iter().any(|&i| asked[i]));
        }
    }

    fn changed(&self, i: usize, change: Change) {
        self.refresh();
        let item = &self.items[i];
        match change {
            Change::Edited if item.entry && !item.has_problem.get() => {}
            _ => self.check(i),
        }
    }

    /// Check one answer by the question's own rules. An empty answer isn't
    /// checked here: Continue says which required ones are missing.
    fn check(&self, i: usize) {
        let problem = (self.items[i].value)().and_then(|v| survey::check_answer(&self.questions[i], &v));
        self.show_problem(i, problem.as_deref());
    }

    fn show_problem(&self, i: usize, problem: Option<&str>) {
        let item = &self.items[i];
        item.has_problem.set(problem.is_some());
        let note = match problem {
            Some(p) => {
                item.note_label.remove_css_class("dim-label");
                item.note_label.add_css_class("error");
                p.to_string()
            }
            None => {
                item.note_label.remove_css_class("error");
                item.note_label.add_css_class("dim-label");
                if item.entry { item.description.clone().unwrap_or_default() } else { String::new() }
            }
        };
        if item.entry {
            if problem.is_some() { item.row.add_css_class("error") } else { item.row.remove_css_class("error") }
        }
        item.note_label.set_text(&note);
        item.note.set_visible(item.row.is_visible() && !note.is_empty());
    }
}

/// The widget for a question's type (docs/design.md), with its default
/// filled in. `changed` is told when the answer changes, or an entry is left.
fn question_row(q: &Question, changed: Rc<dyn Fn(Change)>) -> Item {
    let title = glib::markup_escape_text(&q.label);
    let description = q.description.clone().filter(|d| !d.trim().is_empty());
    let subtitle = description.as_deref().map(glib::markup_escape_text).unwrap_or_default();
    let default = q.default.clone();
    let default_text = default.as_ref().map(value_text);

    let (row, entry, value): (gtk::Widget, bool, Box<dyn Fn() -> Option<Value>>) = match q.qtype.as_str() {
        "boolean" => {
            let r = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
            r.set_active(matches!(default, Some(Value::Bool(true))) || default_text.as_deref() == Some("true"));
            let c = changed.clone();
            r.connect_active_notify(move |_| c(Change::Edited));
            let r2 = r.clone();
            (r.upcast(), false, Box::new(move || Some(Value::Bool(r2.is_active()))))
        }
        "select" => {
            let options = q.options.clone();
            let names: Vec<&str> = options.iter().map(String::as_str).collect();
            let r = adw::ComboRow::builder().title(title).subtitle(subtitle).model(&gtk::StringList::new(&names)).build();
            if let Some(at) = default_text.as_ref().and_then(|d| options.iter().position(|o| o == d)) {
                r.set_selected(at as u32);
            }
            // A long list (time zones, languages) is searched, not scrolled.
            if options.len() > 12 {
                // "dublin" finds Europe/Dublin. Set before the search is
                // turned on: the row's filter takes the mode it had then.
                r.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
                r.set_expression(Some(gtk::PropertyExpression::new(
                    gtk::StringObject::static_type(),
                    None::<&gtk::Expression>,
                    "string",
                )));
                r.set_enable_search(true);
            }
            let c = changed.clone();
            r.connect_selected_notify(move |_| c(Change::Edited));
            let r2 = r.clone();
            (r.upcast(), false, Box::new(move || options.get(r2.selected() as usize).map(|o| Value::String(o.clone()))))
        }
        "multiselect" => {
            let r = adw::ExpanderRow::builder().title(title).subtitle(subtitle).expanded(true).build();
            let picked: Vec<String> = match &default {
                Some(Value::Array(items)) => items.iter().map(value_text).collect(),
                Some(other) => value_text(other).split_whitespace().map(str::to_string).collect(),
                None => Vec::new(),
            };
            let mut switches = Vec::new();
            for option in &q.options {
                let s = adw::SwitchRow::builder().title(glib::markup_escape_text(option)).build();
                s.set_active(picked.contains(option));
                let c = changed.clone();
                s.connect_active_notify(move |_| c(Change::Edited));
                r.add_row(&s);
                switches.push((option.clone(), s));
            }
            let value = move || {
                let on: Vec<Value> =
                    switches.iter().filter(|(_, s)| s.is_active()).map(|(o, _)| Value::String(o.clone())).collect();
                (!on.is_empty()).then_some(Value::Array(on))
            };
            (r.upcast(), false, Box::new(value))
        }
        "number" => {
            let whole = match &default {
                Some(Value::Number(n)) => n.is_i64() || n.is_u64(),
                _ => true,
            } && q.min.is_none_or(|m| m.fract() == 0.0)
                && q.max.is_none_or(|m| m.fract() == 0.0);
            let (min, max) = (q.min.unwrap_or(-1e9), q.max.unwrap_or(1e9));
            let (row, r) = number_row(&q.label, description.as_deref().unwrap_or_default(), min, max, if whole { 1.0 } else { 0.1 });
            r.set_digits(if whole { 0 } else { 2 });
            let start = default_text.as_ref().and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
            r.set_value(start.clamp(min, max));
            let c = changed.clone();
            r.connect_value_notify(move |_| c(Change::Edited));
            let value = move || {
                let v = r.value();
                Some(if whole { Value::from(v.round() as i64) } else { serde_json::Number::from_f64(v).map(Value::Number)? })
            };
            (row.upcast(), false, Box::new(value))
        }
        "color" => {
            let r = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
            let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
            button.set_valign(gtk::Align::Center);
            if let Some(rgba) = default_text.as_ref().and_then(|d| gtk::gdk::RGBA::parse(d.as_str()).ok()) {
                button.set_rgba(&rgba);
            }
            r.add_suffix(&button);
            let c = changed.clone();
            button.connect_rgba_notify(move |_| c(Change::Edited));
            let value = move || {
                let c = button.rgba();
                let byte = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
                Some(Value::String(format!("#{:02x}{:02x}{:02x}", byte(c.red()), byte(c.green()), byte(c.blue()))))
            };
            (r.upcast(), false, Box::new(value))
        }
        // text, path, secret, and any type the engine adds later: typed in.
        other => {
            let r: adw::EntryRow = if other == "secret" {
                adw::PasswordEntryRow::builder().title(title).build().upcast()
            } else {
                adw::EntryRow::builder().title(title).build()
            };
            if let Some(d) = &default_text {
                r.set_text(d);
            }
            if other == "path" {
                let pick = gtk::Button::from_icon_name("document-open-symbolic");
                pick.set_valign(gtk::Align::Center);
                pick.add_css_class("flat");
                pick.set_tooltip_text(Some("Choose a file"));
                let r2 = r.clone();
                pick.connect_clicked(move |_| {
                    let r3 = r2.clone();
                    gtk::FileDialog::new().open(
                        r2.root().and_downcast_ref::<gtk::Window>(),
                        gtk::gio::Cancellable::NONE,
                        move |file| {
                            if let Some(path) = file.ok().and_then(|f| f.path()) {
                                r3.set_text(&path.to_string_lossy());
                            }
                        },
                    );
                });
                r.add_suffix(&pick);
            }
            let c = changed.clone();
            r.connect_changed(move |_| c(Change::Edited));
            let c = changed.clone();
            r.connect_entry_activated(move |_| c(Change::Left));
            let leave = gtk::EventControllerFocus::new();
            let c = changed.clone();
            leave.connect_leave(move |_| c(Change::Left));
            r.add_controller(leave);
            let r2 = r.clone();
            let value = move || {
                let t = r2.text();
                (!t.is_empty()).then(|| Value::String(t.to_string()))
            };
            (r.upcast(), true, Box::new(value))
        }
    };

    let note_label = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    note_label.add_css_class("caption");
    let note = adw::PreferencesRow::builder().child(&note_label).activatable(false).focusable(false).build();
    Item { row, note, note_label, entry, description, has_problem: Cell::new(false), value }
}

/// A JSON value as the text an entry shows.
fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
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
        .and_then(|raw| manifest::disk::wanted(&raw, &choices.answers).ok())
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
    wants: Disk,
}

impl LayoutRows {
    fn new(wants: Disk) -> LayoutRows {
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
            wants.encrypted == Some(true),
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

        let home = option("Separate /home", "Keeps your files on their own partition, apart from the system", wants.separate_home == Some(true));
        let (root_row, root_size) =
            size("Size of the system, in GB", "/home gets the rest", 80, storage::MIN_ROOT_GB);
        home.add_row(&root_row);

        let swap_wanted = wants.swap_gb.filter(|gb| *gb > 0);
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
        let asks = wants.asks();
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
    /// GRUB can, and btrfs doesn't start with it.
    fn menu_lists_others(&self) -> bool {
        self.plan().storage.kind() != Filesystem::Btrfs
    }

    fn plan(&self) -> manifest_os::plan::InstallPlan {
        manifest_os::plan::InstallPlan {
            disk: self.disk.as_ref().map(|d| d.path.clone()).unwrap_or_default(),
            alongside: self.alongside.clone(),
            storage: self.storage.clone(),
            manifest: self.manifest.to_string_lossy().into_owned(),
            account: self.account.clone(),
            hostname: self.hostname.clone(),
            answers: self.answers.clone(),
            // Off here isn't a no to a setup that asks for it.
            secure_boot: self.secure_boot.then_some(true),
            mirror: None,
        }
    }
}

/// The manifest as it will be installed (docs/installer-plan.md, D8), with
/// the password and every `secret` answer hidden.
fn shown_manifest(choices: &Choices, questions: &[Question]) -> Result<String, String> {
    let raw = std::fs::read_to_string(&choices.manifest)
        .map_err(|e| format!("Can't read {}: {e}", choices.manifest.display()))?;
    let mut m = choices.plan().installed_manifest(&raw, &choices.kept).map_err(|e| format!("{e:#}"))?;
    if let Some(users) = m.get_mut("users").and_then(Value::as_array_mut) {
        for u in users.iter_mut().filter_map(Value::as_object_mut) {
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
fn review_page(nav: &adw::NavigationView, choices: Choices, questions: Vec<Question>) -> adw::NavigationPage {
    let body = column();
    body.append(&heading("Review", "Check what will be installed. Nothing has been changed yet."));

    let summary = std::fs::read_to_string(&choices.manifest).ok().and_then(|raw| manifest::describe::summary(&raw).ok());
    let stem = choices.manifest.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let setup_name = summary.as_ref().map(|s| s.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or(stem);

    let setup = adw::PreferencesGroup::builder().title("Setup").build();
    setup.add(&info_row(&setup_name, summary.as_ref().map(|s| s.description.as_str()).unwrap_or_default()));
    for w in summary.iter().flat_map(|s| &s.warnings) {
        let row = info_row("Before you install", w);
        row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        setup.add(&row);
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
                format!("With btrfs, Manifest OS's menu can't list {others}. Choose that in the computer's own boot menu.")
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

    let shown = shown_manifest(&choices, &questions);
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
