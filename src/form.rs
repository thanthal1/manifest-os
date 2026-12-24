//! A setup's questions as rows, drawn and checked by the engine's rules
//! (docs/design.md, docs/installer-plan.md D3 and D4). The installer asks them with
//! it, and System Snapshots changes the answers.

use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use manifest::manifest::Question;
use manifest::survey;
use serde_json::{Map, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A row holding a number. Not an `adw::SpinRow`: as of libadwaita 1.10 that
/// one is missing from what a screen reader is given.
pub fn number_row(title: &str, subtitle: &str, min: f64, max: f64, step: f64) -> (adw::ActionRow, gtk::SpinButton) {
    let row = adw::ActionRow::builder().title(glib::markup_escape_text(title)).subtitle(glib::markup_escape_text(subtitle)).build();
    let number = gtk::SpinButton::with_range(min, max, step);
    number.set_valign(gtk::Align::Center);
    number.update_property(&[gtk::accessible::Property::Label(title)]);
    row.add_suffix(&number);
    row.set_activatable_widget(Some(&number));
    (row, number)
}

/// The questions on the page and what's drawn for each.
pub struct Form {
    pub questions: Vec<Question>,
    items: Vec<Item>,
    /// Each section's group and the questions in it.
    groups: Vec<(adw::PreferencesGroup, Vec<usize>)>,
    /// What to do when an answer changes.
    on_change: RefCell<Option<Box<dyn Fn()>>>,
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
    /// The answer as a plan holds it (types kept). `None` when it's empty, unless
    /// that leaves out a default.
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
    pub fn new(questions: Vec<Question>) -> Rc<Form> {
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
            let form = Form { questions, items, groups, on_change: RefCell::new(None) };
            for i in 0..form.items.len() {
                form.show_problem(i, None);
            }
            form.refresh();
            form
        })
    }

    /// The sections, to put on a page.
    pub fn groups(&self) -> impl Iterator<Item = &adw::PreferencesGroup> {
        self.groups.iter().map(|(group, _)| group)
    }

    /// Call `f` whenever an answer changes.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.on_change.borrow_mut() = Some(Box::new(f));
    }

    /// Check every answer as an install does. The problems show under their rows,
    /// and the first gets the focus, which scrolls it into view. Returns the
    /// answers if there are none.
    pub fn checked(&self) -> Option<Map<String, Value>> {
        let answers = self.asked_answers();
        for i in 0..self.items.len() {
            self.show_problem(i, None);
        }
        let mut first = None;
        for p in &survey::check_answers(&self.questions, &answers) {
            if let Some(i) = self.questions.iter().position(|q| q.id == p.id) {
                self.show_problem(i, Some(&p.message));
                first = first.or(Some(i));
            }
        }
        match first {
            Some(i) => {
                self.items[i].row.grab_focus();
                None
            }
            None => Some(answers),
        }
    }

    /// Every answer given, asked or not.
    pub fn answers(&self) -> Map<String, Value> {
        self.questions
            .iter()
            .zip(&self.items)
            .filter_map(|(q, item)| (item.value)().map(|v| (q.id.clone(), v)))
            .collect()
    }

    /// The answers to the questions that are asked: what goes in the plan.
    pub fn asked_answers(&self) -> Map<String, Value> {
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
        if let Some(f) = &*self.on_change.borrow() {
            f();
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
            let suggests = !picked.is_empty();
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
                (suggests || !on.is_empty()).then_some(Value::Array(on))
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
            let suggests = default_text.as_ref().is_some_and(|d| !d.is_empty());
            let value = move || {
                let t = r2.text();
                (suggests || !t.is_empty()).then(|| Value::String(t.to_string()))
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
pub fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
