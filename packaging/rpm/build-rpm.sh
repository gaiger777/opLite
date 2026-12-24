#!/bin/sh
# 이미 빌드한 릴리스 바이너리로 orbivisor-<version>-1.el10.<arch>.rpm을 만든다(x86_64·aarch64 — 돌리는 머신의 것).
# 쓰는 법: packaging/rpm/build-rpm.sh <version> <out dir>
# 바이너리는 el10에서 ORBIVISOR_VERSION=<version>으로 빌드해 둔다(packaging/deb/build-deb.sh의 머리말과 같다. 위치는
# target/release 또는 ORBIVISOR_BIN_DIR). 구독 키도 deb와 같다: 정식은 빌드에 쓴 ORBIVISOR_LICENSE_KEYS를 주고, 없으면
# ORBIVISOR_DEV_LICENSE=1(개발 패키지)일 때만 만든다. SBOM(ORBIVISOR_SBOM_DIR)도 deb와 같다. 필요한 것: rpmbuild(rpm-build).
set -eu
umask 022

if [ $# -ne 2 ] || [ -z "$1" ]; then
	echo "usage: $0 <version> <out dir>" >&2
	exit 2
fi
VERSION=$1
mkdir -p "$2"
OUT_DIR=$(cd "$2" && pwd)
RPM_DIR=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$RPM_DIR/../.." && pwd)
DEB_DIR=$ROOT/packaging/deb
BIN_DIR=${ORBIVISOR_BIN_DIR:-$ROOT/target/release}

die() {
	echo "build-rpm: $1" >&2
	exit 1
}

case $VERSION in
*[!A-Za-z0-9._+~]*) die "an RPM version has only letters, digits and . _ + ~ (got '$VERSION')" ;;
esac
for bin in orbivisord orbivisorctl; do
	[ -x "$BIN_DIR/$bin" ] || die "$BIN_DIR/$bin is missing; build the release first"
	got=$("$BIN_DIR/$bin" --version)
	[ "$got" = "$bin $VERSION" ] || die "$BIN_DIR/$bin --version is '$got', not '$bin $VERSION' (build with ORBIVISOR_VERSION=$VERSION)"
done
if [ -n "${ORBIVISOR_LICENSE_KEYS:-}" ]; then
	case $ORBIVISOR_LICENSE_KEYS in
	*"$(cat "$ROOT/crates/orbivisor-types/keys/dev-license.pub")"*) die "ORBIVISOR_LICENSE_KEYS contains the development key" ;;
	esac
	grep -qaF -- "$ORBIVISOR_LICENSE_KEYS" "$BIN_DIR/orbivisord" || die "orbivisord was not built with this ORBIVISOR_LICENSE_KEYS"
elif [ "${ORBIVISOR_DEV_LICENSE:-}" != 1 ]; then
	die "ORBIVISOR_LICENSE_KEYS is not set; set it for a release build or ORBIVISOR_DEV_LICENSE=1 for a development package"
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
STAGE=$WORK/stage
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/lib/systemd/system" "$STAGE/usr/share/orbivisor/selinux" "$STAGE/usr/share/doc/orbivisor"
install -m 0755 "$BIN_DIR/orbivisord" "$BIN_DIR/orbivisorctl" "$STAGE/usr/bin/"
ln -s orbivisord "$STAGE/usr/bin/opld"
ln -s orbivisorctl "$STAGE/usr/bin/oplctl"
install -m 0644 "$DEB_DIR/orbivisord.service" "$STAGE/usr/lib/systemd/system/orbivisord.service"
ln -s orbivisord.service "$STAGE/usr/lib/systemd/system/opld.service"
install -m 0644 "$DEB_DIR/orbivisord.toml.example" "$STAGE/usr/share/orbivisor/orbivisord.toml.example"
install -m 0644 "$DEB_DIR/selinux/orbivisor.cil" "$STAGE/usr/share/orbivisor/selinux/orbivisor.cil"
install -m 0644 "$DEB_DIR/copyright" "$STAGE/usr/share/doc/orbivisor/copyright"
sh "$ROOT/packaging/stage-sbom.sh" "$VERSION" "$STAGE"
SBOM_FILES='%{nil}'
[ ! -d "$STAGE/usr/share/orbivisor/sbom" ] || SBOM_FILES=/usr/share/orbivisor/sbom

rpmbuild -bb --quiet --define "_topdir $WORK/rpm" --define "_rpmdir $WORK/out" \
	--define "ver $VERSION" --define "stage $STAGE" --define "scripts $RPM_DIR" --define "sbom_files $SBOM_FILES" "$RPM_DIR/orbivisor.spec" >&2
for rpm in "$WORK"/out/*/*.rpm; do
	cp "$rpm" "$OUT_DIR/"
	echo "$OUT_DIR/$(basename "$rpm")"
done
