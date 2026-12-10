#!/bin/sh
# cloud-init vendor-data 셸 스크립트 부분의 몸통(계획 96 §4.2): 도구 CD(이름표 OBVTOOLS)를 찾아 읽기 전용으로 붙이고
# 설치 스크립트를 돈다. 호스트가 앞에 `set -- <종류>`를 붙여 넣는다(auto|qemu_ga|orbivisor). Linux·FreeBSD.
kind=${1:-auto}
mnt=/run/orbivisor-tools
if [ "$(uname -s)" = FreeBSD ]; then
	dev=/dev/iso9660/OBVTOOLS
	[ -e "$dev" ] || { echo "orbivisor-tools: no OBVTOOLS CD" >&2; exit 1; }
	mkdir -p "$mnt" && mount_cd9660 "$dev" "$mnt" || exit 1
	sh "$mnt/freebsd/install.sh" --kind "$kind" --tools "$mnt"
else
	dev=$(blkid -L OBVTOOLS 2>/dev/null || findfs LABEL=OBVTOOLS 2>/dev/null) || { echo "orbivisor-tools: no OBVTOOLS CD" >&2; exit 1; }
	mkdir -p "$mnt" && mount -o ro "$dev" "$mnt" || exit 1
	sh "$mnt/linux/install.sh" --kind "$kind" --tools "$mnt"
fi
rc=$?
umount "$mnt" 2>/dev/null
exit $rc
