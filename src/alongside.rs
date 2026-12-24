//! Installing beside another system: keep what's on the disk, and put Manifest
//! OS in free space, after making some if it has to.
//!
//! The rules that keep the other system safe:
//!
//! * **Nothing of its is written to, but the partition being made smaller.**
//!   Manifest OS gets an EFI partition of its own. Windows makes one of about
//!   100 MB, too small for Linux's kernels, and two systems updating one
//!   partition is how each breaks the other.
//! * **The filesystem shrinks first, then its partition.** Power lost in
//!   between leaves a small filesystem in a big partition, which works.
//! * **Whatever can refuse, refuses before anything is written** ([`check`]): a
//!   hibernated Windows, a damaged filesystem, too little room.
//! * **The partition table is read back after each change.** Every partition
//!   that was there must still be, unchanged. The table as it was is in the
//!   install log, in the form `sfdisk` takes to put it back.
//! * **An install that fails takes its own partitions away again** ([`undo`]).
//!   The room it made stays, as free space for the next try, which would
//!   otherwise make the other system smaller a second time.
//!
//! It needs UEFI and a GPT disk, which every computer sold with Windows 8 or
//! later has. A BIOS computer's MBR disks hold four partitions, and Windows
//! often has them all.

use crate::events::step;
use crate::live::{human_size, Disk, Partition};
use anyhow::{bail, Context, Result};
use manifest::exec::Ctx;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where to install on a disk that keeps what it has: the plan's `alongside`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Alongside {
    /// The partition to make smaller, e.g. `/dev/nvme0n1p3`. Left out, Manifest
    /// OS goes in the largest free space there already is, and takes it all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrink: Option<String>,
    /// How much smaller, in GB: that's what Manifest OS gets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gb: Option<u32>,
}

/// Somewhere on a disk Manifest OS could go without erasing it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Room {
    /// The partition that would get smaller; `None` for free space.
    pub shrink: Option<String>,
    /// What's in that partition, as a person knows it: `Windows`.
    pub holds: String,
    /// The most Manifest OS could have, in bytes.
    pub most_bytes: u64,
}

/// The least worth installing to: the system, its EFI partition, and some air.
pub const MIN_GB: u32 = 20;
const GB: u64 = 1_000_000_000;
const MIB: u64 = 1 << 20;

/// What a partition that gets smaller keeps free, so the system on it can
/// still update itself.
fn headroom(used: u64) -> u64 {
    (used / 10).max(10 * GB)
}

/// Where Manifest OS could go on `disk`, and if nowhere, why not (as a person
/// would read it). `table` is the disk's partition table.
pub fn rooms(disk: &Disk, table: Option<&Table>, uefi: bool) -> (Vec<Room>, Option<String>) {
    if disk.partitions.is_empty() || disk.problem.is_some() {
        return (Vec::new(), None);
    }
    let least = u64::from(MIN_GB) * GB;
    if !uefi {
        return (Vec::new(), Some("This computer started in BIOS mode, and installing beside another system needs UEFI.".into()));
    }
    let Some(table) = table.filter(|t| t.label == "gpt") else {
        return (Vec::new(), Some("The disk has an old kind of partition table (not GPT), which can't take another system.".into()));
    };
    if disk.partitions.iter().any(|p| p.fstype == "swsuspend") {
        return (Vec::new(), Some("The Linux on this disk is hibernated. Start it, shut it down, and start this installer again.".into()));
    }
    let mut found = Vec::new();
    if let Some((_, sectors)) = table.largest_gap() {
        let bytes = sectors * table.sector;
        if bytes >= least {
            found.push(Room { shrink: None, holds: String::new(), most_bytes: bytes });
        }
    }
    let mut why_not = None;
    // The biggest first, as the one with the most to give.
    let mut parts: Vec<&Partition> = disk.partitions.iter().collect();
    parts.sort_by_key(|p| std::cmp::Reverse(p.size_bytes));
    for p in parts {
        match spare(p) {
            Ok(most) if most >= least => found.push(Room {
                shrink: Some(p.path.clone()),
                holds: p.system.clone().unwrap_or_else(|| p.label.clone()),
                most_bytes: most,
            }),
            Ok(most) => {
                if let Some(system) = &p.system {
                    why_not = why_not.or(Some(format!(
                        "{system} can spare {}, and Manifest OS needs {}. Delete some files there first.",
                        human_size(most),
                        human_size(least)
                    )));
                }
            }
            Err(reason) => why_not = why_not.or(Some(reason)),
        }
    }
    let why_not = if found.is_empty() {
        Some(why_not.unwrap_or_else(|| format!("There's no {} free on it, and nothing on it can be made smaller.", human_size(least))))
    } else {
        None
    };
    (found, why_not)
}

/// How much smaller a partition can get, in bytes, or why it can't at all.
/// Nothing, for one that isn't worth mentioning.
fn spare(p: &Partition) -> Result<u64, String> {
    let name = p.system.as_deref().unwrap_or(&p.label);
    match p.fstype.as_str() {
        "BitLocker" => Err(
            "Windows's drive is encrypted with BitLocker, so it can't be made smaller from here. In Windows, make the drive smaller in \
             Disk Management, or turn BitLocker off. Then come back."
                .into(),
        ),
        "crypto_LUKS" | "LVM2_member" => Err(format!("{name} is on an encrypted disk or LVM, which can't be made smaller from here.")),
        "xfs" | "f2fs" if p.system.is_some() => Err(format!("{name} uses {}, which can't be made smaller.", p.fstype)),
        "ntfs" if p.hibernated => Err(
            "Windows isn't fully shut down, so its drive can't be changed safely. Start Windows and choose Restart (not Shut down), then \
             start this installer again."
                .into(),
        ),
        "ntfs" | "ext2" | "ext3" | "ext4" | "btrfs" => Ok(match p.used_bytes {
            Some(used) => p.size_bytes.saturating_sub(used + headroom(used)),
            None => 0,
        }),
        _ => Ok(0),
    }
}

impl Alongside {
    /// The bytes Manifest OS gets on `disk`, or what's wrong with the choice as
    /// a person would read it.
    pub fn bytes(&self, disk: &Disk) -> Result<u64, String> {
        let room = disk.room.iter().find(|r| r.shrink == self.shrink);
        let Some(room) = room else {
            return Err(match (&self.shrink, &disk.no_room) {
                (_, Some(why)) => why.clone(),
                (Some(p), None) => format!("{p} can't be made smaller."),
                (None, None) => format!("{} has no free space of {MIN_GB} GB or more.", disk.title()),
            });
        };
        match (&self.shrink, self.gb) {
            (None, None) => Ok(room.most_bytes),
            (None, Some(_)) => Err("Manifest OS takes all of the free space: a size goes with a partition to make smaller.".into()),
            (Some(_), None) => Err("Say how much of the disk Manifest OS gets.".into()),
            (Some(_), Some(gb)) if gb < MIN_GB => Err(format!("Manifest OS needs at least {MIN_GB} GB.")),
            (Some(_), Some(gb)) if u64::from(gb) * GB > room.most_bytes => {
                Err(format!("{} can spare at most {} GB.", room.holds, room.most_bytes / GB))
            }
            (Some(_), Some(gb)) => Ok(u64::from(gb) * GB),
        }
    }
}

/// A partition table, as `sfdisk --json` prints it. Counted in sectors.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub label: String,
    pub sector: u64,
    first: u64,
    last: u64,
    parts: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    node: String,
    start: u64,
    size: u64,
    /// Its type, name, unique ID and flags: all a boot loader might know it by.
    identity: [String; 4],
}

impl Table {
    pub fn read(disk: &str) -> Result<Table> {
        let out = std::process::Command::new("sfdisk").args(["--json", disk]).output().context("running sfdisk")?;
        if !out.status.success() {
            bail!("can't read {disk}'s partition table: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Table::parse(&out.stdout)
    }

    fn parse(json: &[u8]) -> Result<Table> {
        let doc: Value = serde_json::from_slice(json).context("reading sfdisk's output")?;
        let table = &doc["partitiontable"];
        let number = |v: &Value, k: &str| v[k].as_u64();
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let parts = table["partitions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                Ok(Entry {
                    node: text(p, "node"),
                    start: number(p, "start").context("a partition has no start")?,
                    size: number(p, "size").context("a partition has no size")?,
                    identity: ["type", "name", "uuid", "attrs"].map(|k| text(p, k)),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Table {
            label: text(table, "label"),
            sector: number(table, "sectorsize").unwrap_or(512),
            first: number(table, "firstlba").unwrap_or(2048),
            last: number(table, "lastlba").unwrap_or(0),
            parts,
        })
    }

    /// The free stretches, as (first sector, sectors), kept to whole MiB.
    fn gaps(&self) -> Vec<(u64, u64)> {
        let align = MIB / self.sector;
        let mut parts: Vec<(u64, u64)> = self.parts.iter().map(|p| (p.start, p.start + p.size)).collect();
        parts.sort_unstable();
        parts.push((self.last + 1, self.last + 1));
        let mut free = self.first;
        let mut out = Vec::new();
        for (start, end) in parts {
            let (from, to) = (free.div_ceil(align) * align, start / align * align);
            if to > from {
                out.push((from, to - from));
            }
            free = free.max(end);
        }
        out
    }

    fn largest_gap(&self) -> Option<(u64, u64)> {
        self.gaps().into_iter().max_by_key(|(_, size)| *size)
    }

    fn find(&self, node: &str) -> Result<&Entry> {
        self.parts.iter().find(|p| p.node == node).with_context(|| format!("{node} isn't in the partition table"))
    }
}

/// The partition's number, from its device name: `/dev/nvme0n1p3` is 3.
fn number_of(node: &str) -> Result<u32> {
    let digits = node.len() - node.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    node[node.len() - digits..].parse().with_context(|| format!("{node} isn't a partition"))
}

/// The sectors `part` keeps after giving up `gb`, ending on a whole MiB.
fn kept_sectors(part: &Entry, gb: u32, sector: u64) -> Result<u64> {
    let align = MIB / sector;
    let end = (part.start + part.size).checked_sub(u64::from(gb) * GB / sector).context("the partition is smaller than that")?;
    (end / align * align).checked_sub(part.start).filter(|s| *s > 0).context("the partition is smaller than that")
}

/// What the filesystem in a partition of this many sectors is shrunk to: a
/// little less, so that no tool's rounding leaves it past the end.
fn filesystem_bytes(sectors: u64, sector: u64) -> u64 {
    sectors * sector - MIB
}

/// Everything about making room that can be refused, asked while the disk is
/// still untouched.
pub fn check(disk: &Disk, beside: &Alongside, ctx: &Ctx) -> Result<()> {
    step("Checking the room beside what's there");
    if let Err(problem) = beside.bytes(disk) {
        bail!("can't install beside what's on {}: {problem}", disk.title());
    }
    let (Some(node), Some(gb)) = (&beside.shrink, beside.gb) else { return Ok(()) };
    let part = disk.partitions.iter().find(|p| p.path == *node).with_context(|| format!("{node} isn't on {}", disk.title()))?;
    let table = Table::read(&disk.path)?;
    let size = filesystem_bytes(kept_sectors(table.find(node)?, gb, table.sector)?, table.sector);
    let holds = part.system.as_deref().unwrap_or(&part.label);
    match part.fstype.as_str() {
        // Without --force it refuses a volume that's marked as damaged or that
        // Windows still has open, and this goes through all of it first.
        "ntfs" => ctx.shell(&format!("ntfsresize --no-action --no-progress-bar --size {size} {node} </dev/null"), true).with_context(|| {
            format!(
                "{holds}'s drive ({node}) can't be made smaller safely. In Windows, let it check the drive (`chkdsk /f`), choose Restart, \
                 and start this installer again"
            )
        }),
        "ext2" | "ext3" | "ext4" => ctx
            .shell(&format!("e2fsck -fn {node}"), true)
            .with_context(|| format!("{holds}'s filesystem ({node}) has errors. Start the system that uses it, let it repair them, and shut it down")),
        "btrfs" => ctx
            .shell(&format!("[ \"$(btrfs inspect-internal dump-super {node} | awk '$1 == \"num_devices\" {{ print $2 }}')\" = 1 ]"), true)
            .with_context(|| format!("{holds}'s filesystem ({node}) is spread over several disks, which can't be made smaller from here")),
        other => bail!("{node} holds {other}, which can't be made smaller"),
    }
}

/// A partition to make: its size in MiB (`None` is the rest of the room), and
/// sfdisk's letter for its type.
pub type Wanted = (Option<u64>, &'static str);

/// Make the partitions wanted beside what's on `disk`, and return their devices
/// in the same order.
pub fn make_partitions(disk: &str, beside: &Alongside, wanted: &[Wanted], ctx: &Ctx) -> Result<Vec<String>> {
    if ctx.dry_run {
        if let (Some(node), Some(gb)) = (&beside.shrink, beside.gb) {
            println!("  · would make {node} {gb} GB smaller");
        }
        return Ok((1..=wanted.len()).map(|n| format!("{disk}-new{n}")).collect());
    }
    let mut table = Table::read(disk)?;
    println!("  · the partition table as it is now, which `sfdisk {disk}` takes to put it back:");
    ctx.shell(&format!("sfdisk --dump {disk} | sed 's/^/      /'"), true)?;

    let room = match (&beside.shrink, beside.gb) {
        (Some(node), Some(gb)) => {
            let (smaller, at) = shrink(disk, &table, node, gb, ctx)?;
            table = smaller;
            table.gaps().into_iter().find(|(start, _)| *start == at)
        }
        _ => table.largest_gap(),
    };
    let (start, sectors) = room.context("there's no free space where there should be")?;

    step("Partitioning");
    let script = append_script(start, sectors, table.sector, wanted)?;
    ctx.shell(
        &format!(
            "set -e\n\
             printf '{script}' | sfdisk --append --wipe never --wipe-partitions always {disk}\n\
             udevadm settle >/dev/null 2>&1 || true"
        ),
        true,
    )?;
    let after = Table::read(disk)?;
    unchanged(&table, &after, None)?;
    let mut new: Vec<&Entry> = after.parts.iter().filter(|p| !table.parts.iter().any(|o| o.start == p.start)).collect();
    new.sort_by_key(|p| p.start);
    if new.len() != wanted.len() {
        bail!("{} partitions were made instead of {}", new.len(), wanted.len());
    }
    Ok(new.into_iter().map(|p| p.node.clone()).collect())
}

/// Take away the partitions a failed install made: those `before` doesn't have.
/// Nothing is mounted or in use by now ([`crate::storage::release`]).
pub fn undo(disk: &str, before: &Table, ctx: &Ctx) -> Result<()> {
    let now = Table::read(disk)?;
    let made = made_since(before, &now);
    if made.is_empty() {
        return Ok(());
    }
    step("Taking the unfinished install off the disk");
    let numbers = made.iter().map(|p| number_of(&p.node).map(|n| n.to_string())).collect::<Result<Vec<_>>>()?;
    // The firmware may have an entry for the new system by now, which would
    // point at nothing.
    let ids: Vec<&str> = made.iter().map(|p| p.identity[2].as_str()).filter(|id| !id.is_empty()).collect();
    ctx.shell(
        &format!(
            "set -e\n\
             sfdisk --delete {disk} {}\n\
             udevadm settle >/dev/null 2>&1 || true\n\
             for id in {}; do\n\
                efibootmgr -v 2>/dev/null | grep -i \"$id\" | sed -n 's/^Boot\\([0-9A-Fa-f]\\{{4\\}}\\).*/\\1/p' |\n\
                    while read -r n; do efibootmgr -q -b \"$n\" -B || true; done\n\
             done",
            numbers.join(" "),
            ids.join(" ")
        ),
        true,
    )?;
    let kept = Table { parts: now.parts.iter().filter(|p| !made.contains(p)).cloned().collect(), ..now.clone() };
    unchanged(&kept, &Table::read(disk)?, None)
}

/// The partitions in `now` that aren't in `before`, whatever size those have
/// become.
fn made_since<'a>(before: &Table, now: &'a Table) -> Vec<&'a Entry> {
    now.parts.iter().filter(|p| !before.parts.iter().any(|o| o.start == p.start || o.identity[2] == p.identity[2])).collect()
}

/// sfdisk's lines for the wanted partitions, one after another from `start`.
fn append_script(start: u64, sectors: u64, sector: u64, wanted: &[Wanted]) -> Result<String> {
    let (mut at, end) = (start, start + sectors);
    let mut out = String::new();
    for (mib, kind) in wanted {
        let size = mib.map_or(end.saturating_sub(at), |m| m * MIB / sector);
        if size == 0 || at + size > end {
            bail!("the layout needs more than the {} there are", human_size(sectors * sector));
        }
        out.push_str(&format!("start={at}, size={size}, type={kind}\n"));
        at += size;
    }
    Ok(out)
}

/// Make the filesystem in `node` smaller, then the partition. Returns the table
/// after, and the first sector of the room that made.
fn shrink(disk: &str, table: &Table, node: &str, gb: u32, ctx: &Ctx) -> Result<(Table, u64)> {
    step("Making room beside what's there");
    let part = table.find(node)?;
    let sectors = kept_sectors(part, gb, table.sector)?;
    let size = filesystem_bytes(sectors, table.sector);
    let fstype = ctx.output(true, "blkid", &["-p", "-s", "TYPE", "-o", "value", node])?;
    println!("  · making {node} {gb} GB smaller. Files in the way are moved first, which can take a while. Don't turn the computer off");
    match fstype.as_str() {
        // --force answers its question. What it would otherwise look past,
        // `check` refused.
        "ntfs" => ctx.shell(&format!("ntfsresize --force --no-progress-bar --size {size} {node} </dev/null"), true),
        // -p makes only repairs that lose nothing. 1 is "repaired".
        "ext2" | "ext3" | "ext4" => {
            ctx.shell(&format!("e2fsck -fp {node}; [ $? -le 1 ] || exit 1; resize2fs {node} {}K", size / 1024), true)
        }
        "btrfs" => ctx.shell(
            &format!(
                "set -e; dir=$(mktemp -d); mount {node} \"$dir\"; \
                 trap 'umount \"$dir\"; rmdir \"$dir\"' EXIT; btrfs filesystem resize {size} \"$dir\""
            ),
            true,
        ),
        other => bail!("{node} holds {other}, which can't be made smaller"),
    }
    .with_context(|| format!("couldn't make the filesystem on {node} smaller. Its partition is unchanged"))?;

    // Only the size: sfdisk keeps the partition's start, type, name and IDs,
    // which the other system's boot loader knows it by.
    let n = number_of(node)?;
    ctx.shell(
        &format!("set -e; echo ',{sectors}' | sfdisk --wipe never -N {n} {disk}; udevadm settle >/dev/null 2>&1 || true"),
        true,
    )
    .with_context(|| format!("couldn't make the partition {node} smaller"))?;
    let after = Table::read(disk)?;
    unchanged(table, &after, Some((node, sectors)))?;
    let align = MIB / table.sector;
    Ok((after, (part.start + sectors).div_ceil(align) * align))
}

/// Fail unless every partition in `before` is still there in `after`, the same
/// but for `resized`.
fn unchanged(before: &Table, after: &Table, resized: Option<(&str, u64)>) -> Result<()> {
    for old in &before.parts {
        let mut want = old.clone();
        if let Some((_, size)) = resized.filter(|(node, _)| *node == old.node) {
            want.size = size;
        }
        if after.find(&old.node).ok() != Some(&want) {
            bail!("{} isn't as it should be after the change. The table from before is in this log, to put back with sfdisk", old.node);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Windows makes of a 256 GB disk, with a recovery partition after C:.
    const WINDOWS: &str = r#"{"partitiontable":{"label":"gpt","id":"X","device":"/dev/nvme0n1","unit":"sectors","firstlba":34,
        "lastlba":500118158,"sectorsize":512,"partitions":[
        {"node":"/dev/nvme0n1p1","start":2048,"size":204800,"type":"C12A7328-F81F-11D2-BA4B-00A0C93EC93B","uuid":"A","name":"EFI system partition"},
        {"node":"/dev/nvme0n1p2","start":206848,"size":32768,"type":"E3C9E316-0B5C-4DB8-817D-F92DF00215AE","uuid":"B","name":"Microsoft reserved partition"},
        {"node":"/dev/nvme0n1p3","start":239616,"size":498237440,"type":"EBD0A0A2-B9E5-4433-87C0-68B6B72699C7","uuid":"C","name":"Basic data partition"},
        {"node":"/dev/nvme0n1p4","start":498477056,"size":1638400,"type":"DE94BBA4-06D1-4D40-A16A-BFD50179D6AC","uuid":"D","attrs":"RequiredPartition GUID:63"}]}}"#;

    fn windows() -> Table {
        Table::parse(WINDOWS.as_bytes()).unwrap()
    }

    fn partition(path: &str, fstype: &str, gb: u64, used: u64) -> Partition {
        Partition {
            path: path.into(),
            size_bytes: gb * GB,
            fstype: fstype.into(),
            label: "Data".into(),
            system: (fstype == "ntfs").then(|| "Windows".to_string()),
            used_bytes: Some(used * GB),
            hibernated: false,
            starts_windows: false,
            mountpoint: None,
        }
    }

    fn disk(partitions: Vec<Partition>) -> Disk {
        Disk {
            path: "/dev/nvme0n1".into(),
            model: "Disk".into(),
            size_bytes: 256 * GB,
            transport: "nvme".into(),
            removable: false,
            partitions,
            systems: vec!["Windows".into()],
            problem: None,
            room: Vec::new(),
            no_room: None,
        }
    }

    #[test]
    fn a_full_windows_disk_has_room_only_inside_windows() {
        let t = windows();
        // Under 2 MiB of slack at the end isn't room.
        assert!(t.largest_gap().is_none_or(|(_, s)| s * 512 < 2 * MIB), "{:?}", t.gaps());
        let d = disk(vec![partition("/dev/nvme0n1p1", "vfat", 0, 0), partition("/dev/nvme0n1p3", "ntfs", 255, 60)]);
        let (rooms, why) = rooms(&d, Some(&t), true);
        assert_eq!(why, None);
        assert_eq!(rooms, [Room { shrink: Some("/dev/nvme0n1p3".into()), holds: "Windows".into(), most_bytes: 185 * GB }]);
    }

    #[test]
    fn only_what_a_failed_install_made_is_taken_away() {
        let before = windows();
        let mut now = windows();
        now.parts[2].size -= 100 * GB / 512;
        let start = now.parts[2].start + now.parts[2].size;
        assert!(made_since(&before, &now).is_empty(), "a smaller Windows is still Windows");
        let new = Entry { node: "/dev/nvme0n1p5".into(), start, size: 2048, identity: ["U", "", "E", ""].map(String::from) };
        now.parts.push(new.clone());
        assert_eq!(made_since(&before, &now), [&new]);
    }

    #[test]
    fn what_keeps_a_partition_its_size_is_said() {
        let why = |p: Partition| rooms(&disk(vec![p]), Some(&windows()), true).1.unwrap_or_default();
        assert!(why(partition("/dev/nvme0n1p3", "ntfs", 100, 80)).contains("Windows can spare 10 GB"));
        assert!(why(partition("/dev/nvme0n1p3", "BitLocker", 200, 0)).contains("BitLocker"));
        assert!(why(Partition { hibernated: true, ..partition("/dev/nvme0n1p3", "ntfs", 200, 9) }).contains("Restart"));
        assert!(why(partition("/dev/nvme0n1p3", "swsuspend", 200, 9)).contains("hibernated"));
        assert!(why(partition("/dev/nvme0n1p3", "crypto_LUKS", 200, 9)).contains("encrypted"));
        // One that couldn't be looked into isn't offered.
        assert!(!why(Partition { used_bytes: None, ..partition("/dev/nvme0n1p3", "ntfs", 200, 9) }).is_empty());
        let fine = disk(vec![partition("/dev/nvme0n1p3", "ntfs", 200, 9)]);
        assert!(rooms(&fine, Some(&windows()), false).1.unwrap().contains("UEFI"));
        let mbr = Table { label: "dos".into(), ..windows() };
        assert!(rooms(&fine, Some(&mbr), true).1.unwrap().contains("GPT"));
    }

    #[test]
    fn a_choice_is_held_to_the_room_there_is() {
        let mut d = disk(vec![]);
        d.room = vec![Room { shrink: Some("/dev/sda3".into()), holds: "Windows".into(), most_bytes: 100 * GB }];
        let ask = |json: &str| serde_json::from_str::<Alongside>(json).unwrap().bytes(&d);
        assert_eq!(ask(r#"{"shrink":"/dev/sda3","gb":60}"#), Ok(60 * GB));
        assert!(ask(r#"{"shrink":"/dev/sda3","gb":101}"#).unwrap_err().contains("at most 100 GB"));
        assert!(ask(r#"{"shrink":"/dev/sda3","gb":5}"#).unwrap_err().contains("at least 20 GB"));
        assert!(ask(r#"{"shrink":"/dev/sda3"}"#).is_err());
        assert!(ask(r#"{"shrink":"/dev/sda1","gb":60}"#).is_err());
        assert!(ask("{}").unwrap_err().contains("free space"));
    }

    #[test]
    fn a_smaller_partition_ends_on_a_whole_mib_and_holds_its_filesystem() {
        let t = windows();
        let c = t.find("/dev/nvme0n1p3").unwrap();
        let kept = kept_sectors(c, 80, 512).unwrap();
        assert_eq!((c.start + kept) % 2048, 0);
        assert!((c.size - kept) * 512 >= 80 * GB && (c.size - kept) * 512 < 80 * GB + MIB);
        assert!(filesystem_bytes(kept, 512) < kept * 512);
        assert!(kept_sectors(c, 300, 512).is_err());
    }

    #[test]
    fn new_partitions_follow_each_other_and_stay_in_the_room() {
        let wanted = [(Some(550), "U"), (Some(1024), "S"), (None, "L")];
        let script = append_script(4096, 40 * GB / 512 / 2048 * 2048, 512, &wanted).unwrap();
        assert_eq!(
            script,
            "start=4096, size=1126400, type=U\nstart=1130496, size=2097152, type=S\nstart=3227648, size=74899456, type=L\n"
        );
        assert!(append_script(4096, 2048, 512, &wanted).is_err());
    }

    /// With the real sfdisk, on a file.
    #[test]
    fn the_other_systems_partitions_come_through_unchanged() {
        let file = std::env::temp_dir().join(format!("manifest-os-table-{}", std::process::id()));
        std::fs::File::create(&file).unwrap().set_len(60 * GB).unwrap();
        let disk = file.to_str().unwrap();
        let sh = |script: String| {
            let out = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
            assert!(out.status.success(), "{script}: {}", String::from_utf8_lossy(&out.stderr));
        };
        // The numbers don't follow the order on the disk, as after a repair.
        sh(format!(
            "printf 'label: gpt\\nstart=2048, size=204800, type=U, name=EFI\\n\
             start=100000000, size=1000000, type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, attrs=\"RequiredPartition GUID:63\"\\n\
             start=239616, size=99760384, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name=\"Basic data partition\"\\n' | sfdisk -q {disk}"
        ));
        let before = Table::read(disk).unwrap();
        let c = before.parts.iter().find(|p| p.start == 239616).unwrap().clone();
        let kept = kept_sectors(&c, 25, 512).unwrap();
        sh(format!("echo ',{kept}' | sfdisk -q --wipe never -N {} {disk}", number_of(&c.node).unwrap()));
        let smaller = Table::read(disk).unwrap();
        unchanged(&before, &smaller, Some((&c.node, kept))).unwrap();
        assert!(unchanged(&before, &smaller, None).is_err());

        let gap = smaller.gaps().into_iter().find(|(s, _)| *s == c.start + kept).unwrap();
        assert!(gap.1 * 512 >= 25 * GB);
        let script = append_script(gap.0, gap.1, 512, &[(Some(550), "U"), (None, "L")]).unwrap();
        sh(format!("printf '{script}' | sfdisk -q --append --wipe never {disk}"));
        let after = Table::read(disk).unwrap();
        unchanged(&smaller, &after, None).unwrap();
        assert_eq!(after.parts.len(), 5);
        std::fs::remove_file(&file).unwrap();
    }
}
