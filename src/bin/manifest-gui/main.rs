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
    page.view.add_bottom_bar(&next);
    next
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
            row.connect_activated(move |_| {
                let choices = Choices { manifest: path.clone(), answers: serde_json::Map::new(), disk: None };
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
    /// The disk to erase, once chosen.
    disk: Option<live::Disk>,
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
            let r = adw::SpinRow::with_range(min, max, if whole { 1.0 } else { 0.1 });
            r.set_title(&title);
            r.set_subtitle(&subtitle);
            r.set_digits(if whole { 0 } else { 2 });
            let start = default_text.as_ref().and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
            r.set_value(start.clamp(min, max));
            let c = changed.clone();
            r.connect_value_notify(move |_| c(Change::Edited));
            let r2 = r.clone();
            let value = move || {
                let v = r2.value();
                Some(if whole { Value::from(v.round() as i64) } else { serde_json::Number::from_f64(v).map(Value::Number)? })
            };
            (r.upcast(), false, Box::new(value))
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

/// Choose the disk to install to: the whole disk, erased. The page only names
/// it; nothing is erased until the install starts, after the review page.
fn disk_page(nav: &adw::NavigationView, choices: Choices, questions: Vec<Question>) -> adw::NavigationPage {
    let body = column();
    body.append(&heading(
        "Choose a disk",
        "Manifest OS takes the whole disk, and everything on it is erased. Nothing is erased until you start the install, after reviewing it.",
    ));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    body.append(&list);
    let warning = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    warning.add_css_class("warning");
    body.append(&warning);

    let parts = page_parts("Choose a disk", "disk", &body);
    let next = continue_bar(&parts, "Continue");
    next.set_sensitive(false);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Look for disks again"));
    parts.header.pack_end(&refresh);

    let picker = Rc::new(DiskPicker {
        list,
        warning,
        next: next.clone(),
        refresh: refresh.clone(),
        chosen: std::cell::RefCell::new(None),
    });
    load_disks(picker.clone());
    let p = picker.clone();
    refresh.connect_clicked(move |_| load_disks(p.clone()));

    let nav = nav.clone();
    next.connect_clicked(move |_| {
        let mut choices = choices.clone();
        choices.disk = picker.chosen.borrow().clone();
        if choices.disk.is_some() {
            nav.push(&next_page(choices, &questions));
        }
    });
    parts.page
}

struct DiskPicker {
    list: gtk::ListBox,
    /// What will be lost, once a disk is chosen.
    warning: gtk::Label,
    next: gtk::Button,
    refresh: gtk::Button,
    chosen: std::cell::RefCell<Option<live::Disk>>,
}

impl DiskPicker {
    fn choose(&self, disk: Option<live::Disk>) {
        match &disk {
            Some(d) => {
                self.warning.set_text(&erase_warning(d));
                self.warning.set_visible(true);
            }
            None => self.warning.set_visible(false),
        }
        self.next.set_sensitive(disk.is_some());
        *self.chosen.borrow_mut() = disk;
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
// Next: the account (not built yet)
// ---------------------------------------------------------------------------

/// Stands in for the account page until it's built: shows what's been
/// chosen, with secrets hidden.
fn next_page(choices: Choices, questions: &[Question]) -> adw::NavigationPage {
    let shown: Map<String, Value> = choices
        .answers
        .iter()
        .map(|(id, v)| {
            let secret = questions.iter().any(|q| &q.id == id && q.qtype == "secret");
            (id.clone(), if secret { Value::String("••••••".into()) } else { v.clone() })
        })
        .collect();
    let plan = serde_json::json!({
        "disk": choices.disk.as_ref().map(|d| d.path.clone()),
        "manifest": choices.manifest,
        "answers": shown,
    });
    let text = gtk::Label::builder()
        .label(serde_json::to_string_pretty(&plan).unwrap_or_default())
        .xalign(0.0)
        .wrap(true)
        .build();
    text.add_css_class("monospace");
    let status = adw::StatusPage::builder()
        .icon_name("avatar-default-symbolic")
        .title("Your account comes next")
        .description("That page isn't built yet. So far the plan holds:")
        .child(&text)
        .build();
    page("Account", "account", &status)
}
