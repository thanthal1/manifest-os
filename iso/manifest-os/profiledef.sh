#!/usr/bin/env bash
# shellcheck disable=SC2034

iso_name="manifestos"
# MUST stay <= 11 characters. A FAT volume label is 11 bytes, so anything longer
# is silently truncated when a writer extracts the ISO onto a FAT32 stick
# (Rufus "ISO Image mode", UNetbootin, drag-and-drop). The kernel cmdline still
# searches for the full label, matches nothing, and the boot dies looking for
# its own medium. "MANIFESTOS_202607" truncated to exactly "MANIFESTOS_" and
# cost a user a non-booting USB. Arch's own releng uses ARCH_YYYYMM (11) for
# this reason. iso/build.sh enforces the limit.
iso_label="MOS_$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y%m)"
iso_publisher="Manifest OS <https://manifest.os>"
iso_application="Manifest OS Installer"
iso_version="$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y.%m.%d)"
install_dir="arch"
buildmodes=('iso')
bootmodes=('bios.syslinux'
           'uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
# About a tenth more than xz takes, and read eight times as fast: everything the
# live system starts comes out of this.
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '19' '-b' '1M')
# For a test that's thrown away: minutes sooner, and a bigger file.
if [[ -n ${QUICK_ISO:-} ]]; then
  airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '3' '-b' '256K')
  iso_version+="-quick"
fi
bootstrap_tarball_compression=('zstd' '-c' '-T0' '--auto-threads=logical' '--long' '-19')
file_permissions=(
  ["/etc/shadow"]="0:0:400"
  ["/root"]="0:0:750"
  ["/root/.automated_script.sh"]="0:0:755"
  ["/root/.gnupg"]="0:0:700"
  ["/usr/local/bin/choose-mirror"]="0:0:755"
  ["/usr/local/bin/Installation_guide"]="0:0:755"
  ["/usr/local/bin/livecd-sound"]="0:0:755"
  ["/usr/local/bin/manifest"]="0:0:755"
  ["/usr/local/bin/manifest-os"]="0:0:755"
  ["/usr/local/bin/manifest-gui"]="0:0:755"
  ["/usr/local/bin/manifest-welcome"]="0:0:755"
)
