//! What an install needs, and nothing more: a **disk** to build on and a
//! **manifest** that says what the system is.
//!
//! Everything the person chooses about the installed system (their account,
//! hostname, answers to the manifest's survey) is written *into* the staged
//! manifest as ordinary fields, and the `manifest` engine applies it. The
//! installer never configures the installed system itself. See the build
//! philosophy in README.md: fix the engine, not the OS.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What Manifest OS itself puts under every setup (its name and logo, and no
/// wait at Bedrock's boot menu), as a manifest like any other. A setup that
/// declares the same thing wins.
const BASE: &str = include_str!("../assets/base.json");

/// One install, as every front-end hands it to the installer: written as JSON
/// and passed to `manifest-os provision --plan plan.json` (see the contract in
/// docs/front-ends.md). Unknown fields are an error, so a front-end's typo
/// fails loudly instead of being ignored.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallPlan {
    /// The whole disk to erase, e.g. `/dev/sda`.
    pub disk: String,
    /// The manifest to apply: a local path, an http(s) URL, or the name of one
    /// bundled on the ISO (`/usr/share/manifest-os/examples/<name>.json`).
    pub manifest: String,
    /// The person's account, merged into the manifest's `users` as its first
    /// (primary) user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    /// Overrides the manifest's `system.hostname`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Answers to the manifest's survey questions, by question id. Values keep
    /// their JSON type (`true`, `8080`, `["a", "b"]`), as the engine's checks
    /// for `boolean`, `number` and `multiselect` questions expect.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub answers: serde_json::Map<String, serde_json::Value>,
}

impl InstallPlan {
    /// Write the person's choices into a manifest, as `provision` does to the
    /// staged one: the base manifest underneath, a bootloader if it has none,
    /// the account as the first user (with root locked beside it), and the
    /// hostname. Survey answers aren't
    /// written here: the engine fills them in. Returns what changed, as
    /// sentences.
    pub fn write_into(&self, doc: &mut Value) -> Result<Vec<String>> {
        let mut notes = Vec::new();
        let obj = doc.as_object_mut().context("the manifest is not a JSON object")?;

        let base: Value = serde_json::from_str(BASE).context("the base manifest is not JSON")?;
        manifest::plugins::layer_under(obj, base.as_object().context("the base manifest is not a JSON object")?);

        if !obj.contains_key("boot") {
            obj.insert("boot".into(), serde_json::json!({ "loader": "grub" }));
            notes.push("no bootloader declared: added GRUB".to_string());
        }

        if let Some(acct) = &self.account {
            let name = username_from(&acct.username);
            if name.is_empty() {
                bail!("`{}` isn't a usable username", acct.username);
            }
            let users = obj.entry("users").or_insert_with(|| serde_json::json!([]));
            let list = users.as_array_mut().context("`users` in the manifest is not a list")?;
            let old = list.first().and_then(|u| u.get("name")).and_then(|n| n.as_str()).map(str::to_string);
            if list.is_empty() {
                list.push(serde_json::json!({ "name": name }));
            }
            let primary = list[0].as_object_mut().context("the manifest's first user is not an object")?;
            primary.insert("name".into(), name.clone().into());
            primary.insert("password".into(), acct.password.clone().into());
            primary.insert("sudo".into(), true.into());
            if let Some(full) = acct.full_name.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
                primary.insert("full_name".into(), full.into());
            }
            let groups = primary.entry("groups").or_insert_with(|| serde_json::json!([]));
            if let Some(g) = groups.as_array_mut() {
                if !g.iter().any(|v| v == "wheel") {
                    g.push("wheel".into());
                }
            }
            // D7: root is locked, and the person's account administers the
            // system. A manifest that says what root is keeps its say.
            if !list.iter().any(|u| u.get("name").and_then(|n| n.as_str()) == Some("root")) {
                list.push(serde_json::json!({ "name": "root", "locked": true }));
                notes.push(format!("root is locked: `{name}` administers the system with sudo"));
            }
            match old {
                Some(old) if old != name => {
                    repoint_home(obj, &old, &name);
                    notes.push(format!("the manifest's user `{old}` is now `{name}`, so your account gets its setup"));
                }
                _ => notes.push(format!("`{name}` is the primary user, with sudo")),
            }
        }

        if let Some(host) = self.hostname.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
            let system = obj.entry("system").or_insert_with(|| serde_json::json!({}));
            if let Some(sys) = system.as_object_mut() {
                sys.insert("hostname".into(), host.into());
                notes.push(format!("hostname: {host}"));
            }
        }
        Ok(notes)
    }

    /// The manifest this plan installs, from the picked one's text: the
    /// choices written in, then the survey answers filled in by the engine.
    /// It's what the system keeps as its manifest (hardware conditions
    /// aside, which are settled on the machine). For a review page.
    pub fn installed_manifest(&self, raw: &str) -> Result<Value> {
        let mut doc: Value = serde_json::from_str(raw).context("the manifest is not JSON")?;
        self.write_into(&mut doc)?;
        let rendered = manifest::survey::render(&serde_json::to_string(&doc)?, &self.answers)?;
        Ok(serde_json::from_str(&rendered)?)
    }
}

/// Manifests name their primary user's home in file paths and owners
/// (`/home/alice/…`, `alice:alice`), so renaming the user means rewriting them.
/// Engine gap: a manifest should be able to refer to "the primary user"
/// instead (see HANDOFF.md, "Engine gaps found by the rewrite").
fn repoint_home(obj: &mut serde_json::Map<String, Value>, old: &str, new: &str) {
    let Some(files) = obj.get_mut("files").and_then(|f| f.as_array_mut()) else {
        return;
    };
    let (old_home, new_home) = (format!("/home/{old}/"), format!("/home/{new}/"));
    let old_owner = format!("{old}:{old}");
    for f in files.iter_mut().filter_map(|f| f.as_object_mut()) {
        if let Some(rest) = f.get("path").and_then(|p| p.as_str()).and_then(|p| p.strip_prefix(&old_home)) {
            let path = format!("{new_home}{rest}");
            f.insert("path".into(), path.into());
        }
        if f.get("owner").and_then(|o| o.as_str()) == Some(old_owner.as_str()) {
            f.insert("owner".into(), format!("{new}:{new}").into());
        }
    }
}

/// The primary account. Lands in the manifest as
/// `{ "name", "password", "full_name", "groups": ["wheel"], "sudo": true }`,
/// with root locked beside it (unless the manifest says what root is).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub username: String,
    pub password: String,
    /// The person's name, shown on the login screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_name: Option<String>,
}

/// The username the installer makes of `raw`: lowercase letters, digits, `_`
/// and `-`, starting with a letter or `_`. A front-end shows this when it
/// differs from what was typed.
pub fn username_from(raw: &str) -> String {
    let s: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-').to_string()
}

/// A username to suggest from a full name: its first word, cleaned up.
/// "Ada Lovelace" → "ada".
pub fn username_for(full_name: &str) -> String {
    full_name.split_whitespace().map(username_from).find(|w| !w.is_empty()).unwrap_or_default()
}

/// What's wrong with a username, if anything, as a person would read it.
pub fn username_problem(username: &str) -> Option<String> {
    let clean = username_from(username);
    if username.trim().is_empty() {
        Some("Choose a username.".into())
    } else if clean.is_empty() {
        Some("A username needs a letter. Use lowercase letters, digits, - and _.".into())
    } else if clean != username {
        Some(format!("Use lowercase letters, digits, - and _, starting with a letter: `{clean}`, say."))
    } else if clean.len() > 32 {
        Some("A username can be at most 32 characters.".into())
    } else if matches!(clean.as_str(), "root" | "bin" | "daemon" | "nobody" | "mail" | "ftp" | "http" | "dbus") {
        Some(format!("`{clean}` is taken by the system. Choose another."))
    } else {
        None
    }
}

/// What's wrong with a computer name, if anything: 1 to 63 lowercase
/// letters, digits and hyphens, not starting or ending with a hyphen.
pub fn hostname_problem(hostname: &str) -> Option<String> {
    let h = hostname.trim();
    if h.is_empty() {
        Some("Give the computer a name.".into())
    } else if h.len() > 63 {
        Some("A computer name can be at most 63 characters.".into())
    } else if !h.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        Some("Use lowercase letters, digits and hyphens.".into())
    } else if h.starts_with('-') || h.ends_with('-') {
        Some("A computer name can't start or end with a hyphen.".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_keeps_answer_types_and_round_trips() {
        let raw = r#"{"disk":"/dev/vda","manifest":"sway-pro",
            "account":{"username":"ada","password":"pw"},
            "answers":{"tz":"Europe/Dublin","autologin":true,"port":8080}}"#;
        let plan: InstallPlan = serde_json::from_str(raw).unwrap();
        assert_eq!(plan.answers["autologin"], serde_json::Value::Bool(true));
        assert_eq!(plan.answers["port"], serde_json::json!(8080));
        let again: InstallPlan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(again.answers, plan.answers);
        assert_eq!(again.account.unwrap().username, "ada");
    }

    #[test]
    fn a_misspelt_field_is_an_error() {
        let err = serde_json::from_str::<InstallPlan>(r#"{"disk":"/dev/vda","manifest":"x","hostnmae":"box"}"#);
        assert!(err.unwrap_err().to_string().contains("hostnmae"));
    }

    #[test]
    fn names_are_checked_as_the_install_will_use_them() {
        assert_eq!(username_from("  Ada Lovelace "), "adalovelace");
        assert_eq!(username_from("9-bob"), "bob");
        assert_eq!(username_from("!!!"), "");
        assert_eq!(username_for("Ada Lovelace"), "ada");
        assert_eq!(username_for("  Zoë "), "zo");
        assert_eq!(username_problem("ada"), None);
        assert!(username_problem("Ada").unwrap().contains("`ada`"));
        assert!(username_problem("root").unwrap().contains("taken"));
        assert_eq!(hostname_problem("ada-laptop"), None);
        assert!(hostname_problem("Ada's PC").is_some());
        assert!(hostname_problem("-x").is_some());
    }

    #[test]
    fn the_installed_manifest_has_the_choices_and_answers() {
        let raw = r#"{"schema_version":"1.0.0",
            "users":[{"name":"demo","shell":"/bin/zsh"}],
            "files":[{"path":"/home/demo/.zshrc","content":"x","owner":"demo:demo"}],
            "survey":[{"id":"editor","type":"text","label":"Editor","default":"vim"}],
            "packages":["{{editor}}"]}"#;
        let plan = InstallPlan {
            disk: "/dev/vda".into(),
            manifest: "x".into(),
            account: Some(Account { username: "ada".into(), password: "pw".into(), full_name: Some("Ada L".into()) }),
            hostname: Some("box".into()),
            answers: serde_json::json!({"editor": "helix", "system.timezone": "UTC"}).as_object().unwrap().clone(),
        };
        let m = plan.installed_manifest(raw).unwrap();
        assert_eq!(m["users"][0]["name"], "ada");
        assert_eq!(m["users"][0]["full_name"], "Ada L");
        assert_eq!(m["users"][0]["shell"], "/bin/zsh");
        assert_eq!(m["users"][1], serde_json::json!({"name": "root", "locked": true}));
        assert_eq!(m["files"][0]["path"], "/home/ada/.zshrc");
        assert_eq!(m["system"]["hostname"], "box");
        assert_eq!(m["system"]["timezone"], "UTC");
        assert_eq!(m["packages"][0], "helix");
        assert_eq!(m["boot"]["loader"], "grub");
        assert_eq!(m["branding"]["name"], "Manifest OS");
    }

    #[test]
    fn a_manifest_can_name_its_own_system() {
        let plan: InstallPlan = serde_json::from_str(r#"{"disk":"/dev/vda","manifest":"x"}"#).unwrap();
        let m = plan.installed_manifest(r#"{"schema_version":"1.0.0","branding":{"name":"Mine"}}"#).unwrap();
        assert_eq!(m["branding"], serde_json::json!({"name": "Mine"}));
        let m = plan.installed_manifest(r#"{"schema_version":"1.0.0"}"#).unwrap();
        let m = manifest::manifest::Manifest::from_str(&m.to_string()).unwrap();
        assert_eq!(m.branding.unwrap().id(), "manifestos");
        assert_eq!(m.bedrock["init"]["timeout"], 0);
    }

    #[test]
    fn renaming_the_user_repoints_their_files() {
        let mut doc = serde_json::json!({
            "files": [
                { "path": "/home/alice/.config/x", "owner": "alice:alice" },
                { "path": "/etc/y", "owner": "root:root" }
            ]
        });
        repoint_home(doc.as_object_mut().unwrap(), "alice", "ada");
        assert_eq!(doc["files"][0]["path"], "/home/ada/.config/x");
        assert_eq!(doc["files"][0]["owner"], "ada:ada");
        assert_eq!(doc["files"][1]["path"], "/etc/y");
    }
}
