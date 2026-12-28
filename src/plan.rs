//! What an install needs, and nothing more: a **disk** to build on and a
//! **manifest** that says what the system is.
//!
//! Everything the person chooses about the installed system (their account,
//! hostname, answers to the manifest's survey) is written *into* the staged
//! manifest as ordinary fields, and the `manifest` engine applies it. The
//! installer never configures the installed system itself. See the build
//! philosophy in README.md: fix the engine, not the OS.

use crate::alongside::Alongside;
use crate::live::JoinedWifi;
use crate::storage::{Filesystem, Storage};
use manifest::base::{Base, Spec};
use manifest::follow::Follow;
use anyhow::{bail, Context, Result};
use manifest::disk::Wanted;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// What Manifest OS itself puts under every setup (its name and logo, restore
/// points, and no wait at Bedrock's boot menu), as a manifest like any other. A
/// setup that declares the same thing wins.
const BASE: &str = include_str!("../assets/base.json");

fn put_base_under(manifest: &mut Map<String, Value>) -> Result<()> {
    let base: Value = serde_json::from_str(BASE).context("the base manifest is not JSON")?;
    manifest::plugins::layer_under(manifest, base.as_object().context("the base manifest is not a JSON object")?);
    Ok(())
}

/// The distro a manifest's system is built on.
fn base_of(manifest: &Map<String, Value>) -> Result<Base> {
    let spec: Spec = manifest.get("base").map(|b| serde_json::from_value(b.clone())).transpose()?.unwrap_or_default();
    Ok(spec.distro)
}

/// What the setup `raw`, with the base manifest under it, would like of a disk
/// with these answers. For [`InstallPlan::settled`], and for a front-end's disk
/// page to start from.
pub fn wanted(raw: &str, answers: &Map<String, Value>) -> Result<Wanted> {
    let mut doc: Value = serde_json::from_str(raw).context("the manifest is not JSON")?;
    put_base_under(doc.as_object_mut().context("the manifest is not a JSON object")?)?;
    manifest::disk::wanted(&doc.to_string(), answers)
}

/// One install, as every front-end hands it to the installer: written as JSON
/// and passed to `manifest-os provision --plan plan.json` (see the contract in
/// docs/front-ends.md). Unknown fields are an error, so a front-end's typo
/// fails loudly instead of being ignored.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallPlan {
    /// The whole disk to install to, e.g. `/dev/sda`. It's erased, unless
    /// `alongside` says otherwise.
    pub disk: String,
    /// Keep what's on the disk, and install beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alongside: Option<Alongside>,
    /// How the disk is laid out: filesystem, encryption, a separate `/home`,
    /// a swap partition. What's left out is as the setup asks for, or else one
    /// filesystem filling the disk: btrfs where that can start, else ext4.
    #[serde(default, skip_serializing_if = "is_default")]
    pub storage: Storage,
    /// The manifest to apply: a local path, one on GitHub or at another address,
    /// as the engine takes it, or the name of one bundled on the ISO
    /// (`/usr/share/manifest-os/examples/<name>.json`).
    pub manifest: String,
    /// The distro to build the system on, as the manifest's `base` says it:
    /// `"debian"`. For a setup that leaves that open, which the engine then
    /// rewrites for it ([`manifest::port`]). Left out, it's as the setup says, or
    /// Arch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Spec>,
    /// The repository the installed system is to follow: the manifest's `follow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<Follow>,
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
    /// Set the system up to start with Secure Boot on. Left out, that's done if
    /// it's on now. It always is then: the computer wouldn't start it otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure_boot: Option<bool>,
    /// A package mirror to try before the others, as pacman writes one
    /// (`http://mirror.lan/$repo/os/$arch`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
    /// Whether the installed system joins the Wi-Fi network the live one is on, by
    /// itself and with its password. Left out, it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_wifi: Option<bool>,
}

fn is_default(storage: &Storage) -> bool {
    *storage == Storage::default()
}

impl InstallPlan {
    /// The plan with what nobody chose about the disk filled in: from what the
    /// setup `wants` of one ([`wanted`]), as far as a computer that goes on having
    /// the systems `kept` can start from it. `disk` is as in
    /// [`InstallPlan::layout_problem`]. Returns what the setup doesn't get, too, as
    /// sentences.
    pub fn settled(&self, uefi: bool, kept: &[String], wants: &Wanted, disk: Option<&crate::live::Disk>) -> Result<(InstallPlan, Vec<String>)> {
        let mut plan = self.clone();
        let mut notes = Vec::new();
        if self.storage.settled {
            return Ok((plan, notes));
        }
        let storage = &mut plan.storage;
        storage.settled = true;
        let stays = self.alongside.is_some() || !kept.is_empty();
        if storage.filesystem.is_none() {
            let fits = Storage::fitting_filesystem(uefi, stays, wants);
            storage.filesystem = Some(fits);
            if wants.filesystem() == Some("btrfs") && fits != Filesystem::Btrfs {
                let why = if uefi { "its boot menu couldn't list the other system" } else { "it needs a computer that starts with UEFI" };
                notes.push(match wants.disk.filesystem {
                    Some(_) => format!("the setup asks for btrfs, but {why}: using {}", fits.name()),
                    None => format!("the setup asks for restore points. They need btrfs, but {why}: using {}", fits.name()),
                });
            }
        }
        let wants = &wants.disk;
        if wants.encrypted == Some(true) && storage.passphrase.is_none() {
            // Left out without a word, someone would think their files are safe.
            bail!(
                "the setup asks for an encrypted disk: give the plan's `storage` a `passphrase`, or `\"settled\": true` \
                 to go without encryption"
            );
        }
        let bytes = match (&self.alongside, disk) {
            (Some(beside), Some(disk)) => beside.bytes(disk).unwrap_or(disk.size_bytes),
            (_, disk) => disk.map_or(u64::MAX, |d| d.size_bytes),
        };
        let without = storage.clone();
        if wants.separate_home == Some(true) && storage.root_gb.is_none() {
            storage.root_gb = Some(Storage::suggested_sizes(bytes).0);
        }
        if storage.swap_gb.is_none() {
            storage.swap_gb = wants.swap_gb.filter(|gb| *gb > 0);
        }
        if *storage != without && storage.problem(bytes, uefi).is_some() && without.problem(bytes, uefi).is_none() {
            *storage = without;
            notes.push("the setup asks for more partitions than fit on this disk: going without them".into());
        }
        Ok((plan, notes))
    }

    /// What's wrong with the disk choices, if anything, as a person would read
    /// it. `disk` is `None` only in a dry run that names one that isn't here.
    pub fn layout_problem(&self, disk: Option<&crate::live::Disk>, uefi: bool) -> Option<String> {
        let Some(beside) = &self.alongside else {
            return self.storage.problem(disk.map_or(u64::MAX, |d| d.size_bytes), uefi);
        };
        if self.storage.kind() == Filesystem::Btrfs {
            // It starts with systemd-boot, which can't start what's on another
            // EFI partition.
            return Some("With btrfs, the boot menu can't list the other system. Choose ext4 or XFS.".into());
        }
        match disk.map(|d| beside.bytes(d)) {
            Some(Err(problem)) => Some(problem),
            Some(Ok(bytes)) => self.storage.problem(bytes, uefi),
            None => self.storage.problem(u64::MAX, uefi),
        }
    }

    /// Write the person's choices into a manifest, as `provision` does to the
    /// staged one: the base manifest underneath, a bootloader if it has none,
    /// the account as the first user (with root locked beside it), and the
    /// hostname. `kept` are the other systems the computer goes on having
    /// ([`crate::live::systems_kept`]), which the boot menu lists. Survey
    /// answers aren't written here: the engine fills them in. Returns what
    /// changed, as sentences.
    pub fn write_into(&self, doc: &mut Value, kept: &[String]) -> Result<Vec<String>> {
        self.write_into_on(doc, kept, manifest::secureboot::on())
    }

    /// [`InstallPlan::write_into`], on a computer that checks signatures or not.
    fn write_into_on(&self, doc: &mut Value, kept: &[String], secure_boot_on: bool) -> Result<Vec<String>> {
        let mut notes = Vec::new();
        let obj = doc.as_object_mut().context("the manifest is not a JSON object")?;

        // Before Manifest OS's own, which knows its bases.
        if let Some(base) = &self.base {
            notes.extend(manifest::port::to(obj, base, None)?);
        }
        put_base_under(obj)?;

        if let Some(follow) = &self.follow {
            obj.insert("follow".into(), serde_json::to_value(follow)?);
        }
        if !obj.contains_key("boot") {
            obj.insert("boot".into(), serde_json::json!({ "loader": "grub" }));
            notes.push("no bootloader declared: added GRUB".to_string());
        }
        let btrfs = self.storage.kind() == Filesystem::Btrfs;
        // GRUB can't open an encrypted disk for a kernel that's on it, which it is
        // where the EFI partition isn't /boot. Without UEFI there's a partition for
        // that, and the engine takes GRUB whatever this says.
        let apart = base_of(obj)?.esp() != "/boot";
        let sealed = self.storage.passphrase.is_some() && apart;
        // Nor do those bases' own GRUBs start a kernel that's signed with this
        // computer's key.
        let checked = apart && (secure_boot_on || self.secure_boot == Some(true));
        if btrfs || sealed || checked {
            if let Some(boot) = obj.get_mut("boot").and_then(|b| b.as_object_mut()) {
                if boot.insert("loader".into(), "systemd-boot".into()).as_ref().and_then(Value::as_str) != Some("systemd-boot") {
                    let what = if btrfs { "btrfs" } else if sealed { "an encrypted disk" } else { "a system with Secure Boot on this base" };
                    notes.push(format!("{what} starts with systemd-boot, not GRUB"));
                }
            }
        }
        // Nor does it say the system has restore points where it can't. Left out
        // and not 0, so that installing from it on btrfs brings them back.
        if let Some(system) = obj.get_mut("system").and_then(Value::as_object_mut) {
            let wanted = system.get("restore_points").is_some_and(|n| !n.is_null() && *n != 0);
            if wanted && btrfs {
                notes.push("the boot menu keeps the system as it was before the last updates".to_string());
            } else if wanted {
                system.remove("restore_points");
                notes.push(format!("no restore points in the boot menu: they need btrfs, and this is {}", self.storage.kind().name()));
            }
        }

        // From here on the manifest says what the disk is, not what it would like.
        obj.insert("disk".into(), serde_json::to_value(self.storage.as_disk())?);

        if secure_boot_on || self.secure_boot.is_some() {
            let wanted = secure_boot_on || self.secure_boot == Some(true);
            if let Some(boot) = obj.get_mut("boot").and_then(|b| b.as_object_mut()) {
                if wanted || boot.contains_key("secure_boot") {
                    boot.insert("secure_boot".into(), wanted.into());
                }
            }
            if wanted {
                notes.push("starts with Secure Boot on, once this computer is told to trust its key".to_string());
            }
        }

        if !kept.is_empty() {
            if let Some(boot) = obj.get_mut("boot").and_then(|b| b.as_object_mut()) {
                boot.entry("other_systems").or_insert(true.into());
                notes.push(if boot.get("loader") != Some(&"grub".into()) {
                    format!("the boot menu can't list {}: start it from the computer's own boot menu", kept.join(" and "))
                } else {
                    format!("the boot menu lists {} too", kept.join(" and "))
                });
            }
            if kept.iter().any(|s| s == "Windows") {
                let system = obj.entry("system").or_insert_with(|| serde_json::json!({}));
                if let Some(system) = system.as_object_mut() {
                    system.entry("hardware_clock").or_insert("local".into());
                    notes.push("the computer's clock keeps local time, as Windows expects".to_string());
                }
            }
        }

        if let Some(acct) = &self.account {
            let name = username_from(&acct.username);
            if name.is_empty() {
                bail!("`{}` isn't a usable username", acct.username);
            }
            let users = obj.entry("users").or_insert_with(|| serde_json::json!([]));
            let list = users.as_array_mut().context("`users` in the manifest is not a list")?;
            if list.is_empty() {
                list.push(serde_json::json!({ "name": name }));
            }
            let primary = list[0].as_object_mut().context("the manifest's first user is not an object")?;
            // One the manifest named is renamed below, with their files.
            primary.entry("name").or_insert_with(|| name.clone().into());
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
            match manifest::users::rename_main_user(obj, &name) {
                Some(old) => notes.push(format!("the manifest's user `{old}` is now `{name}`, so your account gets its setup")),
                None => notes.push(format!("`{name}` is the primary user, with sudo")),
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

    /// Write the Wi-Fi network this computer is on into a manifest too, unless the
    /// plan says not to. Returns what that does, as a sentence. It's apart from
    /// [`InstallPlan::write_into`] because it's about the live system.
    pub fn write_wifi_into(&self, doc: &mut Value, joined: Option<&JoinedWifi>) -> Option<String> {
        let joined = joined.filter(|_| self.keep_wifi != Some(false))?;
        let entry = match &joined.entry {
            Ok(entry) => entry,
            Err(why) => return Some(format!("the installed system won't know the Wi-Fi network {}: {why}", joined.ssid)),
        };
        let network = doc.as_object_mut()?.entry("network").or_insert_with(|| serde_json::json!({}));
        let list = network.as_object_mut()?.entry("wifi").or_insert_with(|| serde_json::json!([])).as_array_mut()?;
        // This is what works here, whatever the setup knew of it.
        list.retain(|w| w["ssid"] != entry["ssid"]);
        list.push(entry.clone());
        Some(format!("the installed system joins the Wi-Fi network {} by itself", joined.ssid))
    }

    /// The manifest this plan installs, from the picked one's text: the
    /// choices written in, then the survey answers filled in by the engine.
    /// The system keeps it with the answers beside the questions instead, so that
    /// one can be changed later (`manifest answers`). For a review page.
    pub fn installed_manifest(&self, raw: &str, kept: &[String]) -> Result<Value> {
        let mut doc: Value = serde_json::from_str(raw).context("the manifest is not JSON")?;
        self.write_into(&mut doc, kept)?;
        let rendered = manifest::survey::render(&serde_json::to_string(&doc)?, &self.answers)?;
        Ok(serde_json::from_str(&rendered)?)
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
    fn the_wifi_goes_along_unless_its_not_wanted() {
        let joined = |entry| JoinedWifi { ssid: "Home".into(), entry };
        let home = joined(Ok(serde_json::json!({"ssid": "Home", "password": "correct horse"})));
        let plan = |more: &str| serde_json::from_str::<InstallPlan>(&format!(r#"{{"disk":"/dev/vda","manifest":"x"{more}}}"#)).unwrap();
        let written = |plan: &InstallPlan, raw: &str, joined: Option<&JoinedWifi>| {
            let mut doc = plan.installed_manifest(raw, &[]).unwrap();
            let said = plan.write_wifi_into(&mut doc, joined);
            (doc["network"]["wifi"].clone(), said.unwrap_or_default(), doc)
        };
        let bare = r#"{"schema_version":"1.0.0"}"#;
        let (wifi, said, doc) = written(&plan(""), bare, Some(&home));
        assert_eq!(wifi, serde_json::json!([{"ssid": "Home", "password": "correct horse"}]));
        assert!(said.contains("Home") && !said.contains("horse"), "{said}");
        // Which brings what it takes to be online.
        let m = manifest::load::load(&doc.to_string(), &Map::new(), false).unwrap().manifest;
        manifest::install::check(&m).unwrap();
        assert!(manifest::advice::warnings(&m).is_empty());

        let theirs = r#"{"schema_version":"1.0.0","network":{"wifi":[{"ssid":"Work","password":"at the office"},{"ssid":"Home"}]}}"#;
        let (wifi, ..) = written(&plan(""), theirs, Some(&home));
        assert_eq!((&wifi[0]["ssid"], &wifi[1]["password"], wifi.as_array().unwrap().len()), (&"Work".into(), &"correct horse".into(), 2));

        assert_eq!(written(&plan(r#","keep_wifi":false"#), bare, Some(&home)).0, Value::Null);
        assert_eq!(written(&plan(""), bare, None).0, Value::Null);
        let (wifi, said, _) = written(&plan(""), bare, Some(&joined(Err("it's an enterprise network".into()))));
        assert!(wifi.is_null() && said.contains("enterprise"), "{said}");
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
            alongside: None,
            storage: Storage::default(),
            manifest: "x".into(),
            base: None,
            account: Some(Account { username: "ada".into(), password: "pw".into(), full_name: Some("Ada L".into()) }),
            hostname: Some("box".into()),
            answers: serde_json::json!({"editor": "helix", "system.timezone": "UTC"}).as_object().unwrap().clone(),
            secure_boot: None,
            mirror: None,
            keep_wifi: None,
            follow: None,
        };
        let m = plan.installed_manifest(raw, &[]).unwrap();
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
    fn the_base_is_a_choice() {
        let raw = r#"{"schema_version":"1.0.0","desktop":"sway","system":{"kernel":"cachy"},"packages":["firefox","adw-gtk-theme"]}"#;
        let plan: InstallPlan = serde_json::from_str(r#"{"disk":"/dev/x","manifest":"y","base":"debian"}"#).unwrap();
        let m = plan.installed_manifest(raw, &[]).unwrap();
        assert_eq!((m["base"].clone(), &m["packages"]), ("debian".into(), &serde_json::json!(["firefox-esr", "arch:adw-gtk-theme"])));
        assert!(m["system"].get("kernel").is_none() && m["branding"]["name"] == "Manifest OS");
        // As it goes into the plan's file and out again, a mirror included.
        let sent = serde_json::to_string(&plan).unwrap();
        assert_eq!(serde_json::from_str::<InstallPlan>(&sent).unwrap().base, plan.base);
        // With Secure Boot, and no btrfs to say so, it still doesn't get GRUB.
        let loader = |plan: &str, on| {
            let mut doc: Value = serde_json::from_str(raw).unwrap();
            serde_json::from_str::<InstallPlan>(plan).unwrap().write_into_on(&mut doc, &[], on).unwrap();
            doc["boot"]["loader"].clone()
        };
        assert_eq!(loader(r#"{"disk":"/dev/x","manifest":"y","base":"debian","storage":{"filesystem":"ext4"}}"#, true), "systemd-boot");
        assert_eq!(loader(r#"{"disk":"/dev/x","manifest":"y","base":"debian","storage":{"filesystem":"ext4"}}"#, false), "grub");
        assert_eq!(loader(r#"{"disk":"/dev/x","manifest":"y","storage":{"filesystem":"ext4"}}"#, true), "grub");
        // One made for Arch can't go elsewhere.
        assert!(plan.installed_manifest(r#"{"schema_version":"1.0.0","base":"arch"}"#, &[]).is_err());
    }

    #[test]
    fn a_system_can_follow_where_its_setup_is_from() {
        let raw = r#"{"schema_version":"1.0.0"}"#;
        let of = |plan: &str| serde_json::from_str::<InstallPlan>(plan).unwrap().installed_manifest(raw, &[]).unwrap();
        let m = of(r#"{"disk":"/dev/vda","manifest":"github.com/a/b","follow":{"source":"https://github.com/a/b","updates":"auto"}}"#);
        let m = manifest::manifest::Manifest::from_str(&m.to_string()).unwrap();
        assert_eq!(m.follow, Some(Follow::at("github.com/a/b", manifest::follow::Updates::Auto).unwrap()));
        // Only if someone said so.
        assert!(of(r#"{"disk":"/dev/vda","manifest":"github.com/a/b"}"#).get("follow").is_none());
    }

    #[test]
    fn a_manifest_can_name_its_own_system() {
        let plan: InstallPlan = serde_json::from_str(r#"{"disk":"/dev/vda","manifest":"x"}"#).unwrap();
        let m = plan.installed_manifest(r#"{"schema_version":"1.0.0","branding":{"name":"Mine"}}"#, &[]).unwrap();
        assert_eq!(m["branding"], serde_json::json!({"name": "Mine"}));
        let m = plan.installed_manifest(r#"{"schema_version":"1.0.0"}"#, &[]).unwrap();
        let m = manifest::manifest::Manifest::from_str(&m.to_string()).unwrap();
        assert_eq!(m.branding.unwrap().id(), "manifestos");
        assert_eq!(m.bedrock["init"]["timeout"], 0);
        assert_eq!(m.system.zram, Some(true));
    }

    fn settled(plan: &str, uefi: bool, kept: &[String], wants: &str) -> Result<(InstallPlan, Vec<String>)> {
        serde_json::from_str::<InstallPlan>(plan).unwrap().settled(uefi, kept, &wants_of(wants, "{}"), None)
    }

    /// What a setup with this `disk` and `system` wants, on top of the base.
    fn wants_of(disk: &str, system: &str) -> Wanted {
        wanted(&format!(r#"{{"schema_version":"1.0.0","disk":{disk},"system":{system}}}"#), &Map::new()).unwrap()
    }

    #[test]
    fn a_setup_can_ask_for_a_kind_of_disk() {
        let (nothing, windows) = (r#"{"disk":"/dev/vda","manifest":"x"}"#, ["Windows".to_string()]);
        let wants = r#"{"filesystem":"btrfs","separate_home":true,"swap_gb":4}"#;
        let (plan, notes) = settled(nothing, true, &[], wants).unwrap();
        assert_eq!(plan.storage.as_disk(), serde_json::from_str(r#"{"filesystem":"btrfs","encrypted":false,"separate_home":true,"swap_gb":4}"#).unwrap());
        assert!(notes.is_empty());
        // Not where it couldn't start, and that's said.
        for (uefi, kept) in [(false, &[][..]), (true, &windows[..])] {
            let (plan, notes) = settled(nothing, uefi, kept, wants).unwrap();
            assert_eq!((plan.storage.kind(), notes.len()), (Filesystem::Ext4, 1));
        }
        // The person comes first, field by field, and once they've seen it all
        // the setup has no say.
        let some = r#"{"disk":"/dev/vda","manifest":"x","storage":{"filesystem":"xfs"}}"#;
        let storage = settled(some, true, &[], wants).unwrap().0.storage;
        assert_eq!((storage.kind(), storage.swap_gb), (Filesystem::Xfs, Some(4)));
        let all = r#"{"disk":"/dev/vda","manifest":"x","storage":{"filesystem":"ext4","settled":true}}"#;
        assert_eq!(settled(all, true, &[], wants).unwrap().0.storage.summary(), "ext4 · not encrypted");
        // Nobody's files are left readable without a word.
        let private = r#"{"encrypted":true}"#;
        assert!(settled(nothing, true, &[], private).unwrap_err().to_string().contains("passphrase"));
        assert!(settled(all, true, &[], private).is_ok());
    }

    #[test]
    fn the_filesystem_nobody_chose_suits_the_computer() {
        let kind = |json: &str, uefi: bool, kept: &[String]| {
            settled(json, uefi, kept, "{}").unwrap().0.storage.filesystem.unwrap()
        };
        let plain = r#"{"disk":"/dev/vda","manifest":"x","storage":{"swap_gb":8}}"#;
        let windows = ["Windows".to_string()];
        assert_eq!(kind(plain, true, &[]), Filesystem::Btrfs);
        assert_eq!(kind(plain, false, &[]), Filesystem::Ext4);
        // On another disk, too: only GRUB can list it.
        assert_eq!(kind(plain, true, &windows), Filesystem::Ext4);
        assert_eq!(kind(r#"{"disk":"/dev/vda","manifest":"x","alongside":{}}"#, true, &[]), Filesystem::Ext4);
        // What someone chose stays.
        assert_eq!(kind(r#"{"disk":"/dev/vda","manifest":"x","storage":{"filesystem":"xfs"}}"#, true, &[]), Filesystem::Xfs);
        assert_eq!(kind(r#"{"disk":"/dev/vda","manifest":"x","storage":{"filesystem":"btrfs"}}"#, true, &windows), Filesystem::Btrfs);
    }

    #[test]
    fn btrfs_comes_from_the_restore_points_the_setup_asks_for() {
        let nothing: InstallPlan = serde_json::from_str(r#"{"disk":"/dev/vda","manifest":"x"}"#).unwrap();
        let settled = |uefi: bool, disk: &str, system: &str| {
            let (plan, notes) = nothing.settled(uefi, &[], &wants_of(disk, system), None).unwrap();
            let raw = format!(r#"{{"schema_version":"1.0.0","system":{system}}}"#);
            (plan.storage.kind(), notes.len(), plan.installed_manifest(&raw, &[]).unwrap()["system"].get("restore_points").cloned())
        };
        // The base manifest asks, for a setup that doesn't say.
        assert_eq!(settled(true, "{}", "{}"), (Filesystem::Btrfs, 0, Some(5.into())));
        assert_eq!(settled(true, "{}", r#"{"restore_points":3}"#), (Filesystem::Btrfs, 0, Some(3.into())));
        // One that wants none has no use for btrfs, unless it names it.
        assert_eq!(settled(true, "{}", r#"{"restore_points":0}"#), (Filesystem::Ext4, 0, Some(0.into())));
        assert_eq!(settled(true, r#"{"filesystem":"btrfs"}"#, r#"{"restore_points":0}"#), (Filesystem::Btrfs, 0, Some(0.into())));
        // Where there can't be any, the manifest doesn't say there are.
        assert_eq!(settled(true, r#"{"filesystem":"xfs"}"#, "{}"), (Filesystem::Xfs, 0, None));
        assert_eq!(settled(false, "{}", r#"{"restore_points":3}"#), (Filesystem::Ext4, 1, None));
    }

    #[test]
    fn btrfs_never_gets_grub_and_the_passphrase_stays_out_of_the_manifest() {
        let plan: InstallPlan = serde_json::from_str(
            r#"{"disk":"/dev/vda","manifest":"x","storage":{"filesystem":"btrfs","passphrase":"correct horse"}}"#,
        )
        .unwrap();
        for raw in [r#"{"schema_version":"1.0.0"}"#, r#"{"schema_version":"1.0.0","boot":{"loader":"grub","timeout":3}}"#] {
            let m = plan.installed_manifest(raw, &[]).unwrap();
            assert_eq!(m["boot"]["loader"], "systemd-boot");
            assert_eq!(m["system"]["restore_points"], 5);
            assert!(!m.to_string().contains("horse"));
        }
        let own = plan.installed_manifest(r#"{"schema_version":"1.0.0","system":{"restore_points":0}}"#, &[]).unwrap();
        assert_eq!(own["system"]["restore_points"], 0);
    }

    #[test]
    fn secure_boot_is_a_choice_unless_its_on() {
        let written = |plan: &str, own: &str, on: bool| {
            let plan: InstallPlan = serde_json::from_str(plan).unwrap();
            let mut doc: Value = serde_json::from_str(own).unwrap();
            plan.write_into_on(&mut doc, &[], on).unwrap();
            manifest::manifest::Manifest::from_str(&doc.to_string()).unwrap().boot.unwrap().secure_boot
        };
        let (unsaid, yes, no) = (
            r#"{"disk":"/dev/vda","manifest":"x"}"#,
            r#"{"disk":"/dev/vda","manifest":"x","secure_boot":true}"#,
            r#"{"disk":"/dev/vda","manifest":"x","secure_boot":false}"#,
        );
        let plain = r#"{"schema_version":"1.0.0"}"#;
        let has = r#"{"schema_version":"1.0.0","boot":{"loader":"grub","secure_boot":true}}"#;
        assert_eq!(written(unsaid, plain, false), None);
        assert_eq!(written(yes, plain, false), Some(true));
        assert_eq!(written(no, plain, false), None);
        // The setup's own say, and the person's over it.
        assert_eq!(written(unsaid, has, false), Some(true));
        assert_eq!(written(no, has, false), Some(false));
        // It wouldn't start otherwise.
        assert_eq!(written(no, plain, true), Some(true));
        assert_eq!(written(unsaid, plain, true), Some(true));
    }

    #[test]
    fn a_system_that_stays_is_in_the_boot_menu() {
        let plan: InstallPlan =
            serde_json::from_str(r#"{"disk":"/dev/sda","manifest":"x","alongside":{"shrink":"/dev/sda3","gb":60}}"#).unwrap();
        let raw = r#"{"schema_version":"1.0.0"}"#;
        let m = plan.installed_manifest(raw, &["Windows".into()]).unwrap();
        assert_eq!(m["boot"]["other_systems"], true);
        assert_eq!(m["system"]["hardware_clock"], "local");
        manifest::manifest::Manifest::from_str(&m.to_string()).unwrap();
        // Two Linuxes agree on the clock already.
        let m = plan.installed_manifest(raw, &["Fedora Linux 43".into()]).unwrap();
        assert_eq!(m["boot"]["other_systems"], true);
        assert!(m["system"].get("hardware_clock").is_none());
        // Alone, there's nothing to look for.
        assert!(plan.installed_manifest(raw, &[]).unwrap()["boot"].get("other_systems").is_none());
        // The setup has the last word.
        let own = r#"{"schema_version":"1.0.0","system":{"hardware_clock":"utc"},"boot":{"loader":"grub","other_systems":false}}"#;
        let m = plan.installed_manifest(own, &["Windows".into()]).unwrap();
        assert_eq!((&m["boot"]["other_systems"], &m["system"]["hardware_clock"]), (&false.into(), &"utc".into()));
    }
}
