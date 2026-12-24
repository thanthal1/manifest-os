#!/usr/bin/env bash
# In the live system of a test VM: put another system on a disk, or check that
# it came through an install unharmed.
#
#   neighbour.sh make windows|linux DISK      lay it out as that system does
#   neighbour.sh check DISK                   compare with what `make` left
#
# Windows's own files can't be had here, so its boot loader is a stand-in: a
# GRUB that says WINDOWS-STANDIN-STARTED on the serial port. The partitions and
# filesystems are real. Some files are put at the far end of the drive, where
# making it smaller has to move them. The Linux is one os-prober recognises,
# with a kernel that isn't one.
set -euo pipefail

[[ -d /run/archiso ]] || { echo "this isn't the live system" >&2; exit 1; }
notes=/run/neighbour
part() { [[ $1 == *[0-9] ]] && echo "${1}p$2" || echo "$1$2"; }

# What's in a partition, as a list of checksums.
files_in() {
    local dir; dir="$(mktemp -d)"
    mount -o ro "$1" "$dir"
    (cd "$dir" && find . -type f -print0 | sort -z | xargs -0r sha256sum)
    umount "$dir"; rmdir "$dir"
}

# Fill a drive so that what's kept lies beyond space that's free again.
fill() {
    fallocate -l "$2" "$1/in-the-way"
    mkdir -p "$1/Users/ada/Pictures"
    for n in $(seq 200); do head -c $((RANDOM * 60 + 1)) /dev/urandom >"$1/Users/ada/Pictures/$n.raw"; done
    head -c 300M /dev/urandom >"$1/Users/ada/video.mkv"
    sync
    unlink "$1/in-the-way"
}

make_windows() {
    local disk=$1 dir=/run/neighbour-c
    # Windows puts its recovery partition after the big one.
    local big=$(($(blockdev --getsize64 "$disk") / 1048576 - 750))
    sfdisk -q --wipe always "$disk" <<S
label: gpt
size=100MiB, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="EFI system partition", attrs="GUID:63"
size=16MiB, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE, name="Microsoft reserved partition", attrs="GUID:63"
size=${big}MiB, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7, name="Basic data partition"
type=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC, attrs="RequiredPartition GUID:63"
S
    udevadm settle
    mkfs.fat -F32 -n SYSTEM "$(part "$disk" 1)" >/dev/null
    mkntfs -Q -L Windows "$(part "$disk" 3)" >/dev/null
    mkntfs -Q -L Recovery "$(part "$disk" 4)" >/dev/null
    mkdir -p "$dir"
    cat >/run/standin.cfg <<'S'
serial --unit=0 --speed=115200
terminal_output console serial
echo WINDOWS-STANDIN-STARTED
sleep 3
halt
S
    grub-mkstandalone -O x86_64-efi -o /run/standin.efi --modules="serial echo sleep halt" "boot/grub/grub.cfg=/run/standin.cfg" 2>/dev/null
    mount "$(part "$disk" 1)" "$dir"
    mkdir -p "$dir/EFI/Microsoft/Boot" "$dir/EFI/Boot"
    cp /run/standin.efi "$dir/EFI/Microsoft/Boot/bootmgfw.efi"
    cp /run/standin.efi "$dir/EFI/Boot/bootx64.efi"
    head -c 28K /dev/urandom >"$dir/EFI/Microsoft/Boot/BCD" # os-prober looks for it
    umount "$dir"
    mount "$(part "$disk" 3)" "$dir"
    mkdir -p "$dir/Windows/System32"
    head -c 40M /dev/urandom >"$dir/Windows/System32/ntoskrnl.exe"
    fill "$dir" 22G
    umount "$dir"
    efibootmgr -q -c -d "$disk" -p 1 -L "Windows Boot Manager" -l '\EFI\Microsoft\Boot\bootmgfw.efi' || true
    ntfsresize --info --force --no-progress-bar "$(part "$disk" 3)" | grep -i "resize at\|space in use" || true
}

make_linux() {
    local disk=$1 dir=/run/neighbour-root
    printf 'label: gpt\nsize=300MiB, type=U\ntype=L\n' | sfdisk -q --wipe always "$disk"
    udevadm settle
    mkfs.fat -F32 "$(part "$disk" 1)" >/dev/null
    mkfs.ext4 -qF "$(part "$disk" 2)"
    mkdir -p "$dir"
    mount "$(part "$disk" 2)" "$dir"
    mkdir -p "$dir/etc" "$dir/lib64" "$dir/boot/grub"
    # What os-prober takes for a Linux: a dynamic linker, and a kernel its own
    # GRUB starts.
    echo stand-in | tee "$dir/lib64/ld-linux-x86-64.so.2" "$dir/boot/vmlinuz-6.1" >"$dir/boot/initrd.img-6.1"
    local id; id="$(blkid -s UUID -o value "$(part "$disk" 2)")"
    cat >"$dir/boot/grub/grub.cfg" <<S
menuentry "Neighbour Linux 1" {
    search --no-floppy --fs-uuid --set=root $id
    linux /boot/vmlinuz-6.1 root=UUID=$id ro quiet
    initrd /boot/initrd.img-6.1
}
S
    printf 'NAME=Neighbour\nPRETTY_NAME="Neighbour Linux 1"\nID=neighbour\n' >"$dir/etc/os-release"
    fill "$dir" 22G
    umount "$dir"
}

case "$1" in
    make)
        "make_$2" "$3"
        mkdir -p "$notes"
        echo "$2" >"$notes/kind"
        sfdisk --dump "$3" | grep '^/dev' >"$notes/table"
        [[ $2 == windows ]] && big=3 || big=2
        echo "$big" >"$notes/big"
        for n in $(seq "$(wc -l <"$notes/table")"); do
            if ((n == big)); then files_in "$(part "$3" "$n")" >"$notes/files"
            else sha256sum "$(part "$3" "$n")"; fi
        done >"$notes/whole"
        echo "NEIGHBOUR made $2: $(wc -l <"$notes/files") files"
        ;;
    check)
        bad=()
        big="$(<"$notes/big")"
        # Every other partition, to the byte.
        sha256sum --quiet -c "$notes/whole" || bad+=("another partition was written to")
        diff "$notes/files" <(files_in "$(part "$2" "$big")") >/run/files.diff || bad+=("files changed")
        # The table: only the big one's size.
        now="$(sfdisk --dump "$2" | grep '^/dev' | head -n "$(wc -l <"$notes/table")")"
        diff <(sed -E "${big}s/size= *[0-9]+//" "$notes/table") <(sed -E "${big}s/size= *[0-9]+//" <<<"$now") || bad+=("the table changed")
        if [[ $(<"$notes/kind") == windows ]]; then
            ntfsresize --check --force "$(part "$2" "$big")" || bad+=("NTFS is damaged")
        else
            e2fsck -fn "$(part "$2" "$big")" >/dev/null || bad+=("ext4 is damaged")
        fi
        echo "NEIGHBOUR unharmed=$( ((${#bad[@]})) && echo "no: ${bad[*]}" || echo yes)"
        ;;
esac
