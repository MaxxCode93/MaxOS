#!/usr/bin/env bash
# Creates VirtualBox / QEMU test disk images in OUT_DIR (default: /mnt/c/vm or /tmp/maxos-disks).
# Usage: ./tools/mk_test_disks.sh [OUT_DIR]
set -euo pipefail

OUT="${1:-/mnt/c/vm}"
if [ ! -d "$OUT" ]; then
    OUT="/tmp/maxos-disks"
fi
mkdir -p "$OUT"

echo "Generating test disk images in: $OUT"

# 1. data.img (64 MiB) -> for VirtualBox SATA port 1 (data.vdi)
if [ ! -f "$OUT/data.img" ]; then
    truncate -s 64M "$OUT/data.img"
    echo "  + $OUT/data.img (64 MiB blank for /data)"
else
    echo "  = $OUT/data.img already exists (kept)"
fi

# 2. test_blank.img (64 MiB) -> for testing Format -> MaxFS from MaxOS ("Este equipo")
truncate -s 64M "$OUT/test_blank.img"
echo "  + $OUT/test_blank.img (64 MiB blank)"

# 3. Optional formatted test images if mkfs tools are available
if command -v mkfs.vfat >/dev/null 2>&1; then
    truncate -s 32M "$OUT/test_fat16.img"
    mkfs.vfat -F 16 -n MAXFAT16 "$OUT/test_fat16.img" >/dev/null
    echo "  + $OUT/test_fat16.img (32 MiB FAT16)"

    truncate -s 64M "$OUT/test_fat32.img"
    mkfs.vfat -F 32 -n MAXFAT32 "$OUT/test_fat32.img" >/dev/null
    echo "  + $OUT/test_fat32.img (64 MiB FAT32)"
fi

if command -v mkfs.exfat >/dev/null 2>&1; then
    truncate -s 64M "$OUT/test_exfat.img"
    mkfs.exfat -L MAXEXFAT "$OUT/test_exfat.img" >/dev/null
    echo "  + $OUT/test_exfat.img (64 MiB exFAT)"
fi

if command -v mkfs.ntfs >/dev/null 2>&1; then
    truncate -s 64M "$OUT/test_ntfs.img"
    mkfs.ntfs -F -f -L MAXNTFS "$OUT/test_ntfs.img" >/dev/null
    echo "  + $OUT/test_ntfs.img (64 MiB NTFS)"
fi

cat <<'EOF'

PowerShell (VirtualBox, VM "MaxOS" apagada):
  $vb = "C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"
  & $vb convertfromraw C:\vm\data.img C:\vm\data.vdi --format VDI
  & $vb storageattach MaxOS --storagectl SATA --port 1 --device 0 --type hdd --medium C:\vm\data.vdi
  & $vb convertfromraw C:\vm\test_blank.img C:\vm\test_blank.vdi --format VDI
  & $vb storageattach MaxOS --storagectl SATA --port 2 --device 0 --type hdd --medium C:\vm\test_blank.vdi

QEMU (ejemplo con data.img + un disco USB de prueba):
  cargo xtask x86 --userland --data /tmp/maxos-disks/data.img --gui --ps2 --run \
    --qemu "-drive if=none,id=u0,format=raw,file=/tmp/maxos-disks/test_ntfs.img -device qemu-xhci -device usb-storage,drive=u0"
EOF
