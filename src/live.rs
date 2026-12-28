//! The live system: what a front-end needs from the machine it runs on before
//! anything is installed: whether the machine is online, Wi-Fi, and the disks
//! it could be installed to.
//!
//! This is the OS's own job (the live environment), not a manifest's: nothing
//! here configures the installed system. A Wi-Fi network joined here is known
//! to the live system only, until the install writes it into the manifest
//! ([`joined_wifi`]).
//!
//! Every function is also a `manifest-os` command that prints JSON
//! (`manifest-os network --json`, `manifest-os wifi scan --json`,
//! `manifest-os disks --json`), so any
//! front-end can use them. The contract is in docs/front-ends.md.
//!
//! Wi-Fi goes through iwd's D-Bus interface (with `busctl --json`), not by
//! reading `iwctl`'s tables: the data comes structured, and a passphrase is
//! written to iwd's own network file, never put on a command line.

use crate::alongside::Room;
use anyhow::{anyhow, bail, Context, Result};
use manifest::wifi;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Online
// ---------------------------------------------------------------------------

/// Whether the machine reaches the internet: an HTTPS request to Arch's site,
/// or its mirrors if that's down, or failing that a ping (some networks block
/// one or the other).
pub fn is_online() -> bool {
    let quiet = |program: &str, args: &[&str]| {
        Command::new(program).args(args).output().map(|o| o.status.success()).unwrap_or(false)
    };
    let answers = |url: &str| quiet("curl", &["-fsS", "-o", "/dev/null", "--max-time", "5", "-I", url]);
    answers("https://archlinux.org")
        || answers("https://geo.mirror.pkgbuild.com")
        // For when HTTPS can't work, such as with a wrong clock. Without -n,
        // ping looks the address's name up too, and that can hang for good:
        // its own limits don't cover lookups, so `timeout` does.
        || quiet("timeout", &["-k", "1", "5", "ping", "-n", "-c", "1", "-W", "2", "archlinux.org"])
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
        std::thread::sleep(Duration::from_millis(300));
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

/// Where iwd keeps the networks it knows.
const IWD_NETWORKS: &str = "/var/lib/iwd";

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
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn active(unit: &str) -> bool {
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
        std::thread::sleep(Duration::from_millis(100));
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
            let file = Path::new(IWD_NETWORKS).join(format!("{}.psk", wifi::file_name(ssid)));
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

fn psk_file(passphrase: &str) -> String {
    format!("[Security]\nPassphrase={}\n", wifi::value(passphrase))
}

/// The Wi-Fi network this live system is on.
#[derive(Clone, PartialEq)]
pub struct JoinedWifi {
    pub ssid: String,
    /// It as an entry of a manifest's `network.wifi`, with its password, or why a
    /// manifest can't have it, as a person would read it.
    pub entry: Result<Value, String>,
}

/// The network this computer is on, with what an installed system needs to join it.
/// `None` without one, and where iwd doesn't manage Wi-Fi, which is anywhere but on
/// the live system. Has to be root to read the password.
pub fn joined_wifi() -> Option<JoinedWifi> {
    // Asking iwd for something would start it.
    if active("NetworkManager") || !active("iwd") {
        return None;
    }
    let (ssid, security) = connected(&objects().ok()?)?;
    let file = Path::new(IWD_NETWORKS).join(format!("{}.{security}", wifi::file_name(&ssid)));
    let entry = std::fs::read_to_string(file).map_err(|e| format!("its settings can't be read: {e}"));
    Some(JoinedWifi { entry: entry.and_then(|text| wifi_entry(&ssid, &security, &text)), ssid })
}

/// The name and type of the network iwd is connected to.
fn connected(objects: &Value) -> Option<(String, String)> {
    objects.as_object()?.keys().find_map(|path| {
        let net = prop(objects, path, "net.connman.iwd.Station", "ConnectedNetwork")?.as_str()?;
        let of = |name| Some(prop(objects, net, "net.connman.iwd.Network", name)?.as_str()?.to_string());
        Some((of("Name")?, of("Type")?))
    })
}

/// What iwd keeps about a network, as an entry of `network.wifi`.
fn wifi_entry(ssid: &str, security: &str, settings: &str) -> Result<Value, String> {
    let get = |key: &str| settings.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(wifi::plain);
    let mut entry = serde_json::json!({ "ssid": ssid });
    match security {
        "open" => entry["open"] = true.into(),
        "psk" => {
            let password = get("Passphrase").or_else(|| get("PreSharedKey"));
            entry["password"] = password.ok_or("its password isn't in iwd's settings")?.into();
        }
        "8021x" => return Err("it's an enterprise network, which a setup can't describe yet".into()),
        other => return Err(format!("a setup can't describe a network with {other} security")),
    }
    if get("Hidden").is_some_and(|h| h == "true") {
        entry["hidden"] = true.into();
    }
    // An install mustn't fail over this.
    let network = serde_json::from_value(serde_json::json!({ "wifi": [entry] })).map_err(|e| e.to_string())?;
    wifi::check(&network).map_err(|e| e.to_string())?;
    Ok(entry)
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

// ---------------------------------------------------------------------------
// Disks
// ---------------------------------------------------------------------------

/// The smallest disk an install goes on: the base system and a desktop setup
/// with room to update.
pub const MIN_DISK_BYTES: u64 = 20_000_000_000;

/// Where archiso mounts the medium it started from.
const LIVE_MEDIUM_MOUNT: &str = "/run/archiso/bootmnt";

/// A whole disk, and what's on it now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Disk {
    /// The device, for the plan's `disk`: `/dev/nvme0n1`.
    pub path: String,
    /// The maker's model name; empty if the disk doesn't report one.
    pub model: String,
    pub size_bytes: u64,
    /// How it's attached: `nvme`, `sata`, `usb`, `virtio`… Empty if unknown.
    pub transport: String,
    pub removable: bool,
    pub partitions: Vec<Partition>,
    /// The operating systems found on it, by name: `Windows`, `Ubuntu 24.04
    /// LTS`. Found only when running as root (it mounts partitions read-only
    /// to look).
    pub systems: Vec<String>,
    /// Why it can't be installed to, as a person would read it; `None` if it
    /// can.
    pub problem: Option<String>,
    /// Where Manifest OS could go while keeping what's on it. Found only when
    /// running as root.
    pub room: Vec<Room>,
    /// Why there's nowhere, as a person would read it, if there isn't.
    pub no_room: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Partition {
    pub path: String,
    pub size_bytes: u64,
    /// The filesystem (`ext4`, `ntfs`, `vfat`, `swap`…); empty if none.
    pub fstype: String,
    /// A name for it: the filesystem's label, else the partition's, else what
    /// its filesystem suggests (`EFI`, `Windows`, `Linux`, `Swap`).
    pub label: String,
    /// The operating system on it, if any, and how full it is. Both need root.
    pub system: Option<String>,
    pub used_bytes: Option<u64>,
    /// Windows is hibernated on it, which "Shut down" does too (Fast Startup):
    /// it has the drive's state in memory, so nothing else may change it.
    #[serde(skip)]
    pub hibernated: bool,
    /// It has Windows's boot loader on it.
    #[serde(skip)]
    pub starts_windows: bool,
    #[serde(skip)]
    pub(crate) mountpoint: Option<String>,
}

impl Disk {
    /// How a person knows the disk: `Samsung SSD 980 (500 GB)`.
    pub fn title(&self) -> String {
        let name = if self.model.is_empty() { self.path.trim_start_matches("/dev/").to_string() } else { self.model.clone() };
        format!("{name} ({})", human_size(self.size_bytes))
    }
}

/// A size as disk makers count it (powers of 1000): `500 GB`, `1 TB`,
/// `7.5 GB`.
pub fn human_size(bytes: u64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 && unit > 0 && value.fract() >= 0.05 {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{value:.0} {}", units[unit])
    }
}

/// The disks Manifest OS could be installed to, internal ones first. The disk
/// the live system started from isn't listed; one that's too small or
/// read-only is, with its `problem`.
pub fn disks() -> Result<Vec<Disk>> {
    Ok(all_disks()?.into_iter().filter(|d| !is_live_medium(d)).collect())
}

/// The disk at `path` (any name for it, `/dev/disk/by-id/…` included), if
/// an install can erase it; otherwise why not. `provision` checks this
/// before touching anything. `all` is what [`all_disks`] found.
pub fn check_install_disk(path: &str, all: &[Disk]) -> Result<Disk> {
    let real = std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string());
    let Some(disk) = all.iter().find(|d| d.path == real) else {
        bail!("{path} isn't a disk on this machine. `manifest-os disks` lists them.");
    };
    if let Some(problem) = &disk.problem {
        bail!("{} can't be installed to: {problem}", disk.title());
    }
    Ok(disk.clone())
}

fn is_live_medium(disk: &Disk) -> bool {
    disk.problem.as_deref() == Some(LIVE_MEDIUM_PROBLEM)
}

const LIVE_MEDIUM_PROBLEM: &str = "the live system is running from it.";

/// Every disk there is, the live medium included. As root, this mounts each
/// partition in turn to see what's on it: ask once.
pub fn all_disks() -> Result<Vec<Disk>> {
    let out = Command::new("lsblk")
        .args(["--json", "--list", "--paths", "--bytes", "--output", "PATH,PKNAME,TYPE,SIZE,MODEL,TRAN,RM,RO,FSTYPE,LABEL,PARTLABEL,MOUNTPOINTS"])
        .output()
        .context("running lsblk")?;
    if !out.status.success() {
        bail!("lsblk failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let tree: Value = serde_json::from_slice(&out.stdout).context("reading lsblk's output")?;
    let mut disks = disks_from(&tree);
    if is_root() {
        // One may have to spin up first, so not one after the other.
        std::thread::scope(|scope| {
            for disk in disks.iter_mut().filter(|d| !is_live_medium(d)) {
                scope.spawn(|| {
                    look_into(&mut disk.partitions);
                    disk.systems = systems_on(&disk.partitions);
                    let table = crate::alongside::Table::read(&disk.path).ok();
                    (disk.room, disk.no_room) = crate::alongside::rooms(disk, table.as_ref(), crate::installer::is_uefi());
                });
            }
        });
    }
    Ok(disks)
}

/// The disks in `lsblk --json --list --paths` output (one entry per device,
/// each naming its parent in `pkname`), with their partitions and problems,
/// but not the systems on them (that needs mounting).
fn disks_from(tree: &Value) -> Vec<Disk> {
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(|s| s.trim().to_string()).unwrap_or_default();
    let flag = |v: &Value, k: &str| match v.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1",
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    };
    let size = |v: &Value| match v.get("size") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    };
    let mounts = |v: &Value| -> Vec<String> {
        v.get("mountpoints")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let devices: Vec<&Value> = tree.get("blockdevices").and_then(Value::as_array).into_iter().flatten().collect();
    // Every device below `path`: partitions, and what's on them (LUKS, LVM).
    let below = |path: &str| -> Vec<&Value> {
        let mut out = Vec::new();
        let mut parents = vec![path.to_string()];
        while let Some(parent) = parents.pop() {
            for d in &devices {
                if text(d, "pkname") == parent && !out.iter().any(|o: &&Value| std::ptr::eq(*o, *d)) {
                    parents.push(text(d, "path"));
                    out.push(*d);
                }
            }
        }
        out
    };

    let mut disks = Vec::new();
    for dev in &devices {
        let path = text(dev, "path");
        // zram is swap in memory, and a floppy drive is no place for a system.
        if text(dev, "type") != "disk" || path.starts_with("/dev/zram") || path.starts_with("/dev/fd") || size(dev) == 0 {
            continue;
        }
        let under = below(&path);
        let all = || std::iter::once(*dev).chain(under.iter().copied());
        let live = all().any(|n| text(n, "fstype") == "iso9660" || mounts(n).iter().any(|m| m == LIVE_MEDIUM_MOUNT));
        // Mounted somewhere other than /mnt, which an install clears itself.
        let used: Vec<String> = all().flat_map(&mounts).filter(|m| m != "/mnt" && !m.starts_with("/mnt/")).collect();
        let in_use = if used.iter().any(|m| m == "/") { Some("/".to_string()) } else { used.into_iter().next() };
        let partitions: Vec<Partition> = under
            .iter()
            .filter(|p| text(p, "type") == "part" && text(p, "pkname") == path)
            .map(|p| {
                let fstype = text(p, "fstype");
                let label = [text(p, "label"), text(p, "partlabel")]
                    .into_iter()
                    .find(|l| !l.is_empty())
                    .unwrap_or_else(|| kind_of(&fstype).to_string());
                Partition {
                    path: text(p, "path"),
                    size_bytes: size(p),
                    fstype,
                    label,
                    system: None,
                    used_bytes: None,
                    hibernated: false,
                    starts_windows: false,
                    mountpoint: mounts(p).into_iter().next(),
                }
            })
            .collect();
        let problem = if live {
            Some(LIVE_MEDIUM_PROBLEM.to_string())
        } else if in_use.as_deref() == Some("/") {
            Some("the running system is on it.".to_string())
        } else if let Some(mount) = in_use {
            Some(format!("it's in use: mounted at {mount}."))
        } else if flag(dev, "ro") {
            Some("it's read-only.".to_string())
        } else if size(dev) < MIN_DISK_BYTES {
            Some(format!("it's too small. Manifest OS needs at least {}.", human_size(MIN_DISK_BYTES)))
        } else {
            None
        };
        disks.push(Disk {
            path,
            model: text(dev, "model"),
            size_bytes: size(dev),
            transport: text(dev, "tran"),
            removable: flag(dev, "rm"),
            partitions,
            systems: Vec::new(),
            problem,
            room: Vec::new(),
            no_room: None,
        });
    }
    disks.sort_by_key(|d| (d.removable || d.transport == "usb", d.path.clone()));
    disks
}

/// What a filesystem suggests a partition is.
fn kind_of(fstype: &str) -> &'static str {
    match fstype {
        "vfat" => "EFI",
        "ntfs" | "BitLocker" => "Windows",
        "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" => "Linux",
        "swap" => "Swap",
        "crypto_LUKS" => "Encrypted",
        "LVM2_member" => "LVM",
        "linux_raid_member" => "RAID",
        "" => "Unformatted",
        _ => "Other",
    }
}

fn is_root() -> bool {
    // SAFETY: it only returns a number.
    unsafe { libc::geteuid() == 0 }
}

/// Look into each partition that could hold a system: which one it holds, and
/// how full it is. Each is mounted read-only for it, unless it's mounted.
fn look_into(partitions: &mut [Partition]) {
    for p in partitions {
        // Not even a journal is replayed: a hibernated Linux still counts on it.
        let options = match p.fstype.as_str() {
            "ntfs" | "f2fs" | "vfat" => "ro",
            "ext2" | "ext3" | "ext4" => "ro,noload",
            "btrfs" => "ro,rescue=nologreplay",
            "xfs" => "ro,norecovery",
            _ => continue,
        };
        if let Some(dir) = p.mountpoint.clone() {
            look_at(p, Path::new(&dir));
            continue;
        }
        let dir = format!("/run/manifest-os/probe-{}-{}", std::process::id(), p.path.trim_start_matches("/dev/").replace('/', "_"));
        let _ = std::fs::create_dir_all(&dir);
        if Command::new("mount").args(["-o", options, &p.path, &dir]).output().is_ok_and(|o| o.status.success()) {
            look_at(p, Path::new(&dir));
            let _ = Command::new("umount").arg(&dir).output();
        }
        let _ = std::fs::remove_dir(&dir);
    }
}

fn look_at(p: &mut Partition, root: &Path) {
    p.system = system_in(root);
    p.used_bytes = used_in(root);
    p.starts_windows = root.join("EFI/Microsoft/Boot/bootmgfw.efi").is_file();
    p.hibernated = p.fstype == "ntfs" && hibernated(root);
}

/// How much of the filesystem at `root` is used, as `df` has it.
fn used_in(root: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: `path` ends in a zero, and `stat` is only read if it was filled.
    let stat = unsafe {
        let mut stat = std::mem::zeroed::<libc::statvfs>();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then_some(stat)?
    };
    Some((stat.f_blocks - stat.f_bfree) * stat.f_frsize)
}

/// Whether Windows left its memory on this drive to come back to.
fn hibernated(root: &Path) -> bool {
    use std::io::Read;
    let mut start = [0; 4];
    std::fs::File::open(root.join("hiberfil.sys")).and_then(|mut f| f.read_exact(&mut start)).is_ok()
        && start.eq_ignore_ascii_case(b"hibr")
}

/// The systems on a disk's partitions, by name.
fn systems_on(partitions: &[Partition]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for name in partitions.iter().filter_map(|p| p.system.as_ref()) {
        if !found.contains(name) {
            found.push(name.clone());
        }
    }
    if partitions.iter().any(|p| p.starts_windows) && !found.iter().any(|n| n == "Windows") {
        // Its drive can't be looked into when it's encrypted, which new
        // computers' are. With none here at all, it's on another disk.
        let encrypted = partitions.iter().any(|p| p.fstype == "BitLocker");
        found.push(if encrypted { "Windows" } else { WINDOWS_LOADER }.to_string());
    }
    found
}

const WINDOWS_LOADER: &str = "the files Windows starts from";

/// The other systems this computer goes on having once Manifest OS is on
/// `disk`, for its boot menu: those on its other disks (`all`), and on this one
/// if it isn't erased. External disks come and go, so they don't count.
pub fn systems_kept(all: &[Disk], disk: &str, keeps_this_one: bool) -> Vec<String> {
    let real = std::fs::canonicalize(disk).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| disk.to_string());
    let (kept, gone): (Vec<&Disk>, Vec<&Disk>) =
        all.iter().filter(|d| d.path == real || (!d.removable && d.transport != "usb")).partition(|d| d.path != real || keeps_this_one);
    let windows_goes = gone.iter().any(|d| d.systems.iter().any(|s| s == "Windows"));
    let mut out: Vec<String> = Vec::new();
    for system in kept.iter().flat_map(|d| &d.systems) {
        // Where it starts from is all there is to see of a Windows on an
        // encrypted disk of its own.
        let system = match system.as_str() {
            WINDOWS_LOADER if windows_goes => continue,
            WINDOWS_LOADER => "Windows",
            name => name,
        };
        if !out.iter().any(|s| s == system) {
            out.push(system.to_string());
        }
    }
    out
}

/// The system installed in `root`, if any: Windows, or a Linux by its
/// os-release name (btrfs installs keep it in a subvolume, often `@`).
fn system_in(root: &Path) -> Option<String> {
    if root.join("Windows/System32").is_dir() {
        return Some("Windows".to_string());
    }
    for os_release in ["etc/os-release", "@/etc/os-release", "@rootfs/etc/os-release", "usr/lib/os-release"] {
        if let Ok(text) = std::fs::read_to_string(root.join(os_release)) {
            if let Some(name) = os_release_name(&text) {
                return Some(name);
            }
        }
    }
    None
}

/// The name an os-release file gives: `PRETTY_NAME`, else `NAME`.
fn os_release_name(text: &str) -> Option<String> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
            .filter(|v| !v.is_empty())
    };
    field("PRETTY_NAME").or_else(|| field("NAME"))
}

// ---------------------------------------------------------------------------
// Saving to a USB stick
// ---------------------------------------------------------------------------

/// Copy `file` into a `logs/` folder on every writable USB stick (removable,
/// with a filesystem a log can go on), never touching `target_disk`. The live
/// medium counts when it's writable FAT (a stick written by Rufus or
/// Ventoy). Each stick mounted here is synced and unmounted again, so it can
/// be pulled out. Returns each copy as (the stick's partition, the path on
/// it). Best-effort: a stick that won't mount is skipped.
pub fn save_to_usb(file: &Path, name: &str, target_disk: &str) -> Vec<(String, String)> {
    let mut saved = Vec::new();
    let Ok(out) = Command::new("lsblk")
        .args(["--json", "--list", "--paths", "--output", "PATH,PKNAME,TYPE,RM,TRAN,FSTYPE,MOUNTPOINTS"])
        .output()
    else {
        return saved;
    };
    let tree: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let target = std::fs::canonicalize(target_disk).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| target_disk.to_string());
    for (part, mountpoint) in usb_partitions(&tree, &target) {
        let (dir, mounted_here) = match &mountpoint {
            Some(m) if m == LIVE_MEDIUM_MOUNT => {
                // Read-only while live; writable only if it's FAT.
                let rw = Command::new("mount").args(["-o", "remount,rw", m]).output().is_ok_and(|o| o.status.success());
                if !rw {
                    continue;
                }
                (m.clone(), false)
            }
            Some(m) => (m.clone(), false),
            None => {
                let dir = format!("/run/manifest-os/usb-{}", part.trim_start_matches("/dev/").replace('/', "_"));
                let _ = std::fs::create_dir_all(&dir);
                if !Command::new("mount").args(["-o", "rw", &part, &dir]).output().is_ok_and(|o| o.status.success()) {
                    let _ = std::fs::remove_dir(&dir);
                    continue;
                }
                (dir, true)
            }
        };
        let logs = Path::new(&dir).join("logs");
        if std::fs::create_dir_all(&logs).is_ok() && std::fs::copy(file, logs.join(name)).is_ok() {
            saved.push((part.clone(), format!("logs/{name}")));
        }
        // Not the disk that was being installed to, which can take a while.
        let _ = Command::new("sync").args(["-f", &dir]).output();
        if mounted_here {
            let _ = Command::new("umount").arg(&dir).output();
            let _ = std::fs::remove_dir(&dir);
        } else if mountpoint.as_deref() == Some(LIVE_MEDIUM_MOUNT) {
            let _ = Command::new("mount").args(["-o", "remount,ro", &dir]).output();
        }
    }
    saved
}

/// The partitions a log can be written to: on a removable or USB disk that
/// isn't `target`, with a writable filesystem, and where they're mounted
/// now. A stick mounted at a system path is left alone.
fn usb_partitions(tree: &Value, target: &str) -> Vec<(String, Option<String>)> {
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let devices: Vec<&Value> = tree.get("blockdevices").and_then(Value::as_array).into_iter().flatten().collect();
    let removable = |path: &str| {
        devices.iter().any(|d| {
            text(d, "path") == path
                && (d.get("rm").and_then(Value::as_bool).unwrap_or(false) || text(d, "tran") == "usb")
        })
    };
    // The disk the live system booted from: only its mounted medium may take
    // a log (a FAT stick from Rufus or Ventoy), never the rest of the image,
    // such as the EFI partition of a written ISO.
    let live_disk: Option<String> = devices.iter().find_map(|p| {
        let mounted_live = p
            .get("mountpoints")
            .and_then(Value::as_array)
            .is_some_and(|m| m.iter().any(|m| m.as_str() == Some(LIVE_MEDIUM_MOUNT)));
        mounted_live.then(|| text(p, "pkname"))
    });
    let mut out = Vec::new();
    for p in &devices {
        let disk = text(p, "pkname");
        if text(p, "type") != "part" || disk == target || !removable(&disk) {
            continue;
        }
        if !matches!(text(p, "fstype").as_str(), "vfat" | "exfat" | "ext4" | "ext3" | "ext2" | "ntfs" | "f2fs") {
            continue;
        }
        let mounts: Vec<String> = p
            .get("mountpoints")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let mountpoint = mounts.into_iter().next();
        if live_disk.as_deref() == Some(disk.as_str()) && mountpoint.as_deref() != Some(LIVE_MEDIUM_MOUNT) {
            continue;
        }
        if let Some(m) = &mountpoint {
            let system = m == "/" || m.starts_with("/mnt") || m.starts_with("/boot") || m.starts_with("/usr") || m.starts_with("/var");
            if system || (m.starts_with("/run/archiso") && m != LIVE_MEDIUM_MOUNT) {
                continue;
            }
        }
        out.push((text(p, "path"), mountpoint));
    }
    out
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
    fn what_is_used_is_what_df_says() {
        let df = |dir: &str| {
            let out = Command::new("df").args(["--block-size=1", "--output=used", dir]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().nth(1).unwrap().trim().parse::<u64>().unwrap()
        };
        // Something may be written in between, though not to all of these.
        let same = ["/", "/dev/shm", "/sys/fs/cgroup"].iter().filter(|d| used_in(Path::new(d)) == Some(df(d))).count();
        assert!(same >= 1);
        assert_eq!(used_in(Path::new("/nonexistent")), None);
    }

    #[test]
    fn an_encrypted_windows_still_counts_as_one() {
        let part = |fstype: &str, starts_windows: bool| Partition {
            path: "/dev/sda1".into(),
            size_bytes: 1,
            fstype: fstype.into(),
            label: String::new(),
            system: None,
            used_bytes: None,
            hibernated: false,
            starts_windows,
            mountpoint: None,
        };
        assert_eq!(systems_on(&[part("vfat", true), part("BitLocker", false)]), ["Windows"]);
        assert_eq!(systems_on(&[part("vfat", true)]), [WINDOWS_LOADER]);
        assert!(systems_on(&[part("vfat", false), part("BitLocker", false)]).is_empty(), "an encrypted data disk");

        let disk = |path: &str, system: &str| Disk {
            path: path.into(),
            model: String::new(),
            size_bytes: 1,
            transport: "sata".into(),
            removable: false,
            partitions: vec![],
            systems: vec![system.into()],
            problem: None,
            room: vec![],
            no_room: None,
        };
        let apart = [disk("/dev/x", WINDOWS_LOADER), disk("/dev/y", "Windows")];
        assert_eq!(systems_kept(&apart, "/dev/z", false), ["Windows"]);
        assert!(systems_kept(&apart, "/dev/y", false).is_empty(), "nothing is left for it to start");
        assert_eq!(systems_kept(&apart[..1], "/dev/x", true), ["Windows"]);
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
        assert_eq!(wifi::file_name("Home Net_5G-2"), "Home Net_5G-2");
        assert_eq!(wifi::file_name("café"), "=636166c3a9");
        assert_eq!(wifi::file_name("a/b"), "=612f62");
    }

    #[test]
    fn what_iwd_knows_is_what_the_installed_system_gets() {
        // As iwd leaves the file once it has joined.
        let saved = "[Security]\nPreSharedKey=0123\nPassphrase=\\sa\\\\b=1;c\nSAE-PT-Group19=45\n";
        assert_eq!(wifi_entry("Home", "psk", saved), Ok(json!({"ssid": "Home", "password": " a\\b=1;c"})));
        let key = "0f".repeat(32);
        assert_eq!(wifi_entry("Home", "psk", &format!("[Security]\nPreSharedKey={key}\n")), Ok(json!({"ssid": "Home", "password": key})));
        assert_eq!(wifi_entry("Guests", "open", "[Settings]\nHidden=true\n"), Ok(json!({"ssid": "Guests", "open": true, "hidden": true})));
        for (security, settings) in [("psk", ""), ("psk", "[Security]\nPassphrase=short\n"), ("8021x", ""), ("wep", "")] {
            assert!(wifi_entry("Home", security, settings).is_err(), "{security}");
        }
        // What's typed here is read back the same.
        assert_eq!(wifi_entry("Home", "psk", &psk_file(" two\\n words")), Ok(json!({"ssid": "Home", "password": " two\\n words"})));
    }

    #[test]
    fn the_network_its_on_is_found() {
        let mut all = objects();
        assert_eq!(connected(&all), None);
        all["/net/connman/iwd/0/3"]["net.connman.iwd.Station"]["ConnectedNetwork"] = json!({"type": "o", "data": "/net/connman/iwd/0/3/686f6d65_psk"});
        assert_eq!(connected(&all), Some(("home".into(), "psk".into())));
    }

    #[test]
    fn signal_becomes_bars() {
        assert_eq!([bars(-40), bars(-60), bars(-70), bars(-80), bars(-95)], [4, 3, 2, 1, 0]);
    }

    #[test]
    fn disks_come_with_what_is_on_them_and_the_live_medium_is_marked() {
        let tree = serde_json::json!({"blockdevices": [
            {"path": "/dev/vda", "pkname": null, "type": "disk", "size": 1500000000u64, "model": null, "tran": "virtio", "rm": false, "ro": true,
             "fstype": "iso9660", "label": "ARCH_202612", "partlabel": null, "mountpoints": [null]},
            {"path": "/dev/vda2", "pkname": "/dev/vda", "type": "part", "size": 100000000, "fstype": "vfat", "label": "ARCHISO_EFI",
             "partlabel": null, "mountpoints": ["/run/archiso/bootmnt"]},
            {"path": "/dev/sdb", "pkname": null, "type": "disk", "size": 64000000000u64, "model": "Ultra USB 3.0", "tran": "usb", "rm": true, "ro": false,
             "fstype": null, "label": null, "partlabel": null, "mountpoints": [null]},
            {"path": "/dev/nvme0n1", "pkname": null, "type": "disk", "size": 500107862016u64, "model": "Samsung SSD 980 500GB  ", "tran": "nvme",
             "rm": false, "ro": false, "fstype": null, "label": null, "partlabel": null, "mountpoints": []},
            {"path": "/dev/nvme0n1p1", "pkname": "/dev/nvme0n1", "type": "part", "size": 104857600, "fstype": "vfat", "label": null, "partlabel": "EFI system partition", "mountpoints": [null]},
            {"path": "/dev/nvme0n1p2", "pkname": "/dev/nvme0n1", "type": "part", "size": 400000000000u64, "fstype": "ntfs", "label": null, "partlabel": null, "mountpoints": [null]},
            {"path": "/dev/nvme0n1p3", "pkname": "/dev/nvme0n1", "type": "part", "size": 1000000000, "fstype": "crypto_LUKS", "label": null, "partlabel": null, "mountpoints": [null]},
            {"path": "/dev/mapper/old", "pkname": "/dev/nvme0n1p3", "type": "crypt", "size": 990000000, "fstype": "ext4", "mountpoints": ["/mnt"]},
            {"path": "/dev/sda", "pkname": null, "type": "disk", "size": 250000000000u64, "model": "WD Blue", "tran": "sata", "rm": false, "ro": false, "mountpoints": []},
            {"path": "/dev/sda1", "pkname": "/dev/sda", "type": "part", "size": 250000000000u64, "fstype": "ext4", "mountpoints": ["/home"]},
            {"path": "/dev/zram0", "pkname": null, "type": "disk", "size": 8000000000u64, "mountpoints": ["[SWAP]"]},
            {"path": "/dev/sdc", "pkname": null, "type": "disk", "size": 8000000000u64, "model": "SD Card", "tran": "usb", "rm": true, "ro": false, "mountpoints": [null]},
            {"path": "/dev/fd0", "pkname": null, "type": "disk", "size": 4096, "rm": true, "mountpoints": []},
            {"path": "/dev/loop0", "pkname": null, "type": "loop", "size": 800000000, "mountpoints": ["/run/archiso/airootfs"]}
        ]});
        let disks = disks_from(&tree);
        let paths: Vec<&str> = disks.iter().map(|d| d.path.as_str()).collect();
        // Internal first; zram, floppies and loop devices aren't disks to
        // install to.
        assert_eq!(paths, ["/dev/nvme0n1", "/dev/sda", "/dev/vda", "/dev/sdb", "/dev/sdc"]);
        let nvme = &disks[0];
        assert_eq!(nvme.title(), "Samsung SSD 980 500GB (500 GB)");
        assert_eq!(nvme.problem, None);
        let labels: Vec<&str> = nvme.partitions.iter().map(|p| p.label.as_str()).collect();
        // A LUKS container's own contents aren't partitions of the disk, and
        // something left mounted at /mnt doesn't make it in use.
        assert_eq!(labels, ["EFI system partition", "Windows", "Encrypted"]);
        assert_eq!(disks[1].problem.as_deref(), Some("it's in use: mounted at /home."));
        assert!(is_live_medium(&disks[2]));
        assert_eq!(disks[3].problem, None);
        assert_eq!(disks[4].problem.as_deref(), Some("it's too small. Manifest OS needs at least 20 GB."));
    }

    #[test]
    fn sizes_read_like_a_disk_box() {
        assert_eq!(human_size(500107862016), "500 GB");
        assert_eq!(human_size(1000204886016), "1 TB");
        assert_eq!(human_size(7_500_000_000), "7.5 GB");
        assert_eq!(human_size(20_000_000_000), "20 GB");
        assert_eq!(human_size(512), "512 B");
    }

    #[test]
    fn os_release_names_the_system() {
        assert_eq!(os_release_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n").as_deref(), Some("Ubuntu 24.04 LTS"));
        assert_eq!(os_release_name("NAME=Arch\n").as_deref(), Some("Arch"));
        assert_eq!(os_release_name("ID=x\n"), None);
    }

    #[test]
    fn logs_go_to_usb_sticks_and_never_the_target() {
        let tree = serde_json::json!({"blockdevices": [
            {"path": "/dev/sda", "pkname": null, "type": "disk", "rm": true, "tran": "usb", "fstype": null, "mountpoints": [null]},
            {"path": "/dev/sda1", "pkname": "/dev/sda", "type": "part", "fstype": "vfat", "mountpoints": ["/run/archiso/bootmnt"]},
            {"path": "/dev/sda2", "pkname": "/dev/sda", "type": "part", "fstype": "vfat", "mountpoints": [null]},
            {"path": "/dev/sdb", "pkname": null, "type": "disk", "rm": false, "tran": "usb", "fstype": null, "mountpoints": [null]},
            {"path": "/dev/sdb1", "pkname": "/dev/sdb", "type": "part", "fstype": "exfat", "mountpoints": [null]},
            {"path": "/dev/sdb2", "pkname": "/dev/sdb", "type": "part", "fstype": "iso9660", "mountpoints": [null]},
            {"path": "/dev/sdc", "pkname": null, "type": "disk", "rm": true, "tran": "usb", "fstype": null, "mountpoints": [null]},
            {"path": "/dev/sdc1", "pkname": "/dev/sdc", "type": "part", "fstype": "ext4", "mountpoints": [null]},
            {"path": "/dev/nvme0n1", "pkname": null, "type": "disk", "rm": false, "tran": "nvme", "fstype": null, "mountpoints": [null]},
            {"path": "/dev/nvme0n1p1", "pkname": "/dev/nvme0n1", "type": "part", "fstype": "ext4", "mountpoints": [null]}
        ]});
        let parts = usb_partitions(&tree, "/dev/sdc");
        assert_eq!(parts, vec![
            ("/dev/sda1".to_string(), Some("/run/archiso/bootmnt".to_string())),
            ("/dev/sdb1".to_string(), None),
        ]);
    }
}
