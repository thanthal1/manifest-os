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
//! The rewrite brings its pages back one at a time. So far: welcome, and
//! choosing a setup.

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use std::path::{Path, PathBuf};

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
    let clamp = adw::Clamp::builder().maximum_size(720).child(body).build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroller));
    adw::NavigationPage::builder().title(title).tag(tag).child(&view).build()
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
    install.connect_clicked(move |_| nav_.push(&choose_page()));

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
