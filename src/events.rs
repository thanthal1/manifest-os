//! Progress events for front-ends: one JSON object per line, written to the
//! file or pipe given by `manifest-os provision --events PATH`.
//!
//! The human-readable log stays on stdout and stderr, unchanged. Events are a
//! separate channel, so a front-end draws progress from them and shows the log
//! as text, without parsing it. The contract is in docs/front-ends.md.
//!
//! Without `--events` nothing is written, and the installer behaves exactly as
//! before.

use serde::Serialize;
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;

/// The installer's fixed stages, in order. Progress is counted in these: they
/// don't change with the manifest, while the steps inside them do.
pub const STAGES: [&str; 6] = [
    "Checking this computer",
    "Preparing the disk",
    "Installing the base system",
    "Applying your setup",
    "Converting to Bedrock Linux",
    "Finishing",
];

/// One event. Serialized with an `"event"` tag, for example
/// `{"event":"stage","index":2,"total":6,"title":"Preparing the disk"}`.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event<'a> {
    /// The install began. Never includes the password.
    Started { disk: &'a str, manifest: &'a str, firmware: &'a str, dry_run: bool, stages: &'a [&'a str] },
    /// A stage began. `index` counts from 1.
    Stage { index: usize, total: usize, title: &'a str },
    /// A step began inside the current stage: the same titles the log shows in
    /// brackets.
    Step { title: &'a str },
    /// Something went wrong that the install carried on without. `message` says
    /// what, and what the person can do about it.
    Warning { message: &'a str },
    /// The install log was copied to `path`: onto the installed system
    /// (`target`), or a USB stick (`usb`).
    LogSaved { path: &'a str, place: &'a str },
    /// At the next start the computer asks, on a blue screen, whether to trust
    /// the new system's key, and for this code.
    SecureBoot { code: &'a str },
    /// The install finished. `reboot` is true when the machine reboots next.
    Finished { reboot: bool },
    /// The install stopped. `message` is the error, as the log shows it.
    Failed { message: &'a str },
}

static SINK: Mutex<Option<File>> = Mutex::new(None);

/// Send events to `path` from now on. A FIFO works, and so does `/dev/fd/N`
/// for a pipe the front-end opened. Created if missing; appended to if not.
pub fn open(path: &std::path::Path) -> std::io::Result<()> {
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
    Ok(())
}

/// Write one event, if events are on. Best-effort: a front-end that went away
/// must never stop an install that's under way.
pub fn emit(event: &Event) {
    let mut sink = SINK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(file) = sink.as_mut() {
        let _ = writeln!(file, "{}", line(event, now()));
        let _ = file.flush();
    }
}

/// Seconds since the Unix epoch, with milliseconds.
fn now() -> f64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (t.as_millis() as f64) / 1000.0
}

/// One event as a JSON line, stamped with `at`: when it happened, in seconds
/// since the Unix epoch. A front-end can show elapsed time from it, and a
/// test can time each stage.
fn line(event: &Event, at: f64) -> String {
    // Appended to the serialized object, so `event` stays the first key.
    let json = serde_json::to_string(event).unwrap_or_else(|_| "{}".into());
    let body = json.strip_suffix('}').unwrap_or(&json);
    let sep = if body.ends_with('{') { "" } else { "," };
    format!("{body}{sep}\"at\":{at}}}")
}

/// Begin stage `index` (counting from 1) of [`STAGES`].
pub fn stage(index: usize) {
    let title = STAGES[index - 1];
    println!("\n== {title}");
    let _ = std::io::stdout().flush();
    emit(&Event::Stage { index, total: STAGES.len(), title });
}

/// Begin a step: print its `[title]` to the log, and send it as an event.
pub fn step(title: &str) {
    println!("\n[{title}]");
    let _ = std::io::stdout().flush();
    emit(&Event::Step { title });
}

/// Something went wrong that doesn't stop the install: say so in the log, and
/// to the front-end, which shows it when the install ends.
pub fn warn(message: &str) {
    println!("  · warning: {message}");
    let _ = std::io::stdout().flush();
    emit(&Event::Warning { message });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_tagged_json_lines() {
        let e = serde_json::to_string(&Event::Stage { index: 2, total: 6, title: "Preparing the disk" }).unwrap();
        assert_eq!(e, r#"{"event":"stage","index":2,"total":6,"title":"Preparing the disk"}"#);
        let e = serde_json::to_string(&Event::Failed { message: "no disk" }).unwrap();
        assert_eq!(e, r#"{"event":"failed","message":"no disk"}"#);
    }

    #[test]
    fn every_line_says_when() {
        let l = line(&Event::Step { title: "Partitioning" }, 1766350000.25);
        assert!(l.starts_with(r#"{"event":"step","#), "{l}");
        let v: serde_json::Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["event"], "step");
        assert_eq!(v["title"], "Partitioning");
        assert_eq!(v["at"], 1766350000.25);
    }
}
