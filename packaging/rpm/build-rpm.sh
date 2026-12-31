#!/bin/sh
# 이미 빌드한 릴리스 바이너리로 orbivisor-<version>-1.el10.<arch>.rpm을 만든다(x86_64·aarch64 — 돌리는 머신의 것).
# 쓰는 법: packaging/rpm/build-rpm.sh <version> <out dir>
# 바이너리는 el10에서 ORBIVISOR_VERSION=<version>으로 빌드해 둔다(packaging/deb/build-deb.sh의 머리말과 같다. 위치는
# target/release 또는 ORBIVISOR_BIN_DIR). 구독 키도 deb와 같다: 정식은 빌드에 쓴 ORBIVISOR_LICENSE_KEYS를 주고, 없으면
# ORBIVISOR_DEV_LICENSE=1(개발 패키지)일 때만 만든다. SBOM(ORBIVISOR_SBOM_DIR)도 deb와 같다. 필요한 것: rpmbuild(rpm-build).
# 서명 공개 키(계획 169): ORBIVISOR_RPM_KEYS_DIR의 RPM-GPG-KEY-orbivisor(armor, 바꾸는 중이면 여럿)와 ima-orbivisor.der(X.509)를
# 싣는다. 이 판을 깐 노드는 다음 판의 RPM이 그 키로 서명됐는지 본다. 정식 빌드에는 꼭 있어야 한다. 서명은 따로 sign-rpm.sh로 한다.
# 파일 복원 도우미 이미지(계획 69): ORBIVISOR_RESTORE_IMAGE_DIR(packaging/restore-image/build.sh --arch <이 머신> --version <version> --out <dir>)을
# /usr/share/orbivisor/restore/<arch>에 싣는다. 데몬은 제 판의 이미지만 쓰므로, 빠지면 업그레이드한 노드에서 파일 단위 복원이 꺼진다. deb처럼
# 꾸러미를 나누지 않는다 — 묶음 업그레이드와 되돌리기는 orbivisor 하나만 갈아 끼운다. 정식 빌드에는 꼭 있어야 한다.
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
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/lib/systemd/system" "$STAGE/usr/lib/sysctl.d" "$STAGE/usr/share/orbivisor/selinux" "$STAGE/usr/share/doc/orbivisor"
install -m 0755 "$BIN_DIR/orbivisord" "$BIN_DIR/orbivisorctl" "$STAGE/usr/bin/"
ln -s orbivisord "$STAGE/usr/bin/opld"
ln -s orbivisorctl "$STAGE/usr/bin/oplctl"
install -m 0644 "$DEB_DIR/orbivisord.service" "$STAGE/usr/lib/systemd/system/orbivisord.service"
ln -s orbivisord.service "$STAGE/usr/lib/systemd/system/opld.service"
install -m 0644 "$DEB_DIR/orbivisor-sysctl.conf" "$STAGE/usr/lib/sysctl.d/60-orbivisor.conf"
install -m 0644 "$DEB_DIR/orbivisord.toml.example" "$STAGE/usr/share/orbivisor/orbivisord.toml.example"
install -m 0644 "$DEB_DIR/selinux/orbivisor.cil" "$STAGE/usr/share/orbivisor/selinux/orbivisor.cil"
# ceph-volume의 Python 3.12 보정(EL10)과 부팅 때 OSD를 켜는 유닛의 덧붙임
mkdir -p "$STAGE/usr/share/orbivisor/ceph-volume" "$STAGE/usr/lib/systemd/system/ceph-volume@.service.d"
install -m 0644 "$ROOT/packaging/ceph-volume/sitecustomize.py" "$STAGE/usr/share/orbivisor/ceph-volume/sitecustomize.py"
install -m 0644 "$ROOT/packaging/ceph-volume/orbivisor.conf" "$STAGE/usr/lib/systemd/system/ceph-volume@.service.d/orbivisor.conf"
install -m 0644 "$DEB_DIR/copyright" "$STAGE/usr/share/doc/orbivisor/copyright"
sh "$ROOT/packaging/stage-sbom.sh" "$VERSION" "$STAGE"
SBOM_FILES='%{nil}'
[ ! -d "$STAGE/usr/share/orbivisor/sbom" ] || SBOM_FILES=/usr/share/orbivisor/sbom

KEY_FILES='%{nil}'
KEYS_DIR=${ORBIVISOR_RPM_KEYS_DIR:-}
if [ -n "$KEYS_DIR" ]; then
	gpg_key=$KEYS_DIR/RPM-GPG-KEY-orbivisor
	ima_cert=$KEYS_DIR/ima-orbivisor.der
	for f in "$gpg_key" "$ima_cert"; do
		[ -f "$f" ] || die "$f is missing"
		! grep -qa 'PRIVATE KEY' "$f" || die "$f contains a private key"
	done
	grep -q '^-----BEGIN PGP PUBLIC KEY BLOCK-----' "$gpg_key" || die "$gpg_key is not an armored OpenPGP public key"
	# 못 읽는 키를 실으면 그 판을 깐 노드가 다음 판을 모두 거절한다.
	mkdir "$WORK/keydb"
	rpmkeys --dbpath "$WORK/keydb" --import "$gpg_key" >&2 || die "rpm cannot import $gpg_key"
	openssl x509 -inform DER -in "$ima_cert" -noout 2>/dev/null || die "$ima_cert is not a DER certificate"
	mkdir -p "$STAGE/usr/share/orbivisor/keys"
	install -m 0644 "$gpg_key" "$ima_cert" "$STAGE/usr/share/orbivisor/keys/"
	KEY_FILES=/usr/share/orbivisor/keys
elif [ -n "${ORBIVISOR_LICENSE_KEYS:-}" ]; then
	die "ORBIVISOR_RPM_KEYS_DIR is not set; a release package carries the public keys it is signed with"
fi

IMAGE_FILES='%{nil}'
IMAGE_SRC=${ORBIVISOR_RESTORE_IMAGE_DIR:-}
if [ -n "$IMAGE_SRC" ]; then
	arch=$(uname -m)
	kernel=vmlinuz
	case $arch in
	arm64 | aarch64) arch=aarch64 kernel=Image ;;
	esac
	for f in "$kernel" initrd.img proxy.img manifest.json; do
		[ -f "$IMAGE_SRC/$f" ] || die "ORBIVISOR_RESTORE_IMAGE_DIR has no $f (packaging/restore-image/build.sh --arch $arch --version $VERSION --out <dir>)"
	done
	if ! grep -qF -- "\"image_version\": \"orbivisor $VERSION lock-" "$IMAGE_SRC/manifest.json" || ! grep -qF "\"arch\": \"$arch\"" "$IMAGE_SRC/manifest.json"; then
		die "$IMAGE_SRC is not an $arch image built for $VERSION"
	fi
	mkdir -p "$STAGE/usr/share/orbivisor/restore/$arch" "$STAGE/usr/share/doc/orbivisor/restore-image"
	install -m 0644 "$IMAGE_SRC/$kernel" "$IMAGE_SRC/initrd.img" "$IMAGE_SRC/proxy.img" "$IMAGE_SRC/manifest.json" "$STAGE/usr/share/orbivisor/restore/$arch/"
	install -m 0644 "$DEB_DIR/restore-image.copyright" "$STAGE/usr/share/doc/orbivisor/restore-image/copyright"
	install -m 0644 "$ROOT/packaging/restore-image/debian.lock" "$ROOT/packaging/restore-image/proxy.lock" "$STAGE/usr/share/doc/orbivisor/restore-image/"
	IMAGE_FILES=/usr/share/orbivisor/restore
elif [ -n "${ORBIVISOR_LICENSE_KEYS:-}" ]; then
	die "ORBIVISOR_RESTORE_IMAGE_DIR is not set; without the helper image, file restore stops working on upgraded nodes"
fi

rpmbuild -bb --quiet --define "_topdir $WORK/rpm" --define "_rpmdir $WORK/out" \
	--define "ver $VERSION" --define "stage $STAGE" --define "scripts $RPM_DIR" --define "sbom_files $SBOM_FILES" --define "key_files $KEY_FILES" --define "image_files $IMAGE_FILES" "$RPM_DIR/orbivisor.spec" >&2
for rpm in "$WORK"/out/*/*.rpm; do
	cp "$rpm" "$OUT_DIR/"
	echo "$OUT_DIR/$(basename "$rpm")"
done
