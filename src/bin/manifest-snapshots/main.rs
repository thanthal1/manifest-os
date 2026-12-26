//! `manifest-snapshots`: System Snapshots, the app for the engine's history.
//!
//! A front-end only. A snapshot is an entry in the history of the system's
//! manifest, which the engine keeps (`manifest snapshot`, `manifest rollback`);
//! there is no store of its own here. What it shows comes from `manifest
//! __view`, which the engine's polkit rules let anyone at the computer run.
//! Everything that changes something asks for a password.
//!
//! It looks the way docs/design.md says: GTK 4 and libadwaita as they ship.

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use manifest::manifest::Question;
use manifest_os::form::{value_text, Form};
use manifest_os::ui::{background, info_row, toast};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::rc::Rc;

const APP_ID: &str = "os.manifest.Snapshots";
/// The engine, where its polkit rules expect it.
const ENGINE: &str = "/usr/bin/manifest";
/// The versions list grows with every package change.
const MOST_VERSIONS: usize = 50;

// ---------------------------------------------------------------------------
// what the engine says
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
struct Change {
    /// `added`, `removed` or `changed`.
    kind: String,
    category: String,
    detail: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Left {
    category: String,
    detail: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Entry {
    id: String,
    date: String,
    title: String,
    /// `applied`, `answered`, `saved`, `kept`, `returned`, `unfinished` or `versions`.
    kind: String,
}

/// The whole system as it was, in the boot menu.
#[derive(Clone, Debug, Deserialize)]
struct Point {
    id: String,
    /// "before updating".
    title: String,
    date: Option<String>,
    /// It was the system until someone went back to another.
    left: bool,
    /// It's what starts the next time.
    next: bool,
}

#[derive(Debug, Deserialize)]
struct View {
    name: String,
    desktop: Option<String>,
    packages: usize,
    strata: Vec<String>,
    /// What the setup asked, and what every install does.
    #[serde(default)]
    questions: Vec<Question>,
    /// The answers now, by question. A secret's isn't known.
    #[serde(default)]
    answers: Map<String, Value>,
    by_hand: Vec<Change>,
    /// What an earlier setup left.
    #[serde(default)]
    left: Vec<Left>,
    /// The newest setup is only partly applied.
    #[serde(default)]
    unfinished: bool,
    entries: Vec<Entry>,
    versions: Vec<Entry>,
    held: bool,
    /// The day the setup keeps Arch's packages at.
    #[serde(default)]
    snapshot: Option<String>,
    /// The packages that stay at their newest all the same.
    #[serde(default)]
    rolling: Vec<String>,
    /// How many restore points are kept, if it makes any.
    #[serde(default)]
    restore_points: Option<u32>,
    #[serde(default)]
    points: Vec<Point>,
    /// The repository the setup follows.
    #[serde(default)]
    follow: Option<Follow>,
}

#[derive(Clone, Debug, Deserialize)]
struct Follow {
    /// As a person knows it.
    place: String,
    /// `auto`, `ask` or `off`.
    updates: String,
    waiting: Option<Waiting>,
}

/// A newer version that isn't applied.
#[derive(Clone, Debug, Deserialize)]
struct Waiting {
    changes: Vec<String>,
    /// Why not, if it was to be.
    problem: Option<String>,
}

/// What going back, or other answers, would do.
#[derive(Debug, Deserialize)]
struct Effect {
    changes: Vec<Change>,
    /// Whether it has to install something, which updates the system as well.
    downloads: bool,
    /// Files that would change, but need a secret.
    #[serde(default)]
    waiting: Vec<String>,
}

/// Ask the engine for something. Blocks.
fn ask<T: for<'a> Deserialize<'a>>(args: &[&str]) -> Result<T, String> {
    let out = Command::new("pkexec")
        .arg(ENGINE)
        .arg("__view")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't start pkexec: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(said.trim().trim_start_matches("error: ").to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("Couldn't read what the engine said: {e}"))
}

// ---------------------------------------------------------------------------
// words
// ---------------------------------------------------------------------------

/// "23 December 2026, 14:05", in this computer's time zone.
fn when(date: &str) -> String {
    glib::DateTime::from_iso8601(date, None)
        .and_then(|d| d.to_local())
        .and_then(|d| d.format("%-d %B %Y, %H:%M"))
        .map_or_else(|_| date.to_string(), String::from)
}

/// "22 December 2026", of a day alone.
fn day_of(date: &str) -> String {
    glib::DateTime::from_iso8601(&format!("{date}T12:00:00"), Some(&glib::TimeZone::utc()))
        .and_then(|d| d.format("%-d %B %Y"))
        .map_or_else(|_| date.to_string(), String::from)
}

fn how(kind: &str) -> &'static str {
    match kind {
        "saved" => "Saved",
        "kept" => "Saved automatically",
        "returned" => "Went back to it",
        "answered" => "Answers changed",
        "unfinished" => "Didn't finish",
        _ => "Set up",
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// The first letter of a distro or desktop as a name has it.
fn capital(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// What this computer is, in a line: "Sway, 47 apps, with Alpine and Debian".
fn summary(view: &View) -> String {
    let mut parts = vec![count(view.packages, "app", "apps")];
    if let Some(d) = &view.desktop {
        parts.insert(0, capital(d));
    }
    let strata: Vec<String> = view.strata.iter().map(|s| capital(s)).collect();
    if let Some((last, rest)) = strata.split_last() {
        parts.push(if rest.is_empty() { format!("with {last}") } else { format!("with {} and {last}", rest.join(", ")) });
    }
    parts.join(", ")
}

/// A change made by hand, for a row: its title and subtitle.
fn made_by_hand(c: &Change) -> (String, &str) {
    let what = match c.kind.as_str() {
        "added" => "added",
        "removed" => "removed",
        _ => "changed",
    };
    (c.detail.clone(), match (c.category.as_str(), what) {
        ("Apps", "added") => "App installed",
        ("Apps", _) => "App removed",
        ("Services", "added") => "Service switched on",
        ("Services", _) => "Service switched off",
        ("Files", _) => "File edited",
        (other, _) => other,
    })
}

/// A versions entry for a row. The engine's name for one is short, "23 upgraded,
/// +2, -1 — linux 7.3.1→7.3.2": what happened, and the packages worth naming.
fn versions_row(e: &Entry) -> (String, String) {
    let (counts, named) = e.title.split_once(" — ").unwrap_or((&e.title, ""));
    let told: Option<Vec<String>> = counts
        .split(", ")
        .enumerate()
        .map(|(i, c)| {
            let (n, what) = match (c.strip_suffix(" upgraded"), c.strip_prefix('+'), c.strip_prefix('-')) {
                (Some(n), ..) => (n, "updated"),
                (_, Some(n), _) => (n, "installed"),
                (.., Some(n)) => (n, "removed"),
                _ => return None,
            };
            let n: usize = n.parse().ok()?;
            Some(if i == 0 { format!("{} {what}", count(n, "package", "packages")) } else { format!("{n} {what}") })
        })
        .collect();
    let date = when(&e.date);
    match told {
        Some(told) if named.is_empty() => (told.join(", "), date),
        Some(told) => (told.join(", "), format!("{date}: {named}")),
        None => (e.title.clone(), date),
    }
}

/// A restore point for a row: what it's from, and when.
fn point_row(p: &Point) -> (String, String) {
    let mut letters = p.title.chars();
    let title = letters.next().map(|f| f.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default();
    (title, p.date.as_deref().map(when).unwrap_or_default())
}

/// The questions as a form shows them: each starts with its answer now, and a
/// secret's place is empty.
fn to_ask(view: &View) -> Vec<Question> {
    let mut questions = view.questions.clone();
    for q in &mut questions {
        q.default = view.answers.get(&q.id).cloned();
        if q.qtype == "secret" {
            let about = q.description.take().map(|d| d + " ").unwrap_or_default();
            q.description = Some(about + "It isn't saved, so it can't be shown. Fill it in only to change it.");
        }
    }
    questions
}

/// A changed answer in a line: "Favourite colour: red → blue".
fn answered(q: &Question, was: Option<&Value>, is: &Value) -> String {
    let words = |v: &Value| match v {
        Value::Bool(true) => "yes".to_string(),
        Value::Bool(false) => "no".to_string(),
        Value::Array(items) => items.iter().map(value_text).collect::<Vec<_>>().join(", "),
        other => value_text(other),
    };
    let shown = |v: Option<&Value>| v.map(words).filter(|t| !t.is_empty()).unwrap_or_else(|| "nothing".into());
    match q.qtype.as_str() {
        "secret" => format!("{}: a new one", q.label),
        _ => format!("{}: {} → {}", q.label, shown(was), shown(Some(is))),
    }
}

/// What going back does, by group. An apply switches services off and takes
/// away the right to administer the computer, and never uninstalls anything.
fn consequences(changes: &[Change]) -> Vec<(&'static str, Vec<String>)> {
    let mut groups: Vec<(&'static str, Vec<String>)> =
        vec![
            ("Comes back", vec![]),
            ("Changes", vec![]),
            ("Is switched off", vec![]),
            ("Stays, but is no longer part of the setup", vec![]),
        ];
    for c in changes {
        let place = match c.kind.as_str() {
            "added" => 0,
            "removed" if ["Services", "User services", "Administrators"].contains(&c.category.as_str()) => 2,
            "removed" => 3,
            _ => 1,
        };
        let text = if c.category == "Apps" { c.detail.clone() } else { format!("{}: {}", c.category, c.detail) };
        groups[place].1.push(text);
    }
    groups.retain(|(_, items)| !items.is_empty());
    groups
}

/// The answers in `now` that weren't so `before`.
fn different(before: &Map<String, Value>, mut now: Map<String, Value>) -> Map<String, Value> {
    now.retain(|id, answer| before.get(id) != Some(answer));
    now
}

// ---------------------------------------------------------------------------
// the window
// ---------------------------------------------------------------------------

struct App {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    snapshots: adw::Bin,
    answers: adw::Bin,
    /// `answers` in the switcher, hidden when there are none.
    answers_page: adw::ViewStackPage,
    /// The questions and answers that page was drawn from.
    drawn: RefCell<Option<Value>>,
    updates: adw::Bin,
    points: adw::Bin,
    /// `points` in the switcher, hidden on a system that can't have any.
    points_page: adw::ViewStackPage,
    problem: adw::StatusPage,
    /// Set while the switch follows the system, so that doesn't change it.
    following: Cell<bool>,
    view: RefCell<Option<View>>,
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    app.run()
}

fn build(app: &adw::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    gtk::Window::set_default_icon_name(APP_ID);
    let (snapshots, answers, updates, points) = (adw::Bin::new(), adw::Bin::new(), adw::Bin::new(), adw::Bin::new());
    let pages = adw::ViewStack::new();
    pages.add_titled_with_icon(&snapshots, Some("snapshots"), "Snapshots", "document-open-recent-symbolic");
    let answers_page = pages.add_titled_with_icon(&answers, Some("answers"), "Answers", "document-edit-symbolic");
    pages.add_titled_with_icon(&updates, Some("updates"), "Updates", "software-update-available-symbolic");
    let points_page = pages.add_titled_with_icon(&points, Some("points"), "Restore Points", "drive-harddisk-symbolic");

    let header = adw::HeaderBar::builder()
        .title_widget(&adw::ViewSwitcher::builder().stack(&pages).policy(adw::ViewSwitcherPolicy::Wide).build())
        .build();
    let content = adw::ToolbarView::builder().content(&pages).build();
    content.add_top_bar(&header);
    let below = adw::ViewSwitcherBar::builder().stack(&pages).build();
    content.add_bottom_bar(&below);

    let loading = adw::ToolbarView::builder()
        .content(&adw::StatusPage::builder().title("Looking at your setup").child(&spinner()).build())
        .build();
    loading.add_top_bar(&adw::HeaderBar::new());

    let again = gtk::Button::builder().label("Try Again").halign(gtk::Align::Center).css_classes(["pill"]).build();
    let problem = adw::StatusPage::builder()
        .icon_name("dialog-warning-symbolic")
        .title("Couldn't Read the Snapshots")
        .child(&again)
        .build();
    let failed = adw::ToolbarView::builder().content(&problem).build();
    failed.add_top_bar(&adw::HeaderBar::new());

    let stack = gtk::Stack::new();
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&content, Some("content"));
    stack.add_named(&failed, Some("failed"));
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&stack));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("System Snapshots")
        .default_width(720)
        .default_height(680)
        .width_request(360)
        .height_request(300)
        .content(&toasts)
        .build();
    // The pages' names don't fit beside each other in a narrow window.
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        710.0,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(&header, "title-widget", Some(&None::<gtk::Widget>.to_value()));
    narrow.add_setter(&below, "reveal", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    let app = Rc::new(App {
        window,
        toasts,
        stack,
        snapshots,
        answers,
        answers_page,
        drawn: RefCell::new(None),
        updates,
        points,
        points_page,
        problem,
        following: Cell::new(false),
        view: RefCell::new(None),
    });
    let this = app.clone();
    again.connect_clicked(move |_| this.load());
    app.load();
    app.window.present();
}

fn spinner() -> adw::Spinner {
    adw::Spinner::builder().width_request(32).height_request(32).halign(gtk::Align::Center).build()
}

fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).valign(gtk::Align::Center).build()
}

/// "Go Back…", which a screen reader has to tell from the one in the next row.
fn back_button(name: &str) -> gtk::Button {
    let back = button("Go Back…");
    // Its text names it otherwise, whatever the property says.
    back.reset_relation(gtk::AccessibleRelation::LabelledBy);
    back.update_property(&[gtk::accessible::Property::Label(name)]);
    back
}

impl App {
    /// Read everything again. What's on screen stays until it's there.
    fn load(self: &Rc<Self>) {
        if self.view.borrow().is_none() {
            self.stack.set_visible_child_name("loading");
        }
        let this = self.clone();
        background(|| ask::<View>(&[]), move |got| match got {
            Ok(view) => {
                this.answers.set_sensitive(true);
                this.snapshots.set_child(Some(&this.snapshots_page(&view)));
                this.show_answers(&view);
                this.updates.set_child(Some(&this.updates_page(&view)));
                this.points_page.set_visible(view.restore_points.is_some() || !view.points.is_empty());
                this.points.set_child(Some(&this.restore_page(&view)));
                *this.view.borrow_mut() = Some(view);
                this.stack.set_visible_child_name("content");
            }
            Err(e) => {
                this.problem.set_description(Some(&glib::markup_escape_text(&e)));
                this.stack.set_visible_child_name("failed");
            }
        });
    }

    fn snapshots_page(self: &Rc<Self>, view: &View) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();

        let now = adw::PreferencesGroup::builder()
            .title("This Computer")
            .description("A snapshot is your setup: apps, services, settings and the files it manages. Your own documents aren't part of it.")
            .build();
        let name = if view.name.is_empty() { "Your setup" } else { &view.name };
        let row = info_row(name, &summary(view));
        let save = button("Save Snapshot…");
        save.add_css_class("suggested-action");
        let this = self.clone();
        save.connect_clicked(move |_| this.ask_name());
        row.add_suffix(&save);
        now.add(&row);
        if view.unfinished {
            now.add(&info_row(
                "The last setup didn't finish",
                "Only part of it is in place. Go back to the snapshot before it, or run “manifest sync” to try again.",
            ));
        }
        if view.by_hand.is_empty() {
            now.add(&info_row("No changes since the last snapshot", "Nothing would be lost by going back now."));
        } else {
            let changed = adw::ExpanderRow::builder()
                .title(format!("{} since the last snapshot", count(view.by_hand.len(), "change", "changes")))
                .subtitle("Save a snapshot to make them part of your setup.")
                .build();
            for c in &view.by_hand {
                let (title, subtitle) = made_by_hand(c);
                changed.add_row(&info_row(&title, subtitle));
            }
            now.add(&changed);
        }
        if !view.left.is_empty() {
            let left = adw::ExpanderRow::builder()
                .title(format!("{} not in your setup", count(view.left.len(), "thing", "things")))
                .subtitle("From an earlier setup, or added by hand. They can stay.")
                .build();
            for l in &view.left {
                left.add_row(&info_row(&l.detail, &l.category));
            }
            now.add(&left);
        }
        page.add(&now);

        let list = adw::PreferencesGroup::builder()
            .title("Snapshots")
            .description("You'll see what changes before anything does.")
            .build();
        if view.entries.is_empty() {
            list.add(&info_row("No snapshots yet", "Save one to have something to go back to."));
        }
        for (i, e) in view.entries.iter().enumerate() {
            let row = info_row(&e.title, &format!("{}, {}", how(&e.kind), when(&e.date)));
            // The newest is what's here now, unless something changed since.
            if i == 0 && view.by_hand.is_empty() {
                row.add_suffix(&gtk::Label::builder().label("Current").css_classes(["dim-label"]).build());
            } else {
                let back = back_button(&format!("Go back to {}, {}", e.title, when(&e.date)));
                let (this, e) = (self.clone(), e.clone());
                back.connect_clicked(move |b| this.preview(b, &e));
                row.add_suffix(&back);
            }
            list.add(&row);
        }
        page.add(&list);
        page
    }

    /// Draw the answers page, unless it shows these already: someone may be
    /// changing something on it.
    fn show_answers(self: &Rc<Self>, view: &View) {
        self.answers_page.set_visible(!view.questions.is_empty());
        let now = serde_json::json!([view.questions, view.answers]);
        if self.drawn.borrow().as_ref() != Some(&now) {
            self.answers.set_child(Some(&self.new_answers_page(view)));
            *self.drawn.borrow_mut() = Some(now);
        }
    }

    fn new_answers_page(self: &Rc<Self>, view: &View) -> adw::ToolbarView {
        let page = adw::PreferencesPage::new();
        page.add(
            &adw::PreferencesGroup::builder()
                .title("Your Answers")
                .description("What you answered when this computer was set up. Change an answer, and everything that uses it follows. You'll see what changes before anything does.")
                .build(),
        );
        let form = Form::new(to_ask(view));
        for group in form.groups() {
            page.add(group);
        }
        let undo = gtk::Button::with_label("Undo Changes");
        let review = gtk::Button::builder().label("Review Changes…").css_classes(["suggested-action"]).build();
        let bar = gtk::ActionBar::new();
        bar.pack_start(&undo);
        bar.pack_end(&review);
        let content = adw::ToolbarView::builder().content(&page).reveal_bottom_bars(false).build();
        content.add_bottom_bar(&bar);

        // As the rows show them, which may round a number.
        let before = Rc::new(form.answers());
        // Not the form itself: it holds this.
        let (weak, was, whole) = (Rc::downgrade(&form), before.clone(), content.clone());
        form.connect_changed(move || {
            if let Some(form) = weak.upgrade() {
                whole.set_reveal_bottom_bars(!different(&was, form.asked_answers()).is_empty());
            }
        });
        let this = self.clone();
        undo.connect_clicked(move |_| {
            *this.drawn.borrow_mut() = None;
            if let Some(view) = &*this.view.borrow() {
                this.show_answers(view);
            }
        });
        let this = self.clone();
        review.connect_clicked(move |pressed| match form.checked() {
            Some(answers) => this.preview_answers(pressed, &form.questions, &before, different(&before, answers)),
            None => toast(&this.toasts, "Some answers need another look."),
        });
        content
    }

    /// Find out what the answers in `new` change, then ask.
    fn preview_answers(self: &Rc<Self>, pressed: &gtk::Button, questions: &[Question], before: &Map<String, Value>, new: Map<String, Value>) {
        let asked = |id: &str| questions.iter().find(|q| q.id == id);
        let lines: Vec<String> =
            questions.iter().filter_map(|q| Some(answered(q, before.get(&q.id), new.get(&q.id)?))).collect();
        // Everyone on this computer can see what a program was called with.
        let secrets = new.keys().any(|id| asked(id).is_some_and(|q| q.qtype == "secret"));
        let mut open = new.clone();
        open.retain(|id, _| asked(id).is_some_and(|q| q.qtype != "secret"));
        let open = Value::Object(open).to_string();
        pressed.set_sensitive(false);
        let (this, pressed) = (self.clone(), pressed.clone());
        background(move || ask::<Effect>(&["--answers", &open]), move |got| {
            pressed.set_sensitive(true);
            match got {
                Ok(effect) => this.confirm_answers(lines, &effect, secrets, Value::Object(new).to_string()),
                Err(e) => toast(&this.toasts, &e),
            }
        });
    }

    fn confirm_answers(self: &Rc<Self>, lines: Vec<String>, effect: &Effect, secrets: bool, new: String) {
        let mut groups = vec![("Your answers", lines)];
        // Nothing has to have been here before.
        let named = |(title, items)| (if title == "Comes back" { "Is added" } else { title }, items);
        groups.extend(consequences(&effect.changes).into_iter().map(named));
        let waits = !secrets && !effect.waiting.is_empty();
        let mut body = match (effect.changes.is_empty(), secrets) {
            (false, _) => "This is what's different from now.",
            (true, true) => "What uses the new secret is set up again.",
            (true, false) if waits => "Your answers are saved.",
            (true, false) => "Nothing on this computer uses these answers now. They're saved.",
        }
        .to_string();
        if waits {
            groups.push(("Stays as it is, since it needs a secret", effect.waiting.clone()));
            body.push_str(" To change everything that uses these answers, fill in the secret too.");
        }
        let this = self.clone();
        self.ask_first("Change Your Setup?", body, effect.downloads, groups, ("Change", adw::ResponseAppearance::Suggested), move || {
            let args = vec!["answers".into(), "--from".into(), "-".into()];
            this.run_with("Changing Your Setup", "Your setup is changed", args, Some(new.clone()));
        });
    }

    fn updates_page(self: &Rc<Self>, view: &View) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let hold = adw::PreferencesGroup::builder()
            .title("Updates")
            .description("New versions fix security problems, so hold them back only for as long as you need to.")
            .build();
        let row = adw::SwitchRow::builder()
            .title("Hold current versions")
            .subtitle("Skip updates to Arch's packages until this is off")
            .active(view.held)
            .build();
        let this = self.clone();
        row.connect_active_notify(move |row| {
            this.switched(row, |on| vec!["pin-versions", if on { "on" } else { "off" }]);
        });
        match &view.snapshot {
            Some(day) => {
                let mut about = "Your setup keeps them at that day. They update when it has a later one.".to_string();
                if !view.rolling.is_empty() {
                    about.push_str(&format!(" Always the newest: {}.", view.rolling.join(", ")));
                }
                hold.add(&info_row(&format!("Arch's packages are those of {}", day_of(day)), &about));
            }
            None => hold.add(&row),
        }
        if let Some(follow) = &view.follow {
            page.add(&self.follow_group(follow));
        }
        page.add(&hold);

        let list = adw::PreferencesGroup::builder()
            .title("Earlier Versions")
            .description("If an update broke something, go back to the versions from before it. Apps from other distros aren't included.")
            .build();
        if view.versions.is_empty() {
            list.add(&info_row("Nothing here yet", "The list starts with the next package that changes."));
        }
        for (i, e) in view.versions.iter().take(MOST_VERSIONS).enumerate() {
            let (title, subtitle) = versions_row(e);
            let row = info_row(&title, &subtitle);
            if i == 0 {
                row.add_suffix(&gtk::Label::builder().label("Current").css_classes(["dim-label"]).build());
            } else {
                let back = back_button(&format!("Go back to the versions of {}", when(&e.date)));
                let (this, e) = (self.clone(), e.clone());
                back.connect_clicked(move |_| this.confirm_versions(&e));
                row.add_suffix(&back);
            }
            list.add(&row);
        }
        if view.versions.len() > MOST_VERSIONS {
            let older = view.versions.len() - MOST_VERSIONS;
            list.add(&info_row(&format!("{older} older"), "`manifest history --versions` in a terminal lists them all."));
        }
        page.add(&list);
        page
    }

    /// The repository the setup comes from, and what's new there.
    fn follow_group(self: &Rc<Self>, follow: &Follow) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Your Setup")
            .description("Changes made there come to this computer. What you changed here stays.")
            .build();
        let news = match &follow.waiting {
            None => "Nothing new the last time it was looked at".to_string(),
            Some(Waiting { problem: Some(p), .. }) => format!("The newest version wasn't installed: {p}"),
            Some(w) if w.changes.is_empty() => "There's a newer version".into(),
            Some(w) => format!("There's a newer version, with {}", count(w.changes.len(), "change", "changes")),
        };
        let row = info_row(&follow.place, &news);
        let get = button(if follow.waiting.is_some() { "Install…" } else { "Check Now" });
        if follow.waiting.is_some() {
            get.add_css_class("suggested-action");
        }
        let (this, waiting) = (self.clone(), follow.waiting.clone());
        get.connect_clicked(move |_| {
            let pull = |this: &Rc<Self>| this.run("Getting Your Setup", "Your setup is up to date", vec!["pull".into()]);
            let Some(w) = &waiting else { return this.check_setup() };
            let groups = if w.changes.is_empty() { vec![] } else { vec![("What Changes", w.changes.clone())] };
            let again = this.clone();
            this.ask_first(
                "Install the New Version?",
                "It's a snapshot of its own, so you can go back.".into(),
                true,
                groups,
                ("Install", adw::ResponseAppearance::Suggested),
                move || pull(&again),
            );
        });
        row.add_suffix(&get);
        group.add(&row);

        let auto = adw::SwitchRow::builder()
            .title("Install changes by themselves")
            .subtitle("Whoever can change the setup there can then change this computer")
            .active(follow.updates == "auto")
            .build();
        let this = self.clone();
        auto.connect_active_notify(move |row| {
            this.switched(row, |on| vec!["follow", "--updates", if on { "auto" } else { "ask" }]);
        });
        group.add(&auto);
        group
    }

    /// Look for a newer version of the setup, changing nothing.
    fn check_setup(self: &Rc<Self>) {
        self.run("Looking for Changes", "Looked for changes", vec!["pull".into(), "--check".into()]);
    }

    /// Have the engine do what a switch says, and put it back if that didn't work.
    fn switched(self: &Rc<Self>, row: &adw::SwitchRow, args: impl Fn(bool) -> Vec<&'static str>) {
        if self.following.get() {
            return;
        }
        let (this, row, on) = (self.clone(), row.clone(), row.is_active());
        let args = args(on);
        row.set_sensitive(false);
        background(move || change(&args, None, |_| ()), move |done| {
            row.set_sensitive(true);
            if let Err(e) = done {
                this.following.set(true);
                row.set_active(!on);
                this.following.set(false);
                if !e.is_empty() {
                    toast(&this.toasts, &e);
                }
            }
        });
    }

    fn restore_page(self: &Rc<Self>, view: &View) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let about = adw::PreferencesGroup::builder()
            .title("The Whole System")
            .description("A restore point is everything but your home folder, as it was before something changed it. They're in the boot menu too, for when the computer doesn't start.")
            .build();
        if let Some(p) = view.points.iter().find(|p| p.next) {
            let (title, date) = point_row(p);
            let row = info_row("Going back at the next start", &format!("{title}, {date}"));
            let (stay, restart) = (button("Stay Here"), button("Restart…"));
            restart.add_css_class("suggested-action");
            let this = self.clone();
            stay.connect_clicked(move |_| this.run("Staying Here", "The next start is this system", vec!["restore-points".into(), "stay".into()]));
            let this = self.clone();
            restart.connect_clicked(move |_| this.confirm_restart());
            row.add_suffix(&stay);
            row.add_suffix(&restart);
            about.add(&row);
        }
        match view.restore_points {
            Some(keep) => {
                let kept = if keep == 1 { "The newest one is kept.".to_string() } else { format!("The newest {keep} are kept.") };
                let row = info_row("Made before every update", &kept);
                let make = button("Make One Now");
                let this = self.clone();
                make.connect_clicked(move |_| {
                    this.run("Making a Restore Point", "Restore point made", vec!["restore-points".into(), "make".into()]);
                });
                row.add_suffix(&make);
                about.add(&row);
            }
            None => about.add(&info_row("No new ones are made", "Your setup has them turned off. Those there are stay.")),
        }
        page.add(&about);

        let list = adw::PreferencesGroup::builder().title("Restore Points").build();
        if view.points.is_empty() {
            list.add(&info_row("Nothing here yet", "The list starts with the next update."));
        }
        for p in &view.points {
            let (title, date) = point_row(p);
            let row = info_row(&title, &date);
            let delete = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).css_classes(["flat"]).build();
            delete.set_tooltip_text(Some("Delete"));
            delete.update_property(&[gtk::accessible::Property::Label(&format!("Delete {title}, {date}"))]);
            let (this, point) = (self.clone(), p.clone());
            delete.connect_clicked(move |_| this.confirm_delete(&point));
            row.add_suffix(&delete);
            if p.next {
                row.add_suffix(&gtk::Label::builder().label("Next start").css_classes(["dim-label"]).build());
            } else {
                let back = back_button(&format!("Go back to {title}, {date}"));
                let (this, point) = (self.clone(), p.clone());
                back.connect_clicked(move |_| this.confirm_point(&point));
                row.add_suffix(&back);
            }
            list.add(&row);
        }
        page.add(&list);
        page
    }

    fn confirm_point(self: &Rc<Self>, point: &Point) {
        let (title, date) = point_row(point);
        let groups = vec![
            ("Goes back", vec!["Apps, settings and your setup".to_string(), "Data in /var, such as databases and virtual machines".to_string()]),
            ("Stays", vec!["Your home folder, and other drives".to_string()]),
        ];
        let body = format!("{title}, {date}. It happens when the computer next starts. The system as it is now joins the list, so you can return to it.");
        let (this, id) = (self.clone(), point.id.clone());
        self.ask("Go Back to This Restore Point?", &body, groups, ("Go Back", adw::ResponseAppearance::Destructive), move || {
            this.run("Going Back", "Restart to go back", vec!["restore-points".into(), "use".into(), id.clone()]);
        });
    }

    fn confirm_delete(self: &Rc<Self>, point: &Point) {
        let (title, date) = point_row(point);
        let mut body = format!("{title}, {date}. You won't be able to go back to it.");
        if point.left {
            body.push_str(" It was your system until you went back, so what was added to it since then, outside your home folder, is only there.");
        }
        let (this, id) = (self.clone(), point.id.clone());
        self.ask("Delete This Restore Point?", &body, vec![], ("Delete", adw::ResponseAppearance::Destructive), move || {
            this.run("Deleting a Restore Point", "Restore point deleted", vec!["restore-points".into(), "delete".into(), id.clone()]);
        });
    }

    fn confirm_restart(self: &Rc<Self>) {
        let this = self.clone();
        let body = "Save your work first: every program is closed.";
        self.ask("Restart Now?", body, vec![], ("Restart", adw::ResponseAppearance::Destructive), move || {
            let this = this.clone();
            background(|| Command::new("systemctl").arg("reboot").output(), move |done| {
                if !done.is_ok_and(|o| o.status.success()) {
                    toast(&this.toasts, "That didn't work. Restart the computer yourself.");
                }
            });
        });
    }

    fn ask_name(self: &Rc<Self>) {
        let name = adw::EntryRow::builder().title("Name (optional)").activates_default(true).max_length(100).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.append(&name);
        let dialog = adw::AlertDialog::builder()
            .heading("Save a Snapshot")
            .body("A name makes it easier to find, such as “Before the new desktop”.")
            .extra_child(&list)
            .default_response("save")
            .close_response("cancel")
            .build();
        // Otherwise it's on a button, which the first space typed would press.
        dialog.set_focus(Some(&name));
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let this = self.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let mut args = vec!["snapshot".to_string()];
            let name = name.text().trim().to_string();
            if !name.is_empty() {
                // Behind `--`, so a name can't be taken for an option.
                args.extend(["--".to_string(), name]);
            }
            this.run("Saving a Snapshot", "Snapshot saved", args);
        });
        dialog.present(Some(&self.window));
    }

    /// Find out what going back to `entry` changes, then ask.
    fn preview(self: &Rc<Self>, pressed: &gtk::Button, entry: &Entry) {
        pressed.set_sensitive(false);
        let (this, pressed, entry, id) = (self.clone(), pressed.clone(), entry.clone(), entry.id.clone());
        background(move || ask::<Effect>(&[&id]), move |got| {
            pressed.set_sensitive(true);
            match got {
                Ok(back) => this.confirm(&entry, &back),
                Err(e) => toast(&this.toasts, &e),
            }
        });
    }

    fn confirm(self: &Rc<Self>, entry: &Entry, back: &Effect) {
        let body = if back.changes.is_empty() {
            "Your setup already matches this snapshot. Going back writes its files and settings again.".to_string()
        } else {
            "This is what's different from now.".to_string()
        };
        let (this, id) = (self.clone(), entry.id.clone());
        let heading = format!("Go Back to “{}”?", entry.title);
        self.ask_first(&heading, body, back.downloads, consequences(&back.changes), ("Go Back", adw::ResponseAppearance::Destructive), move || {
            this.run("Going Back", "You're back at the snapshot", vec!["rollback".into(), id.clone()]);
        });
    }

    /// Ask before changing the system: `groups` says what happens, under
    /// headings, and `go` is the button that does it.
    fn ask_first(
        &self,
        heading: &str,
        mut body: String,
        downloads: bool,
        groups: Vec<(&str, Vec<String>)>,
        go: (&str, adw::ResponseAppearance),
        then: impl Fn() + 'static,
    ) {
        if downloads {
            body.push_str(" It needs the internet, and updates the system too.");
        }
        if self.view.borrow().as_ref().is_some_and(|v| !v.by_hand.is_empty()) {
            body.push_str(" Your latest changes are saved as a snapshot first.");
        }
        self.ask(heading, &body, groups, go, then);
    }

    /// A question with one button that does it.
    fn ask(&self, heading: &str, body: &str, groups: Vec<(&str, Vec<String>)>, go: (&str, adw::ResponseAppearance), then: impl Fn() + 'static) {
        let dialog = adw::AlertDialog::builder().heading(heading).body(body).close_response("cancel").build();
        if !groups.is_empty() {
            let column = gtk::Box::new(gtk::Orientation::Vertical, 12);
            for (title, items) in groups {
                column.append(&gtk::Label::builder().label(title).xalign(0.0).wrap(true).css_classes(["heading"]).build());
                column.append(&gtk::Label::builder().label(items.join("\n")).xalign(0.0).wrap(true).build());
            }
            let pane = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(320)
                .child(&column)
                .build();
            dialog.set_extra_child(Some(&pane));
        }
        dialog.add_responses(&[("cancel", "Cancel"), ("go", go.0)]);
        dialog.set_response_appearance("go", go.1);
        dialog.connect_response(Some("go"), move |_, _| then());
        dialog.present(Some(&self.window));
    }

    fn confirm_versions(self: &Rc<Self>, entry: &Entry) {
        let dialog = adw::AlertDialog::builder()
            .heading("Go Back to These Versions?")
            .body(format!(
                "Arch's packages go back to the versions of {}. Apps installed since then stay. The next update brings the new versions back, unless you hold them.",
                when(&entry.date)
            ))
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("back", "Go Back")]);
        dialog.set_response_appearance("back", adw::ResponseAppearance::Destructive);
        let (this, id) = (self.clone(), entry.id.clone());
        dialog.connect_response(Some("back"), move |_, _| {
            this.run("Going Back", "The earlier versions are back", vec!["restore-versions".into(), id.clone()]);
        });
        dialog.present(Some(&self.window));
    }

    /// Run the engine as root and show how it's going. It can't be stopped
    /// half-way, so neither can the dialog be closed until it's done.
    fn run(self: &Rc<Self>, title: &str, done: &str, args: Vec<String>) {
        self.run_with(title, done, args, None);
    }

    /// [`App::run`], handing the engine `input`: a secret can't be an argument.
    fn run_with(self: &Rc<Self>, title: &str, done: &str, args: Vec<String>, input: Option<String>) {
        let step = gtk::Label::builder().label("Waiting for your password").wrap(true).css_classes(["heading"]).build();
        let busy = spinner();
        let log = gtk::TextView::builder().editable(false).cursor_visible(false).monospace(true).wrap_mode(gtk::WrapMode::WordChar).build();
        log.update_property(&[gtk::accessible::Property::Label("Details")]);
        let pane = gtk::ScrolledWindow::builder().min_content_height(220).child(&log).css_classes(["card"]).build();
        let details = gtk::Expander::builder().label("Details").child(&pane).build();
        let close = gtk::Button::builder().label("Dismiss").halign(gtk::Align::Center).visible(false).css_classes(["pill"]).build();
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        column.append(&busy);
        column.append(&step);
        column.append(&details);
        column.append(&close);
        let content = adw::ToolbarView::builder().content(&column).build();
        content.add_top_bar(&adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build());
        let dialog = adw::Dialog::builder().title(title).content_width(520).child(&content).can_close(false).build();
        let this_dialog = dialog.clone();
        close.connect_clicked(move |_| {
            this_dialog.close();
        });
        dialog.present(Some(&self.window));

        let (said, hears) = async_channel();
        let buffer = log.buffer();
        let words = step.clone();
        glib::spawn_future_local(async move {
            while let Some(line) = hears.next().await {
                if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                    words.set_label(name);
                } else if words.label() == "Waiting for your password" {
                    words.set_label("Working");
                }
                buffer.insert(&mut buffer.end_iter(), &format!("{line}\n"));
            }
        });

        let (this, done, answers) = (self.clone(), done.to_string(), input.is_some());
        background(
            move || change(&args.iter().map(String::as_str).collect::<Vec<_>>(), input, |line| said.send(line)),
            move |result| {
                dialog.set_can_close(true);
                match result {
                    Ok(()) => {
                        dialog.close();
                        if answers {
                            // Drawn again even if it looks the same, so that no
                            // secret stays in it.
                            *this.drawn.borrow_mut() = None;
                            // Until then it shows what's been done already.
                            this.answers.set_sensitive(false);
                        }
                        toast(&this.toasts, &done);
                    }
                    // Someone closed the password dialog: they know.
                    Err(e) if e.is_empty() => {
                        dialog.close();
                    }
                    Err(e) => {
                        busy.set_visible(false);
                        step.set_label(&format!("That didn't work: {e}"));
                        close.set_visible(true);
                    }
                }
                this.load();
            },
        );
    }
}

// ---------------------------------------------------------------------------
// changing something
// ---------------------------------------------------------------------------

/// Run the engine as root, telling every line it prints. The error is its own
/// last word, or empty if the person closed the password dialog.
fn change(args: &[&str], input: Option<String>, tell: impl Fn(String)) -> Result<(), String> {
    // One pipe for both, so the lines stay in order.
    let (read, write) = std::io::pipe().map_err(|e| e.to_string())?;
    let err = write.try_clone().map_err(|e| e.to_string())?;
    let mut child = {
        let mut cmd = Command::new("pkexec");
        cmd.arg(ENGINE).args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(write).stderr(err);
        cmd.spawn().map_err(|e| format!("couldn't start pkexec: {e}"))?
        // `cmd` goes here, and with it our ends of the pipe.
    };
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // It fails when the password dialog is closed, which is said below.
        let _ = stdin.write_all(input.as_bytes());
    }
    let mut why = String::new();
    for line in BufReader::new(read).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        if let Some(e) = line.strip_prefix("error: ") {
            why = e.to_string();
        }
        if !line.is_empty() {
            tell(line);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    match status.code() {
        Some(0) => Ok(()),
        // pkexec's own: 126 is a closed dialog, 127 a refusal.
        Some(126) => Err(String::new()),
        Some(127) if why.is_empty() => Err("You're not allowed to do this.".into()),
        _ if why.is_empty() => Err(format!("it stopped ({status})")),
        _ => Err(why),
    }
}

/// Lines from a worker thread to the GTK main loop.
fn async_channel() -> (Teller, Hearer) {
    let (tx, rx) = std::sync::mpsc::channel();
    (Teller(tx), Hearer(rx))
}

struct Teller(std::sync::mpsc::Sender<String>);
struct Hearer(std::sync::mpsc::Receiver<String>);

impl Teller {
    fn send(&self, line: String) {
        let _ = self.0.send(line);
    }
}

impl Hearer {
    /// The next line, or `None` once the worker is done.
    async fn next(&self) -> Option<String> {
        loop {
            match self.0.try_recv() {
                Ok(line) => return Some(line),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::timeout_future(std::time::Duration::from_millis(100)).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(kind: &str, category: &str, detail: &str) -> Change {
        Change { kind: kind.into(), category: category.into(), detail: detail.into() }
    }

    #[test]
    fn going_back_never_claims_to_uninstall() {
        let got = consequences(&[
            change("removed", "Apps", "htop"),
            change("removed", "Services", "sshd"),
            change("added", "Apps", "debian:cowsay"),
            change("changed", "Time zone", "Asia/Tokyo → Europe/Dublin"),
        ]);
        assert_eq!(
            got,
            [
                ("Comes back", vec!["debian:cowsay".to_string()]),
                ("Changes", vec!["Time zone: Asia/Tokyo → Europe/Dublin".to_string()]),
                ("Is switched off", vec!["Services: sshd".to_string()]),
                ("Stays, but is no longer part of the setup", vec!["htop".to_string()]),
            ]
        );
    }

    #[test]
    fn a_changed_answer_in_a_line() {
        let q = |kind: &str| -> Question {
            serde_json::from_value(serde_json::json!({ "id": "x", "type": kind, "label": "It" })).unwrap()
        };
        let line = |kind: &str, was: Value, is: Value| answered(&q(kind), Some(&was).filter(|w| !w.is_null()), &is);
        assert_eq!(line("boolean", false.into(), true.into()), "It: no → yes");
        assert_eq!(line("multiselect", vec!["a", "b"].into(), Value::Array(vec![])), "It: a, b → nothing");
        assert_eq!(line("text", Value::Null, "c".into()), "It: nothing → c");
        assert_eq!(line("secret", Value::Null, "hunter22".into()), "It: a new one");
    }

    #[test]
    fn versions_in_words() {
        let row = |title: &str| versions_row(&Entry { id: String::new(), date: "soon".into(), title: title.into(), kind: "versions".into() });
        let is = |title: &str, subtitle: &str| (title.to_string(), subtitle.to_string());
        assert_eq!(row("+417"), is("417 packages installed", "soon"));
        assert_eq!(row("1 upgraded, +2, -1 — linux 7.3→7.4"), is("1 package updated, 2 installed, 1 removed", "soon: linux 7.3→7.4"));
        assert_eq!(row("baseline — 164 packages"), is("baseline — 164 packages", "soon"));
    }

    #[test]
    fn a_setup_in_a_line() {
        let view = |desktop: Option<&str>, packages, strata: &[&str]| View {
            name: String::new(),
            desktop: desktop.map(String::from),
            packages,
            strata: strata.iter().map(|s| s.to_string()).collect(),
            questions: vec![],
            answers: Map::new(),
            by_hand: vec![],
            left: vec![],
            unfinished: false,
            entries: vec![],
            versions: vec![],
            held: false,
            snapshot: None,
            rolling: vec![],
            restore_points: None,
            points: vec![],
            follow: None,
        };
        assert_eq!(summary(&view(Some("sway"), 47, &["alpine", "debian", "void"])), "Sway, 47 apps, with Alpine, Debian and Void");
        assert_eq!(summary(&view(None, 1, &["debian"])), "1 app, with Debian");
    }
}
