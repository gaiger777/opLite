#!/bin/bash
# FT VM(계획 177)만 켜는 QEMU를 qemu.lock의 소스에 이 폴더의 *.patch를 더해 빌드해 orbivisor-qemu-ft-<판>-<번호>.el10.<arch>.rpm을 만든다(돌리는 머신의 구조).
# 쓰는 법: packaging/qemu-ft/build.sh --out <dir> [--lock <파일>] [--cache <dir>] [--jobs N]
# el10에서 돌린다. 필요한 것은 아래 NEEDS(CRB 저장소가 켜져 있어야 한다). --deps를 주면 먼저 깐다.
set -euo pipefail
umask 022
DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
NEEDS=(gcc make patch ninja-build python3 python3-pip python3-setuptools python3-wheel pkgconf-pkg-config flex bison xz curl diffutils findutils rpm-build
	glib2-devel pixman-devel gnutls-devel libseccomp-devel libselinux-devel libaio-devel numactl-devel libfdt-devel zlib-devel)

die() {
	echo "build-qemu-ft: $*" >&2
	exit 1
}

OUT="" LOCK=$DIR/qemu.lock CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/orbivisor-qemu-ft JOBS=$(nproc) DEPS=""
while [ $# -gt 0 ]; do
	case $1 in
	--deps)
		DEPS=1
		shift
		continue
		;;
	esac
	[ $# -ge 2 ] || die "usage: $0 --out <dir> [--lock <file>] [--cache <dir>] [--jobs N] [--deps]"
	case $1 in
	--out) OUT=$2 ;;
	--lock) LOCK=$2 ;;
	--cache) CACHE=$2 ;;
	--jobs) JOBS=$2 ;;
	*) die "unknown option $1" ;;
	esac
	shift 2
done
[ -n "$OUT" ] || die "--out is missing"
lock() { sed -n "s/^$1=//p" "$LOCK"; }
VERSION=$(lock version) URL=$(lock url) SHA256=$(lock sha256) RELEASE=$(lock release)
[ -n "$VERSION" ] && [ -n "$URL" ] && [ ${#SHA256} = 64 ] && [ -n "$RELEASE" ] || die "$LOCK needs version, url, sha256 and release"
[ "$(cd "$DIR" && LC_ALL=C && export LC_ALL && cat ./*.patch | sha256sum | cut -d' ' -f1)" = "$(lock patches)" ] ||
	die "the patches do not match $LOCK; raise release and update patches"

mkdir -p "$OUT" "$CACHE"
OUT=$(cd "$OUT" && pwd)
TAR=$CACHE/${URL##*/}
[ -f "$TAR" ] || { curl -sSfL --proto '=https' -o "$TAR.part" "$URL" && mv "$TAR.part" "$TAR"; }
# 받아 둔 것도 늘 다시 본다.
echo "$SHA256  $TAR" | sha256sum -c --quiet - >&2 || die "$TAR does not match the sha256 in $LOCK"
if [ -n "$DEPS" ]; then
	dnf -yq install dnf-plugins-core >&2
	dnf config-manager --set-enabled crb >&2
	dnf -yq install "${NEEDS[@]}" >&2
fi

ARCH=$(uname -m)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK/build"
tar -xJf "$TAR" -C "$WORK"
SRC=$WORK/qemu-$VERSION
for patch in "$DIR"/*.patch; do
	patch -d "$SRC" -p1 --fuzz=0 <"$patch" >&2
done
PREFIX=/opt/orbivisor/qemu-ft
cd "$WORK/build"
"$SRC/configure" --prefix="$PREFIX" --sysconfdir=/etc --localstatedir=/var --target-list="$ARCH-softmmu" --with-pkgversion="orbivisor-$RELEASE" \
	--without-default-features --disable-docs --disable-download \
	--enable-kvm --enable-tcg --enable-gnutls --enable-seccomp --enable-selinux --enable-colo-proxy --enable-replication \
	--enable-vnc --enable-pixman --enable-numa --enable-linux-aio --enable-fdt --enable-membarrier --enable-malloc-trim >&2
make -j"$JOBS" >&2
STAGE=$WORK/stage
make install DESTDIR="$STAGE" >&2
# 노드의 UEFI 펌웨어를 쓰므로 함께 온 것은 싣지 않는다.
find "$STAGE$PREFIX/share/qemu" \( -name 'edk2-*' -o -path '*/firmware/*' \) -type f -delete
install -Dm0644 -t "$STAGE$PREFIX/share/licenses" "$SRC/COPYING" "$SRC/COPYING.LIB" "$SRC/LICENSE"
strip "$STAGE$PREFIX/bin/qemu-system-$ARCH"
rm -rf "${STAGE:?}/var" "${STAGE:?}/etc"

rpmbuild -bb --quiet --define "_topdir $WORK/rpm" --define "ver $VERSION" --define "rel $RELEASE" --define "stage $STAGE" "$DIR/orbivisor-qemu-ft.spec" >&2
for rpm in "$WORK"/rpm/RPMS/*/*.rpm; do
	cp "$rpm" "$OUT/"
	echo "$OUT/${rpm##*/}"
done
