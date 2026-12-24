#!/usr/bin/env bash
# Make an ISO that starts with Secure Boot on. build.sh runs this.
#
#   iso/sign.sh ISO SHIM_DIR KEY_DIR
#
# The firmware starts shim, which Microsoft signed (SHIM_DIR holds Debian's
# packages of it, from `manifest secure-boot fetch`). Shim starts what KEY_DIR's
# key signed, once the person has approved the key: the first time, it says
# “Verification failed”, and in the menu after that they choose “Enroll key from
# disk”, MANIFESTOS, manifest-os.cer. With Secure Boot off nothing is different.
#
# KEY_DIR's key is made if there's none. It's private, and never on the ISO. A
# new one means everybody approves the ISO again, nothing worse.
set -euo pipefail
iso="$(realpath "$1")" shim="$(realpath "$2")" keys="$3"
for tool in xorriso sbsign mcopy mlabel bsdtar openssl; do
    command -v "$tool" >/dev/null || { echo "$tool is needed to sign the ISO (pacman -S libisoburn sbsigntools mtools)" >&2; exit 1; }
done

if [[ ! -s $keys/iso.key ]]; then
    mkdir -p -m 700 "$keys"
    (umask 077 && openssl req -new -x509 -newkey rsa:2048 -nodes -sha256 -days 3650 -subj '/CN=Manifest OS install medium/' \
        -keyout "$keys/iso.key" -out "$keys/iso.pem" 2>/dev/null)
    echo "made a key for signing ISOs, in $keys"
fi

new="$(mktemp -d "$(dirname "$iso")/.sign.XXXXXX")"
trap 'rm -rf "${new:?}"' EXIT
for deb in "$shim"/*.deb; do
    bsdtar -xOf "$deb" 'data.tar.*' | bsdtar -xf - -C "$new"
done
osirrox() { xorriso -osirrox on "$@"; }
osirrox -indev "$iso" -extract_boot_images "$new/boot" \
    -extract /arch/boot/x86_64/vmlinuz-linux "$new/vmlinuz" -extract /EFI/BOOT/BOOTx64.EFI "$new/loader" 2>/dev/null
fat="$(ls "$new"/boot/eltorito_img*_uefi.img)"
sign() { sbsign --key "$keys/iso.key" --cert "$keys/iso.pem" --output "$2" "$1" 2>/dev/null; }
mkdir "$new/signed"
sign "$new/vmlinuz" "$new/signed/vmlinuz-linux"
sign "$new/loader" "$new/signed/grubx64.efi" # the name shim looks for, whatever it is
cp "$new/usr/lib/shim/shimx64.efi.signed" "$new/signed/BOOTx64.EFI"
cp "$new/usr/lib/shim/mmx64.efi.signed" "$new/signed/mmx64.efi"
openssl x509 -in "$keys/iso.pem" -outform der -out "$new/signed/manifest-os.cer"

# In the image the firmware reads, and in the ISO's own files, which is what a
# stick has that was made by copying them (Rufus's “ISO mode”).
export MTOOLS_SKIP_CHECK=1
mcopy -D o -o -i "$fat" "$new/signed/BOOTx64.EFI" "$new/signed/grubx64.efi" "$new/signed/mmx64.efi" ::/EFI/BOOT/
mcopy -D o -o -i "$fat" "$new/signed/vmlinuz-linux" ::/arch/boot/x86_64/vmlinuz-linux
mcopy -D o -o -i "$fat" "$new/signed/manifest-os.cer" ::/
mlabel -i "$fat" ::MANIFESTOS # how the key menu names it
xorriso -indev "$iso" -outdev "$new/signed.iso" \
    -map "$new/signed/BOOTx64.EFI" /EFI/BOOT/BOOTx64.EFI -map "$new/signed/grubx64.efi" /EFI/BOOT/grubx64.efi \
    -map "$new/signed/mmx64.efi" /EFI/BOOT/mmx64.efi -map "$new/signed/manifest-os.cer" /manifest-os.cer \
    -map "$new/signed/vmlinuz-linux" /arch/boot/x86_64/vmlinuz-linux \
    -boot_image any replay -append_partition 2 0xef "$fat" >"$new/log" 2>&1 || { tail -n 20 "$new/log" >&2; exit 1; }
mv -f "$new/signed.iso" "$iso"
echo "signed for Secure Boot: $iso"
