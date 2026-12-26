//! The disk: partition it, encrypt, format, mount. It's erased first, unless
//! Manifest OS goes beside what's there ([`crate::alongside`]), which lays out
//! the room it gets in the same way.
//!
//! What a person can choose is [`Storage`]. Two rules keep the number of
//! layouts small:
//!
//! * **An encrypted disk always has LVM inside.** One LUKS container holds
//!   root, swap and `/home`, so one passphrase opens everything, and nothing
//!   but `/boot` is left in the clear.
//! * **On BIOS, `/boot` gets its own ext4 partition** unless root is a plain
//!   ext4 one. GRUB has to read the kernel, and it can't open LUKS2 as
//!   cryptsetup makes it or every XFS feature. On UEFI the ESP is `/boot`.
//!
//! ```text
//! UEFI             [ESP] [swap] root [home]
//! UEFI, encrypted  [ESP] LUKS( LVM( [swap] root [home] ) )
//! BIOS             [boot] [swap] root [home]
//! BIOS, encrypted  boot LUKS( LVM( [swap] root [home] ) )
//! ```
//!
//! btrfs goes with systemd-boot, so it needs UEFI. After Bedrock's conversion
//! `/` is a folder of the disk's filesystem, and grub-mkconfig takes that
//! folder for a btrfs subvolume to mount as root; the next GRUB update would
//! leave the system unable to boot. Bedrock's installer refuses the pair.
//!
//! The engine can keep restore points on btrfs (`system.restore_points`): copies
//! of the system the boot menu lists. So the system is in a subvolume, `@`, with
//! `/home` outside it, and the ESP has room for the kernels of those copies.

use crate::alongside::{self, Alongside};
use crate::events::step;
use anyhow::{bail, Context, Result};
use manifest::base::Base;
use manifest::disk::{Disk, Wanted};
use manifest::exec::Ctx;
use serde::{Deserialize, Serialize};

/// The filesystem root and `/home` are made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Filesystem {
    Ext4,
    Btrfs,
    Xfs,
}

impl Filesystem {
    /// As `mount` calls it.
    fn fstype(self) -> &'static str {
        match self {
            Filesystem::Ext4 => "ext4",
            Filesystem::Btrfs => "btrfs",
            Filesystem::Xfs => "xfs",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Filesystem::Ext4 => "ext4",
            Filesystem::Btrfs => "btrfs",
            Filesystem::Xfs => "XFS",
        }
    }
}

/// How the disk is laid out: the plan's `storage`. The default is one
/// filesystem filling the disk. Sizes are in GB (powers of 1000), as disks are sold
/// and as the front-ends show them.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Storage {
    /// Left out, it's [`Storage::fitting_filesystem`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesystem: Option<Filesystem>,
    /// Encrypt everything but `/boot` with this passphrase, typed at each
    /// start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    /// A separate `/home`: the system gets this much and `/home` the rest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_gb: Option<u32>,
    /// A swap partition this big. Compressed swap in memory is a manifest's
    /// business (`system.zram`), and is used first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_gb: Option<u32>,
    /// Someone went through all of this, so what the setup would like of a disk
    /// (the manifest's `disk`) no longer counts, and nothing is filled in.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
}

/// The least the system needs, and what's worth giving a `/home`.
pub const MIN_ROOT_GB: u32 = 18;
pub const MIN_HOME_GB: u32 = 5;
/// `/boot`, and what LUKS and LVM keep for themselves.
const OVERHEAD_GB: u32 = 2;
/// The ESP in MiB. On btrfs it also holds the kernels of the restore points.
const ESP: u64 = 550;
const ESP_BTRFS: u64 = 2048;
const MIN_PASSPHRASE: usize = 8;

/// What's wrong with a disk passphrase, if anything, as a person would read
/// it. It's typed at a bare console before the system starts, so only
/// characters every keyboard layout can produce there are allowed.
pub fn passphrase_problem(passphrase: &str) -> Option<String> {
    if passphrase.is_empty() {
        Some("Choose a passphrase for the disk.".into())
    } else if !passphrase.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
        Some("Use unaccented letters, digits, spaces and symbols: others can't always be typed when the computer starts.".into())
    } else if passphrase.len() < MIN_PASSPHRASE {
        Some(format!("Use at least {MIN_PASSPHRASE} characters for the disk's passphrase."))
    } else if passphrase.len() > 500 {
        Some("A passphrase can be at most 500 characters.".into())
    } else {
        None
    }
}

impl Storage {
    /// The filesystem, where nobody chose one and it wasn't settled either
    /// ([`crate::plan::InstallPlan::settled`]): the one that starts anywhere.
    pub fn kind(&self) -> Filesystem {
        self.filesystem.unwrap_or(Filesystem::Ext4)
    }

    /// What to use when the person doesn't say: what the setup asks for, or
    /// needs for what it wants, if this computer can start from it. btrfs goes
    /// with systemd-boot, which needs UEFI and can't start another system
    /// (`kept`). ext4 starts anywhere.
    pub fn fitting_filesystem(uefi: bool, kept: bool, wants: &Wanted) -> Filesystem {
        match wants.filesystem() {
            Some("btrfs") if uefi && !kept => Filesystem::Btrfs,
            Some("xfs") => Filesystem::Xfs,
            _ => Filesystem::Ext4,
        }
    }

    /// These choices as the manifest's `disk`: what the system is on, for its own
    /// manifest to say. The passphrase stays out of it.
    pub fn as_disk(&self) -> Disk {
        Disk {
            filesystem: Some(self.kind().fstype().into()),
            encrypted: Some(self.passphrase.is_some()),
            separate_home: Some(self.root_gb.is_some()),
            swap_gb: Some(self.swap_gb.unwrap_or(0)),
        }
    }

    /// What's wrong with these choices for a disk this big, if anything, as a
    /// person would read it. `provision` checks this before touching anything.
    pub fn problem(&self, disk_bytes: u64, uefi: bool) -> Option<String> {
        if let Some(p) = self.passphrase.as_deref().and_then(passphrase_problem) {
            return Some(p);
        }
        if self.kind() == Filesystem::Btrfs && !uefi {
            return Some("btrfs needs a computer that starts with UEFI. This one started in BIOS mode: choose ext4 or XFS.".into());
        }
        if self.swap_gb == Some(0) {
            return Some("The swap partition needs a size.".into());
        }
        if self.swap_gb.is_none() && self.root_gb.is_none() {
            return None;
        }
        let disk = disk_bytes / 1_000_000_000;
        let esp = if self.kind() == Filesystem::Btrfs { 2 } else { 0 };
        let taken = u64::from(OVERHEAD_GB) + esp + u64::from(self.swap_gb.unwrap_or(0));
        let left = disk.saturating_sub(taken);
        match self.root_gb {
            Some(root) if root < MIN_ROOT_GB => Some(format!("The system needs at least {MIN_ROOT_GB} GB.")),
            Some(root) if left < u64::from(root) + u64::from(MIN_HOME_GB) => {
                Some(format!("That doesn't leave {MIN_HOME_GB} GB for /home on a {disk} GB disk. Make the system or the swap partition smaller."))
            }
            None if left < u64::from(MIN_ROOT_GB) => {
                Some(format!("That leaves the system less than {MIN_ROOT_GB} GB on a {disk} GB disk. Make the swap partition smaller."))
            }
            _ => None,
        }
    }

    /// Sizes to offer for a disk: the system's when `/home` is separate, and a
    /// swap partition's. Together they fit on any disk that holds both.
    pub fn suggested_sizes(disk_bytes: u64) -> (u32, u32) {
        let disk = u32::try_from(disk_bytes / 1_000_000_000).unwrap_or(u32::MAX);
        let swap = match disk {
            0..60 => 2,
            60..120 => 4,
            _ => 8,
        };
        let usable = disk.saturating_sub(OVERHEAD_GB + swap);
        ((usable / 5 * 3).clamp(MIN_ROOT_GB, 80), swap)
    }

    /// The layout in a line, for a review page: "ext4 · encrypted · 60 GB for
    /// the system, the rest for /home · 8 GB swap partition".
    pub fn summary(&self) -> String {
        let mut out = vec![self.kind().name().to_string()];
        out.push(if self.passphrase.is_some() { "encrypted".into() } else { "not encrypted".into() });
        if let Some(g) = self.root_gb {
            out.push(format!("{g} GB for the system, the rest for /home"));
        }
        if let Some(g) = self.swap_gb {
            out.push(format!("{g} GB swap partition"));
        }
        out.join(" · ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Esp,
    Boot,
    Swap,
    Root,
    Home,
    /// The LUKS container the others are in.
    Crypt,
}

/// A partition or logical volume, in the order they're made. `None` is the
/// rest of the space, so it's always last.
type Slot = (Role, Option<u64>);

fn mib(gb: u32) -> u64 {
    u64::from(gb) * 1_000_000_000 / 1_048_576
}

/// Swap, root and `/home`, wherever they're put.
fn volumes(s: &Storage) -> Vec<Slot> {
    let mut out = Vec::new();
    if let Some(g) = s.swap_gb {
        out.push((Role::Swap, Some(mib(g))));
    }
    out.push((Role::Root, s.root_gb.map(mib)));
    if s.root_gb.is_some() {
        out.push((Role::Home, None));
    }
    out
}

fn partitions(s: &Storage, uefi: bool) -> Vec<Slot> {
    let mut out = Vec::new();
    if uefi {
        out.push((Role::Esp, Some(if s.kind() == Filesystem::Btrfs { ESP_BTRFS } else { ESP })));
    } else if s.passphrase.is_some() || s.kind() != Filesystem::Ext4 {
        out.push((Role::Boot, Some(1024)));
    }
    if s.passphrase.is_some() {
        out.push((Role::Crypt, None));
    } else {
        out.extend(volumes(s));
    }
    out
}

/// sfdisk's letter for what a partition is.
fn sfdisk_type(role: Role) -> &'static str {
    match role {
        Role::Esp => "U",
        Role::Swap => "S",
        _ => "L",
    }
}

/// sfdisk's script for a set of partitions: GPT on UEFI, MBR on BIOS with the
/// boot flag on whichever partition GRUB starts from.
fn sfdisk_script(parts: &[Slot], uefi: bool) -> String {
    let starts = if parts.iter().any(|(r, _)| *r == Role::Boot) { Role::Boot } else { Role::Root };
    let mut out = format!("label: {}\n", if uefi { "gpt" } else { "dos" });
    for (role, size) in parts {
        let size = size.map(|m| format!("{m}MiB")).unwrap_or_default();
        let kind = sfdisk_type(*role);
        let flag = if !uefi && *role == starts { ",*" } else { "" };
        out.push_str(&format!(",{size},{kind}{flag}\n"));
    }
    out
}

/// Device path for partition `n` of `disk`: nvme/mmc devices need a `p`
/// separator (`/dev/nvme0n1p1`), plain `sdX` devices don't.
fn part_path(disk: &str, n: usize) -> String {
    let sep = if disk.chars().last().is_some_and(|c| c.is_ascii_digit()) { "p" } else { "" };
    format!("{disk}{sep}{n}")
}

/// The name the opened container goes by, here and on the installed system.
const CRYPT_NAME: &str = "cryptroot";

/// The subvolumes on btrfs.
const SYSTEM: &str = "@";
const HOME: &str = "@home";

/// `genfstab` for what [`prepare`] mounted. On btrfs `/` goes without its
/// subvolume: the boot entry names it, and a restore point has another one but
/// the same fstab.
pub const FSTAB: &str = r#"set -e
genfstab -U /mnt | sed -E '/^[^#[:space:]]+[[:space:]]+\/[[:space:]]+btrfs[[:space:]]/s/,?subvol(id)?=[^,[:space:]]+//g' >> /mnt/etc/fstab"#;

/// Lay out `disk` and mount it at /mnt, ready for the base system: the whole
/// disk, erased, or the room `beside` what's on it.
pub fn prepare(disk: &str, storage: &Storage, beside: Option<&Alongside>, uefi: bool, base: Base, ctx: &Ctx) -> Result<()> {
    release(disk, ctx);

    let parts = partitions(storage, uefi);
    let made = match beside {
        Some(beside) => {
            let wanted: Vec<alongside::Wanted> = parts.iter().map(|(role, size)| (*size, sfdisk_type(*role))).collect();
            alongside::make_partitions(disk, beside, &wanted, ctx)?
        }
        None => {
            step("Partitioning");
            let script = sfdisk_script(&parts, uefi);
            ctx.shell(
                &format!(
                    "set -e\n\
                     wipefs -af {disk} >/dev/null 2>&1 || true\n\
                     printf '{script}' | sfdisk --force --wipe always --wipe-partitions always {disk}\n\
                     partprobe {disk} >/dev/null 2>&1 || true\n\
                     udevadm settle >/dev/null 2>&1 || true"
                ),
                true,
            )?;
            (1..=parts.len()).map(|n| part_path(disk, n)).collect()
        }
    };
    let mut devices: Vec<(Role, String)> = parts.iter().map(|(role, _)| *role).zip(made).collect();

    let mut encrypted = None;
    if let Some(passphrase) = &storage.passphrase {
        let (_, container) = devices.pop().context("the layout has no partition to encrypt")?;
        devices.extend(encrypt(&container, passphrase, &volumes(storage), ctx)?);
        encrypted = Some(container);
    }

    step("Formatting");
    for (role, dev) in &devices {
        match role {
            Role::Esp => ctx.sudo("mkfs.fat", &["-F32", dev])?,
            Role::Boot => ctx.sudo("mkfs.ext4", &["-F", dev])?,
            Role::Swap => ctx.sudo("mkswap", &[dev])?,
            Role::Root | Role::Home => match storage.kind() {
                Filesystem::Ext4 => ctx.sudo("mkfs.ext4", &["-F", dev])?,
                Filesystem::Btrfs => ctx.sudo("mkfs.btrfs", &["-f", dev])?,
                Filesystem::Xfs => ctx.sudo("mkfs.xfs", &["-f", dev])?,
            },
            Role::Crypt => {}
        }
    }

    step("Mounting");
    // Root first: the others go inside it. genfstab reads the options (and the
    // swap in use) back, so what's mounted here is what the system mounts.
    // The type is given: `mount` guesses by reading the start of the partition,
    // which just after formatting can still show what was there before.
    let fstype = storage.kind().fstype();
    let btrfs = storage.kind() == Filesystem::Btrfs;
    // Restore points share what's on the disk until it changes, and by default a
    // file changes when it's read: btrfs notes when. Reading Arch's files once
    // after one wrote 90 MB. With `noatime` it's 5.
    let options = if btrfs { "noatime,compress=zstd:1" } else { "defaults" };
    // `/home` is a subvolume too, unless it has a partition.
    let home_inside = btrfs && storage.root_gb.is_none();
    for (role, dev) in devices.iter().filter(|(r, _)| *r == Role::Root).chain(devices.iter().filter(|(r, _)| *r != Role::Root)) {
        match role {
            Role::Root if btrfs => {
                ctx.sudo("mount", &["-t", fstype, dev, "/mnt"])?;
                ctx.sudo("btrfs", &["subvolume", "create", &format!("/mnt/{SYSTEM}")])?;
                if home_inside {
                    ctx.sudo("btrfs", &["subvolume", "create", &format!("/mnt/{HOME}")])?;
                }
                ctx.sudo("umount", &["/mnt"])?;
                ctx.sudo("mount", &["-t", fstype, "-o", &format!("{options},subvol={SYSTEM}"), dev, "/mnt"])?;
                if home_inside {
                    ctx.sudo("mount", &["--mkdir", "-t", fstype, "-o", &format!("{options},subvol={HOME}"), dev, "/mnt/home"])?;
                }
            }
            Role::Root => ctx.sudo("mount", &["-t", fstype, "-o", options, dev, "/mnt"])?,
            Role::Home => ctx.sudo("mount", &["--mkdir", "-t", fstype, "-o", options, dev, "/mnt/home"])?,
            // FAT has no owners. systemd-boot keeps its random seed here, so
            // only root may read it.
            Role::Esp => ctx.sudo("mount", &["--mkdir", "-t", "vfat", "-o", "umask=0077", dev, &format!("/mnt{}", base.esp())])?,
            Role::Boot => ctx.sudo("mount", &["--mkdir", "-t", "ext4", dev, "/mnt/boot"])?,
            Role::Swap => ctx.sudo("swapon", &[dev])?,
            Role::Crypt => {}
        }
    }
    match encrypted {
        Some(container) => write_unlock(&container, base, ctx),
        None => Ok(()),
    }
}

/// The tools the new system's initramfs and fsck need for this layout.
/// cryptsetup comes with systemd, and ext4's tools with `base`.
pub fn packages(storage: &Storage, base: Base) -> Vec<&'static str> {
    let mut out = Vec::new();
    if storage.passphrase.is_some() {
        out.push("lvm2");
        if base.apt() {
            out.push("cryptsetup-initramfs");
        }
        // Its systemd goes without the library until something brings that.
        if base == Base::OpenSuse {
            out.push("cryptsetup");
        }
    }
    match storage.kind() {
        Filesystem::Ext4 => {}
        Filesystem::Btrfs => out.push("btrfs-progs"),
        Filesystem::Xfs => out.push("xfsprogs"),
    }
    out
}

/// Everything [`packages`] can return, for the ISO to carry.
pub const ALL_PACKAGES: [&str; 3] = ["lvm2", "btrfs-progs", "xfsprogs"];

/// Let go of everything using the disk, so the kernel can re-read its partition
/// table: mounts and swap, then encrypted containers, LVM and RAID on it, which
/// an earlier attempt or the disk's old system may have left open. Best-effort.
pub fn release(disk: &str, ctx: &Ctx) {
    step("Releasing the disk");
    let _ = ctx.shell(
        &format!(
            "umount -R /mnt 2>/dev/null || true\n\
             swapoff -a 2>/dev/null || true\n\
             for p in $(lsblk -lnpo NAME {disk} 2>/dev/null | tail -n +2); do\n\
                umount -fR \"$p\" 2>/dev/null || true\n\
             done\n\
             lsblk -lnpo NAME,TYPE {disk} 2>/dev/null | tac | while read -r dev type; do\n\
                case \"$type\" in\n\
                    lvm) lvchange -an \"$dev\" ;;\n\
                    crypt) cryptsetup close \"$dev\" ;;\n\
                    raid*) mdadm --stop \"$dev\" ;;\n\
                esac >/dev/null 2>&1 || true\n\
             done\n\
             udevadm settle 2>/dev/null || true"
        ),
        true,
    );
}

/// Make `container` a LUKS2 one with the volumes inside, and leave it open.
fn encrypt(container: &str, passphrase: &str, volumes: &[Slot], ctx: &Ctx) -> Result<Vec<(Role, String)>> {
    step("Encrypting");
    // The passphrase goes over stdin: it's never in the log or a process list.
    ctx.cryptsetup(&["luksFormat", "--type", "luks2", "--batch-mode", "--key-file=-", container], passphrase)?;
    ctx.cryptsetup(&["open", "--key-file=-", container, CRYPT_NAME], passphrase)?;
    let opened = format!("/dev/mapper/{CRYPT_NAME}");
    // LVM finds groups by name across every disk, so a name of its own keeps
    // two Manifest OS disks in one computer apart.
    let group = format!("manifest_{}", random_suffix());
    ctx.sudo("pvcreate", &["-ff", "-y", &opened])?;
    ctx.sudo("vgcreate", &[&group, &opened])?;
    let mut out = Vec::new();
    for (role, size) in volumes {
        let name = match role {
            Role::Swap => "swap",
            Role::Home => "home",
            _ => "root",
        };
        let size = size.map(|m| format!("{m}m"));
        let amount: [&str; 2] = match &size {
            Some(s) => ["-L", s],
            None => ["-l", "100%FREE"],
        };
        ctx.sudo("lvcreate", &["-y", "-W", "y", amount[0], amount[1], "-n", name, &group])?;
        out.push((*role, format!("/dev/mapper/{group}-{name}")));
    }

    Ok(out)
}

/// What opens an encrypted disk at the start, where dracut makes the initramfs.
const DRACUT_UNLOCK: &str = "# Written by Manifest OS: the disk is encrypted.\n\
    add_dracutmodules+=\" crypt lvm \"\ninstall_items+=\" /etc/crypttab \"\n";

/// What the new system's initramfs needs to ask for the passphrase, written
/// before the base system so the first one built already has it. Both files
/// describe this disk, not the system, so they aren't the manifest's:
/// `crypttab.initramfs` names the container, which spares the kernel command
/// line a machine's UUID, and the mkinitcpio drop-in adds the hooks wherever
/// the distribution's own list puts the rest.
fn write_unlock(container: &str, base: Base, ctx: &Ctx) -> Result<()> {
    let uuid = ctx.output(true, "cryptsetup", &["luksUUID", container])?;
    if uuid.is_empty() && !ctx.dry_run {
        bail!("{container} has no LUKS UUID after being encrypted");
    }
    if base.apt() {
        // Its cryptsetup puts what this asks for in the initramfs by itself.
        return ctx.write_root("/mnt/etc/crypttab", &format!("{CRYPT_NAME} UUID={uuid} none luks,initramfs\n"));
    }
    if matches!(base, Base::Fedora | Base::OpenSuse) {
        // dracut only looks at the disks it finds in use, and in an installer
        // those are easily missed.
        ctx.write_root("/mnt/etc/crypttab", &format!("{CRYPT_NAME} UUID={uuid} none luks\n"))?;
        return ctx.write_root("/mnt/etc/dracut.conf.d/manifest-os-disk.conf", DRACUT_UNLOCK);
    }
    ctx.write_root("/mnt/etc/crypttab.initramfs", &format!("{CRYPT_NAME} UUID={uuid} none luks\n"))?;
    ctx.write_root("/mnt/etc/mkinitcpio.conf.d/manifest-os-disk.conf", INITRAMFS_HOOKS)
}

/// The keyboard hook moves ahead of autodetect, so the initramfs knows every
/// keyboard, not only the one plugged in when it was built: another one would
/// leave no way to type the passphrase.
const INITRAMFS_HOOKS: &str = r#"# Written by the Manifest OS installer: this disk is encrypted, with LVM inside.
_hooks=()
for _hook in "${HOOKS[@]}"; do
    case "$_hook" in
        keyboard | sd-encrypt | lvm2) ;;
        systemd) _hooks+=(systemd keyboard) ;;
        filesystems) _hooks+=(sd-encrypt lvm2 filesystems) ;;
        *) _hooks+=("$_hook") ;;
    esac
done
HOOKS=("${_hooks[@]}")
unset _hooks _hook
"#;

fn random_suffix() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/uuid").unwrap_or_default().chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage(json: &str) -> Storage {
        serde_json::from_str(json).unwrap()
    }

    const GB: u64 = 1_000_000_000;

    #[test]
    fn nvme_partitions_get_a_p() {
        assert_eq!(part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(part_path("/dev/sda", 2), "/dev/sda2");
    }

    #[test]
    fn the_default_is_one_root_filling_the_disk() {
        let s = storage("{}");
        assert_eq!(sfdisk_script(&partitions(&s, true), true), "label: gpt\n,550MiB,U\n,,L\n");
        assert_eq!(sfdisk_script(&partitions(&s, false), false), "label: dos\n,,L,*\n");
        assert_eq!(s.problem(20 * GB, true), None);
        assert!(packages(&s, Base::Arch).is_empty());
    }

    #[test]
    fn swap_and_home_are_partitions() {
        let s = storage(r#"{"root_gb":60,"swap_gb":8}"#);
        assert_eq!(
            sfdisk_script(&partitions(&s, true), true),
            "label: gpt\n,550MiB,U\n,7629MiB,S\n,57220MiB,L\n,,L\n"
        );
        // BIOS GRUB reads /boot from ext4 only, and starts from that partition.
        let s = storage(r#"{"root_gb":60,"swap_gb":8,"filesystem":"xfs"}"#);
        assert_eq!(
            sfdisk_script(&partitions(&s, false), false),
            "label: dos\n,1024MiB,L,*\n,7629MiB,S\n,57220MiB,L\n,,L\n"
        );
    }

    #[test]
    fn an_encrypted_disk_has_everything_in_one_container() {
        let s = storage(r#"{"root_gb":60,"swap_gb":8,"passphrase":"correct horse"}"#);
        assert_eq!(partitions(&s, true), [(Role::Esp, Some(550)), (Role::Crypt, None)]);
        assert_eq!(partitions(&s, false), [(Role::Boot, Some(1024)), (Role::Crypt, None)]);
        assert_eq!(volumes(&s), [(Role::Swap, Some(7629)), (Role::Root, Some(57220)), (Role::Home, None)]);
        assert!(!s.summary().contains("horse"));
    }

    #[test]
    fn choices_that_cannot_work_are_named() {
        let problem = |json: &str, gb: u64, uefi: bool| storage(json).problem(gb * GB, uefi).unwrap_or_default();
        assert!(problem(r#"{"filesystem":"btrfs"}"#, 500, false).contains("UEFI"));
        assert_eq!(problem(r#"{"filesystem":"btrfs"}"#, 500, true), "");
        assert_eq!(problem(r#"{"root_gb":60,"swap_gb":30}"#, 98, true), "");
        assert!(problem(r#"{"root_gb":60,"swap_gb":30,"filesystem":"btrfs"}"#, 98, true).contains("/home"));
        assert!(problem(r#"{"passphrase":"short"}"#, 500, true).contains("8 characters"));
        assert!(problem(r#"{"passphrase":"pässwörter"}"#, 500, true).contains("unaccented"));
        assert!(problem(r#"{"swap_gb":10}"#, 25, true).contains("swap partition smaller"));
        assert!(problem(r#"{"root_gb":10}"#, 500, true).contains("at least 18 GB"));
        assert!(problem(r#"{"root_gb":95}"#, 100, true).contains("/home"));
        assert_eq!(problem(r#"{"root_gb":60,"swap_gb":8}"#, 100, true), "");
    }

    #[test]
    fn fstab_leaves_out_which_subvolume_the_system_is() {
        let filter = FSTAB.split_once("| ").unwrap().1.split_once(" >>").unwrap().0;
        let run = |line: &str| {
            let script = format!("printf '%s\\n' '{line}' | {filter}");
            String::from_utf8(std::process::Command::new("bash").args(["-c", &script]).output().unwrap().stdout).unwrap()
        };
        assert_eq!(run("UUID=a\t/\tbtrfs\trw,relatime,compress=zstd:1,subvol=/@\t0 0"), "UUID=a\t/\tbtrfs\trw,relatime,compress=zstd:1\t0 0\n");
        assert_eq!(run("UUID=a / btrfs rw,subvolid=256,subvol=/@ 0 0"), "UUID=a / btrfs rw 0 0\n");
        let home = "UUID=a /home btrfs rw,subvol=/@home 0 0";
        assert_eq!(run(home).trim(), home);
    }

    /// The drop-in is bash that mkinitcpio sources after its own config.
    #[test]
    fn the_initramfs_hooks_land_in_the_right_places() {
        let script = format!(
            "HOOKS=(base systemd autodetect microcode modconf kms keyboard sd-vconsole block filesystems fsck)\n\
             {INITRAMFS_HOOKS}\n{INITRAMFS_HOOKS}\necho \"${{HOOKS[*]}}\""
        );
        let out = std::process::Command::new("bash").args(["-c", &script]).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "base systemd keyboard autodetect microcode modconf kms sd-vconsole block sd-encrypt lvm2 filesystems fsck"
        );
    }

    #[test]
    fn suggested_sizes_fit_the_disk() {
        for gb in [32, 43, 64, 120, 256, 500, 2000, 20_000] {
            let bytes = gb * 1_000_000_000;
            let (root, swap) = Storage::suggested_sizes(bytes);
            let both = Storage { root_gb: Some(root), swap_gb: Some(swap), ..Storage::default() };
            assert_eq!(both.problem(bytes, true), None, "on {gb} GB: {root} and {swap}");
        }
    }
}
