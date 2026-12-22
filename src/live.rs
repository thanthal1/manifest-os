//! The live system: what a front-end needs from the machine it runs on before
//! anything is installed. So far, the network: whether the machine is online,
//! and Wi-Fi.
//!
//! This is the OS's own job (the live environment), not a manifest's: nothing
//! here configures the installed system. A Wi-Fi network joined here is known
//! to the live system only.
//!
//! Every function is also a `manifest-os` command that prints JSON
//! (`manifest-os network --json`, `manifest-os wifi scan --json`), so any
//! front-end can use them. The contract is in docs/front-ends.md.
//!
//! Wi-Fi goes through iwd's D-Bus interface (with `busctl --json`), not by
//! reading `iwctl`'s tables: the data comes structured, and a passphrase is
//! written to iwd's own network file, never put on a command line.

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Online
// ---------------------------------------------------------------------------

/// Whether the machine reaches the internet: an HTTPS request to Arch's site,
/// or failing that a ping (some networks block one or the other).
pub fn is_online() -> bool {
    let quiet = |program: &str, args: &[&str]| {
        Command::new(program).args(args).output().map(|o| o.status.success()).unwrap_or(false)
    };
    quiet("curl", &["-fsS", "-o", "/dev/null", "--max-time", "5", "-I", "https://archlinux.org"])
        || quiet("ping", &["-c", "1", "-W", "2", "archlinux.org"])
}

/// Waits up to `secs` for the network: right after boot, or right after
/// joining Wi-Fi, DHCP and DNS may still be settling.
pub fn wait_online(secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if is_online() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// What a network page needs to decide what to show.
#[derive(Debug, Clone, Serialize)]
pub struct NetworkStatus {
    pub online: bool,
    /// The first Wi-Fi device, if the machine has one.
    pub wifi: Option<WifiDevice>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WifiDevice {
    /// The interface name, for example `wlan0`.
    pub name: String,
    /// Turned off with a switch or a key on the computer, which software
    /// can't undo.
    pub hard_blocked: bool,
}

pub fn network_status() -> NetworkStatus {
    NetworkStatus {
        online: is_online(),
        wifi: wifi_device().map(|name| WifiDevice { name, hard_blocked: wifi_hard_blocked() }),
    }
}

/// The first wireless interface, by name.
pub fn wifi_device() -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .filter(|e| e.path().join("wireless").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().next()
}

fn wifi_hard_blocked() -> bool {
    Command::new("rfkill")
        .args(["list", "wifi"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("hard blocked: yes"))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Wi-Fi
// ---------------------------------------------------------------------------

/// One network in range.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WifiNetwork {
    pub ssid: String,
    /// iwd's type: `open`, `psk` (a password), `8021x` (enterprise: a user
    /// name and certificates) or `wep`.
    pub security: String,
    /// Signal strength in dBm (around -30 is excellent, -90 is barely there).
    pub signal_dbm: i32,
    /// The same as 0 to 4 bars.
    pub bars: u8,
    pub connected: bool,
    /// iwd has its settings, so joining needs no password.
    pub known: bool,
}

/// Signal bars, the way phones and desktops draw them.
pub fn bars(dbm: i32) -> u8 {
    match dbm {
        d if d >= -55 => 4,
        d if d >= -67 => 3,
        d if d >= -75 => 2,
        d if d >= -85 => 1,
        _ => 0,
    }
}

const IWD: &str = "net.connman.iwd";

/// Gets a Wi-Fi device ready to scan: iwd running, soft rfkill blocks cleared
/// (many laptops ship with the radio off), the link up, and iwd showing it as
/// a station. Fails with a sentence for a person when the radio is turned off
/// by a switch or key, the one thing software can't undo.
pub fn prepare_wifi(dev: &str) -> Result<String> {
    // Starting iwd beside NetworkManager makes the two fight over the card.
    // The live ISO has no NetworkManager, so this only stops these commands
    // from being run on an installed system that uses it.
    if active("NetworkManager") {
        bail!("NetworkManager manages Wi-Fi on this machine. Use it (nmcli, or the desktop's network menu) instead.");
    }
    if !active("iwd") {
        let _ = Command::new("systemctl").args(["start", "iwd"]).output();
    }
    for kind in ["wlan", "wifi"] {
        let _ = Command::new("rfkill").args(["unblock", kind]).output();
    }
    let _ = Command::new("ip").args(["link", "set", dev, "up"]).output();
    if wifi_hard_blocked() {
        bail!("Wi-Fi is turned off with a switch or key on this computer. Turn it on, then try again.");
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(station) = station_path(&objects()?, dev) {
            return Ok(station);
        }
        if Instant::now() >= deadline {
            bail!("iwd doesn't show {dev} as a Wi-Fi station");
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn active(unit: &str) -> bool {
    Command::new("systemctl").args(["is-active", "--quiet", unit]).status().map(|s| s.success()).unwrap_or(false)
}

/// Scans, then returns the networks in range, strongest first.
pub fn wifi_scan(dev: &str) -> Result<Vec<WifiNetwork>> {
    let station = prepare_wifi(dev)?;
    // A scan already under way answers "busy"; then wait for that one.
    let _ = busctl(&["call", IWD, &station, "net.connman.iwd.Station", "Scan"]);
    let deadline = Instant::now() + Duration::from_secs(15);
    std::thread::sleep(Duration::from_millis(500));
    while Instant::now() < deadline {
        let scanning = prop(&objects()?, &station, "net.connman.iwd.Station", "Scanning").and_then(Value::as_bool);
        if scanning != Some(true) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let ordered = busctl(&["call", IWD, &station, "net.connman.iwd.Station", "GetOrderedNetworks"])?;
    Ok(networks_from(&objects()?, &ordered))
}

/// Joins `ssid`. A network that needs a password gets `passphrase` (iwd keeps
/// it in its own settings file, mode 0600, on the live system only). Returns
/// whether the machine is online afterwards: a joined network may still have
/// no internet (a captive portal, or no DHCP yet).
pub fn wifi_connect(dev: &str, ssid: &str, passphrase: Option<&str>) -> Result<bool> {
    let station = prepare_wifi(dev)?;
    let mut found = find_network(&objects()?, &station, ssid);
    if found.is_none() {
        wifi_scan(dev)?;
        found = find_network(&objects()?, &station, ssid);
    }
    let (path, security, known) = found.ok_or_else(|| anyhow!("{ssid} isn't in range"))?;

    let mut written = None;
    match security.as_str() {
        "open" => {}
        "psk" if known && passphrase.is_none() => {}
        "psk" => {
            let pass = passphrase.filter(|p| !p.is_empty()).ok_or_else(|| anyhow!("{ssid} needs a password"))?;
            if !(8..=63).contains(&pass.len()) {
                bail!("A Wi-Fi password is 8 to 63 characters long.");
            }
            let file = Path::new("/var/lib/iwd").join(format!("{}.psk", iwd_file_name(ssid)));
            write_private(&file, &psk_file(pass)).with_context(|| format!("writing {}", file.display()))?;
            written = Some(file);
        }
        "8021x" => bail!("{ssid} is an enterprise network, which needs settings this installer can't ask for yet. Use `iwctl` in the command line."),
        other => bail!("{ssid} uses {other} security, which iwd doesn't support."),
    }

    if let Err(e) = busctl(&["--timeout=60", "call", IWD, &path, "net.connman.iwd.Network", "Connect"]) {
        // A wrong password mustn't be remembered.
        if let Some(f) = written {
            let _ = std::fs::remove_file(f);
        }
        let why = e.to_string();
        if why.contains("Failed") || why.contains("InvalidFormat") || why.contains("Aborted") {
            bail!("Couldn't join {ssid}. Check the password and try again.");
        }
        bail!("Couldn't join {ssid}: {why}");
    }
    Ok(wait_online(20))
}

/// The file name iwd gives a network's settings: the SSID itself when it's
/// only letters, digits, spaces, `-` and `_`, and otherwise `=` and the SSID
/// in hex.
pub fn iwd_file_name(ssid: &str) -> String {
    if !ssid.is_empty() && ssid.chars().all(|c| c.is_ascii_alphanumeric() || " -_".contains(c)) {
        ssid.to_string()
    } else {
        format!("={}", ssid.bytes().map(|b| format!("{b:02x}")).collect::<String>())
    }
}

fn psk_file(passphrase: &str) -> String {
    format!("[Security]\nPassphrase={passphrase}\n")
}

fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(content.as_bytes())
}

// ---------------------------------------------------------------------------
// iwd over D-Bus
// ---------------------------------------------------------------------------

/// `busctl --json=short ARGS`, parsed. busctl writes a value as
/// `{"type":…,"data":…}`; a method call's `data` is the list of what it
/// returned.
fn busctl(args: &[&str]) -> Result<Value> {
    let out = Command::new("busctl").arg("--json=short").args(args).output().context("running busctl")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).context("reading busctl's output")
}

/// iwd's objects: path → interface → property → value.
fn objects() -> Result<Value> {
    let v = busctl(&["call", IWD, "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects"])?;
    Ok(v["data"][0].clone())
}

/// A property's value, without busctl's `{"type","data"}` wrapper.
fn prop<'a>(objects: &'a Value, path: &str, iface: &str, name: &str) -> Option<&'a Value> {
    let v = objects.get(path)?.get(iface)?.get(name)?;
    Some(v.get("data").unwrap_or(v))
}

/// The path of the station whose device is called `dev`.
fn station_path(objects: &Value, dev: &str) -> Option<String> {
    objects.as_object()?.iter().find_map(|(path, ifaces)| {
        let named = ifaces.get("net.connman.iwd.Device")?.get("Name")?;
        let named = named.get("data").unwrap_or(named).as_str()?;
        (named == dev && ifaces.get("net.connman.iwd.Station").is_some()).then(|| path.clone())
    })
}

/// The network called `ssid` seen by `station`: its path, type, and whether
/// iwd already knows it.
fn find_network(objects: &Value, station: &str, ssid: &str) -> Option<(String, String, bool)> {
    objects.as_object()?.iter().find_map(|(path, _)| {
        let device = prop(objects, path, "net.connman.iwd.Network", "Device")?.as_str()?;
        let name = prop(objects, path, "net.connman.iwd.Network", "Name")?.as_str()?;
        if device != station || name != ssid {
            return None;
        }
        let kind = prop(objects, path, "net.connman.iwd.Network", "Type")?.as_str()?.to_string();
        let known = prop(objects, path, "net.connman.iwd.Network", "KnownNetwork").is_some();
        Some((path.clone(), kind, known))
    })
}

/// GetOrderedNetworks' answer (pairs of a network's path and its signal in
/// hundredths of a dBm), with each network's name and type looked up.
fn networks_from(objects: &Value, ordered: &Value) -> Vec<WifiNetwork> {
    let pairs = ordered["data"][0].as_array().cloned().unwrap_or_default();
    let mut nets: Vec<WifiNetwork> = Vec::new();
    for pair in pairs {
        let (Some(path), Some(signal)) = (pair[0].as_str(), pair[1].as_i64()) else {
            continue;
        };
        let net = |name| prop(objects, path, "net.connman.iwd.Network", name);
        let Some(ssid) = net("Name").and_then(Value::as_str) else {
            continue;
        };
        // A hidden network has no name; the same name twice is shown once.
        if ssid.is_empty() || nets.iter().any(|n| n.ssid == ssid) {
            continue;
        }
        let signal_dbm = (signal / 100) as i32;
        nets.push(WifiNetwork {
            ssid: ssid.to_string(),
            security: net("Type").and_then(Value::as_str).unwrap_or("open").to_string(),
            signal_dbm,
            bars: bars(signal_dbm),
            connected: net("Connected").and_then(Value::as_bool).unwrap_or(false),
            known: net("KnownNetwork").is_some(),
        });
    }
    nets
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn objects() -> Value {
        let s = |v: &str| json!({"type": "s", "data": v});
        let b = |v: bool| json!({"type": "b", "data": v});
        let o = |v: &str| json!({"type": "o", "data": v});
        json!({
            "/net/connman/iwd/0/3": {
                "net.connman.iwd.Device": {"Name": s("wlan0"), "Powered": b(true)},
                "net.connman.iwd.Station": {"State": s("disconnected"), "Scanning": b(false)}
            },
            "/net/connman/iwd/0/3/686f6d65_psk": {
                "net.connman.iwd.Network": {"Name": s("home"), "Type": s("psk"), "Connected": b(true),
                    "Device": o("/net/connman/iwd/0/3"), "KnownNetwork": o("/net/connman/iwd/686f6d65_psk")}
            },
            "/net/connman/iwd/0/3/636166c3a9_open": {
                "net.connman.iwd.Network": {"Name": s("café"), "Type": s("open"), "Connected": b(false),
                    "Device": o("/net/connman/iwd/0/3")}
            }
        })
    }

    #[test]
    fn networks_come_strongest_first_with_their_details() {
        let ordered = json!({"type": "a(on)", "data": [[
            ["/net/connman/iwd/0/3/686f6d65_psk", -4800],
            ["/net/connman/iwd/0/3/636166c3a9_open", -8100],
            ["/net/connman/iwd/0/3/gone", -5000]
        ]]});
        let nets = networks_from(&objects(), &ordered);
        assert_eq!(nets.len(), 2, "{nets:?}");
        assert_eq!(nets[0], WifiNetwork { ssid: "home".into(), security: "psk".into(), signal_dbm: -48, bars: 4, connected: true, known: true });
        assert_eq!((nets[1].ssid.as_str(), nets[1].security.as_str(), nets[1].bars, nets[1].known), ("café", "open", 1, false));
    }

    #[test]
    fn stations_and_networks_are_found_by_name() {
        let o = objects();
        assert_eq!(station_path(&o, "wlan0").as_deref(), Some("/net/connman/iwd/0/3"));
        assert_eq!(station_path(&o, "wlan1"), None);
        let (path, kind, known) = find_network(&o, "/net/connman/iwd/0/3", "café").unwrap();
        assert_eq!((path.as_str(), kind.as_str(), known), ("/net/connman/iwd/0/3/636166c3a9_open", "open", false));
        assert!(find_network(&o, "/net/connman/iwd/0/9", "café").is_none());
    }

    #[test]
    fn iwd_names_its_files_like_this() {
        assert_eq!(iwd_file_name("Home Net_5G-2"), "Home Net_5G-2");
        assert_eq!(iwd_file_name("café"), "=636166c3a9");
        assert_eq!(iwd_file_name("a/b"), "=612f62");
    }

    #[test]
    fn signal_becomes_bars() {
        assert_eq!([bars(-40), bars(-60), bars(-70), bars(-80), bars(-95)], [4, 3, 2, 1, 0]);
    }
}
