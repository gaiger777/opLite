#!/bin/sh
# 이미 빌드한 릴리스 바이너리로 Debian 패키지 둘을 만든다: orbivisor_<version>_amd64.deb(실제 패키지)와
# oplite_<version>_amd64.deb(옛 이름의 빈 전환 패키지 — 설치된 oplite가 dist-upgrade로 orbivisor로 넘어가게 함).
# 쓰는 법: packaging/deb/build-deb.sh <version> <out dir>
# (ORBIVISOR_RESTORE_IMAGE_DIR가 있으면 셋째 패키지 orbivisor-restore-image_<version>_amd64.deb도 — 아래)
# 바이너리(orbivisord, orbivisorctl)는 ORBIVISOR_VERSION=<version>으로 빌드해 둔다(--version이 그 버전이 아니면 실패한다):
#   pnpm -C web build && ORBIVISOR_VERSION=<version> cargo build --release -p orbivisord --features web-ui -p orbivisorctl
# 바이너리 위치는 기본 target/release이고 ORBIVISOR_BIN_DIR로 바꾼다.
# ORBIVISOR_APT_KEY(APT 저장소 공개 키 파일, armor가 아닌 gpg --export)가 있으면
# /usr/share/keyrings/oplite-archive-keyring.gpg로 싣는다.
# 구독 키 공개 키: 바이너리를 ORBIVISOR_LICENSE_KEYS로 빌드한 정식 패키지는 그 값을 여기에도 준다. 없으면
# 저장소의 개발 키를 믿는 바이너리이므로 ORBIVISOR_DEV_LICENSE=1(개발 패키지)일 때만 만든다.
# ORBIVISOR_LICENSE_KEYS에는 정규 base64(44자, 32바이트) 항목이 하나 이상 있어야 하고, 개발 키가 들어 있으면
# 안 되며, orbivisord에 그 값이 그대로 들어 있어야 한다(그 값으로 빌드했는지).
# 파일 복원 도우미 이미지(계획 69): ORBIVISOR_RESTORE_IMAGE_DIR이 있으면 셋째 패키지
# orbivisor-restore-image_<version>_amd64.deb(/usr/share/orbivisor/restore/x86_64)도 만든다. 그 디렉터리는
# packaging/restore-image/build.sh --arch x86_64 --version <version> --out <dir>의 결과여야 한다 — manifest.json의
# 이미지 판이 이 버전과 저장소의 packaging/restore-image/debian.lock으로 만든 것인지 본다.
# 게스트 도구(계획 96): ORBIVISOR_GUEST_TOOLS_ISO(packaging/guest-tools/build.sh --version <version>의 ISO)가 있으면
# orbivisor-guest-tools_<version>_all.deb(/usr/share/orbivisor/guest-tools/)도 만든다.
# SBOM(계획 153): ORBIVISOR_SBOM_DIR(scripts/sbom.sh <dir> <version>의 결과)을 /usr/share/orbivisor/sbom에 싣는다. 정식 패키지는
# 꼭 있어야 한다(packaging/stage-sbom.sh).
set -eu
# 만드는 파일·디렉터리 권한이 호출한 셸의 umask에 휘둘리지 않게 한다.
umask 022

usage() {
	echo "usage: $0 <version> <out dir>" >&2
	exit 2
}

[ $# -eq 2 ] || usage
VERSION=$1
OUT_DIR=$2
[ -n "$VERSION" ] || usage

# 옛 이름 OPL_LICENSE_KEYS·OPL_APT_KEY·OPL_BIN_DIR로 빌드하는 릴리스 파이프라인도 한 릴리스 동안 받는다(계획 74 — 빠지면
# 말없이 키링 없는 패키지가 나오거나 다른 바이너리를 담는다).
ORBIVISOR_LICENSE_KEYS=${ORBIVISOR_LICENSE_KEYS:-${OPL_LICENSE_KEYS:-}}

if [ -z "${ORBIVISOR_LICENSE_KEYS:-}" ] && [ "${ORBIVISOR_DEV_LICENSE:-}" != 1 ]; then
	echo "build-deb: ORBIVISOR_LICENSE_KEYS is not set; set it for a release build or ORBIVISOR_DEV_LICENSE=1 for a development package" >&2
	exit 1
fi

DEB_DIR=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$DEB_DIR/../.." && pwd)
BIN_DIR=${ORBIVISOR_BIN_DIR:-${OPL_BIN_DIR:-$ROOT/target/release}}

if [ -n "${ORBIVISOR_LICENSE_KEYS:-}" ]; then
	DEV_KEY=$(cat "$ROOT/crates/orbivisor-types/keys/dev-license.pub")
	set -f
	old_ifs=$IFS
	IFS=,
	n=0
	for k in $ORBIVISOR_LICENSE_KEYS; do
		k=$(printf %s "$k" | tr -d ' \t\n')
		[ -n "$k" ] || continue
		n=$((n + 1))
		# 표준 base64 정규형(44자, = 끝, 풀었다 다시 만들면 같음)이고 32바이트여야 한다.
		# GNU base64는 패딩 없는 값·끝 비트가 0이 아닌 값도 풀어 주므로 길이와 왕복을 함께 본다.
		if [ "${#k}" != 44 ] || [ "${k%=}" = "$k" ] ||
			[ "$(printf %s "$k" | base64 -d 2>/dev/null | base64)" != "$k" ] ||
			[ "$(printf %s "$k" | base64 -d 2>/dev/null | wc -c | tr -d ' ')" != 32 ]; then
			echo "build-deb: ORBIVISOR_LICENSE_KEYS entry is not a base64 Ed25519 public key: $k" >&2
			exit 1
		fi
		if [ "$k" = "$DEV_KEY" ]; then
			echo "build-deb: ORBIVISOR_LICENSE_KEYS contains the development key; use ORBIVISOR_DEV_LICENSE=1 for a development package" >&2
			exit 1
		fi
	done
	IFS=$old_ifs
	set +f
	if [ "$n" -eq 0 ]; then
		echo "build-deb: ORBIVISOR_LICENSE_KEYS has no keys" >&2
		exit 1
	fi
fi

for bin in orbivisord orbivisorctl; do
	if [ ! -x "$BIN_DIR/$bin" ]; then
		echo "build-deb: $BIN_DIR/$bin 이 없다(먼저 릴리스로 빌드한다)" >&2
		exit 1
	fi
	# 바이너리가 보이는 버전(--version)이 패키지 버전과 같아야 한다.
	got=$("$BIN_DIR/$bin" --version)
	if [ "$got" != "$bin $VERSION" ]; then
		echo "build-deb: $BIN_DIR/$bin --version이 '$got'이다(기대 '$bin $VERSION')." >&2
		echo "build-deb: ORBIVISOR_VERSION=$VERSION cargo build --release -p orbivisord --features web-ui -p orbivisorctl 로 다시 빌드한다" >&2
		exit 1
	fi
done
# 정식 패키지: orbivisord가 이 ORBIVISOR_LICENSE_KEYS로 빌드됐는지(빌드 값은 바이너리에 그대로 들어간다)
if [ -n "${ORBIVISOR_LICENSE_KEYS:-}" ] && ! grep -qaF -- "$ORBIVISOR_LICENSE_KEYS" "$BIN_DIR/orbivisord"; then
	echo "build-deb: orbivisord was not built with this ORBIVISOR_LICENSE_KEYS" >&2
	exit 1
fi

# sha256 <파일>: 16진 해시(Linux sha256sum, macOS shasum)
sha256() {
	if command -v sha256sum >/dev/null; then
		sha256sum "$1" | cut -d' ' -f1
	else
		shasum -a 256 "$1" | cut -d' ' -f1
	fi
}

TOOLS_ISO=${ORBIVISOR_GUEST_TOOLS_ISO:-}
if [ -n "$TOOLS_ISO" ] && [ "$(basename "$TOOLS_ISO")" != "orbivisor-guest-tools-$VERSION.iso" ]; then
	echo "build-deb: ORBIVISOR_GUEST_TOOLS_ISO must be orbivisor-guest-tools-$VERSION.iso (packaging/guest-tools/build.sh --version $VERSION)" >&2
	exit 1
fi

IMAGE_SRC=${ORBIVISOR_RESTORE_IMAGE_DIR:-}
IMAGE_LOCK="$ROOT/packaging/restore-image/debian.lock"
if [ -n "$IMAGE_SRC" ]; then
	for f in vmlinuz initrd.img proxy.img manifest.json; do
		[ -f "$IMAGE_SRC/$f" ] || {
			echo "build-deb: ORBIVISOR_RESTORE_IMAGE_DIR has no $f (packaging/restore-image/build.sh --arch x86_64 --out <dir>)" >&2
			exit 1
		}
	done
	lock_sha=$(sha256 "$IMAGE_LOCK")
	want="\"image_version\": \"orbivisor $VERSION lock-$(printf %s "$lock_sha" | cut -c1-12)\""
	if ! grep -qF -- "$want" "$IMAGE_SRC/manifest.json" || ! grep -qF '"arch": "x86_64"' "$IMAGE_SRC/manifest.json"; then
		echo "build-deb: $IMAGE_SRC is not an x86_64 image built for $VERSION with packaging/restore-image/debian.lock" >&2
		echo "build-deb: packaging/restore-image/build.sh --arch x86_64 --version $VERSION --out $IMAGE_SRC 로 다시 빌드한다" >&2
		exit 1
	fi
fi

APT_KEY=${ORBIVISOR_APT_KEY:-${OPL_APT_KEY:-}}
if [ -n "$APT_KEY" ] && [ ! -f "$APT_KEY" ]; then
	echo "build-deb: ORBIVISOR_APT_KEY의 $APT_KEY 이 없다" >&2
	exit 1
fi
# apt의 Signed-By는 .gpg 확장자의 armor 키를 읽지 못한다.
if [ -n "$APT_KEY" ] && head -n 1 "$APT_KEY" | grep -q '^-----BEGIN PGP'; then
	echo "build-deb: ORBIVISOR_APT_KEY must be a binary keyring (gpg --export, not --armor)" >&2
	exit 1
fi

STAGE=$(mktemp -d)
TRANS=$(mktemp -d)
IMAGE=$(mktemp -d)
TOOLS=$(mktemp -d)
trap 'rm -rf "$STAGE" "$TRANS" "$IMAGE" "$TOOLS"' EXIT
# mktemp -d는 0700이다. 패키지 루트(/)의 권한이 되므로 0755로 한다.
chmod 0755 "$STAGE" "$TRANS" "$IMAGE" "$TOOLS"

# 파일 트리. 옛 이름(opld, oplctl, 유닛 opld.service)은 상대 심볼릭 링크다.
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/lib/systemd/system" "$STAGE/usr/lib/sysctl.d" \
	"$STAGE/usr/share/orbivisor" "$STAGE/usr/share/doc/orbivisor"
install -m 0755 "$BIN_DIR/orbivisord" "$BIN_DIR/orbivisorctl" "$STAGE/usr/bin/"
ln -s orbivisord "$STAGE/usr/bin/opld"
ln -s orbivisorctl "$STAGE/usr/bin/oplctl"
install -m 0644 "$DEB_DIR/orbivisord.service" "$STAGE/usr/lib/systemd/system/orbivisord.service"
# 정적 별칭(계획 74): systemctl status|restart opld와 옛 VM 스코프의 Before=opld.service가 orbivisord.service를 가리킨다.
ln -s orbivisord.service "$STAGE/usr/lib/systemd/system/opld.service"
install -m 0644 "$DEB_DIR/orbivisor-sysctl.conf" "$STAGE/usr/lib/sysctl.d/60-orbivisor.conf"
install -m 0644 "$DEB_DIR/orbivisord.toml.example" "$STAGE/usr/share/orbivisor/orbivisord.toml.example"
# SELinux 정책 모듈(계획 98-6): postinst가 SELinux가 켜진 노드에서 넣는다.
mkdir -p "$STAGE/usr/share/orbivisor/selinux"
install -m 0644 "$DEB_DIR/selinux/orbivisor.cil" "$STAGE/usr/share/orbivisor/selinux/orbivisor.cil"
# ceph-volume의 Python 3.12 보정(EL10)과 부팅 때 OSD를 켜는 유닛의 덧붙임
mkdir -p "$STAGE/usr/share/orbivisor/ceph-volume" "$STAGE/usr/lib/systemd/system/ceph-volume@.service.d"
install -m 0644 "$ROOT/packaging/ceph-volume/sitecustomize.py" "$STAGE/usr/share/orbivisor/ceph-volume/sitecustomize.py"
install -m 0644 "$ROOT/packaging/ceph-volume/orbivisor.conf" "$STAGE/usr/lib/systemd/system/ceph-volume@.service.d/orbivisor.conf"
install -m 0644 "$DEB_DIR/copyright" "$STAGE/usr/share/doc/orbivisor/copyright"
ORBIVISOR_LICENSE_KEYS=$ORBIVISOR_LICENSE_KEYS sh "$ROOT/packaging/stage-sbom.sh" "$VERSION" "$STAGE"
# swtpm AppArmor 덧붙임(계획 59): Ubuntu·Debian swtpm 프로필의 local 파일이 이것을 include한다(postinst).
mkdir -p "$STAGE/etc/apparmor.d/abstractions"
install -m 0644 "$DEB_DIR/apparmor/orbivisor-swtpm" "$STAGE/etc/apparmor.d/abstractions/orbivisor-swtpm"
# 저장소 공개 키: opld가 쓰는 소스 파일의 Signed-By(경로는 옛 이름 그대로)
if [ -n "$APT_KEY" ]; then
	mkdir -p "$STAGE/usr/share/keyrings"
	install -m 0644 "$APT_KEY" "$STAGE/usr/share/keyrings/oplite-archive-keyring.gpg"
fi

# 전환 패키지 oplite: 문서 디렉터리의 copyright만, 유지 스크립트 없음.
mkdir -p "$TRANS/usr/share/doc/oplite"
install -m 0644 "$DEB_DIR/copyright" "$TRANS/usr/share/doc/oplite/copyright"

# debian_dir <트리> <control.in>: control과 md5sums를 만든다. Installed-Size(KiB)는 DEBIAN을 넣기 전에 잰다.
debian_dir() {
	size=$(du -sk "$1" | cut -f1)
	mkdir -p "$1/DEBIAN"
	sed -e "s/@VERSION@/$VERSION/g" -e "s/@INSTALLED_SIZE@/$size/" "$2" >"$1/DEBIAN/control"
	chmod 0644 "$1/DEBIAN/control"
	# dpkg --verify가 보는 md5sums(usr 아래 파일, 정렬 — 링크는 넣지 않는다)
	(cd "$1" && find usr -type f | LC_ALL=C sort | xargs md5sum) >"$1/DEBIAN/md5sums"
	chmod 0644 "$1/DEBIAN/md5sums"
}
debian_dir "$STAGE" "$DEB_DIR/control.in"
for script in postinst prerm postrm; do
	install -m 0755 "$DEB_DIR/$script" "$STAGE/DEBIAN/$script"
done
# /etc 아래 파일은 conffile이다(관리자가 고친 것을 업그레이드가 덮지 않는다).
echo /etc/apparmor.d/abstractions/orbivisor-swtpm >"$STAGE/DEBIAN/conffiles"
chmod 0644 "$STAGE/DEBIAN/conffiles"
debian_dir "$TRANS" "$DEB_DIR/oplite.control.in"

# 도우미 이미지 패키지: 이미지 파일, copyright, 이미지를 만든 debian.lock(들어 있는 Debian 바이너리의 출처)
if [ -n "$IMAGE_SRC" ]; then
	mkdir -p "$IMAGE/usr/share/orbivisor/restore/x86_64" "$IMAGE/usr/share/doc/orbivisor-restore-image"
	install -m 0644 "$IMAGE_SRC/vmlinuz" "$IMAGE_SRC/initrd.img" "$IMAGE_SRC/proxy.img" "$IMAGE_SRC/manifest.json" \
		"$IMAGE/usr/share/orbivisor/restore/x86_64/"
	install -m 0644 "$DEB_DIR/restore-image.copyright" "$IMAGE/usr/share/doc/orbivisor-restore-image/copyright"
	install -m 0644 "$IMAGE_LOCK" "$IMAGE/usr/share/doc/orbivisor-restore-image/debian.lock"
	install -m 0644 "$ROOT/packaging/restore-image/proxy.lock" "$IMAGE/usr/share/doc/orbivisor-restore-image/proxy.lock"
	debian_dir "$IMAGE" "$DEB_DIR/restore-image.control.in"
fi

# 게스트 도구 패키지(계획 96): 도구 ISO와 copyright
if [ -n "$TOOLS_ISO" ]; then
	mkdir -p "$TOOLS/usr/share/orbivisor/guest-tools" "$TOOLS/usr/share/doc/orbivisor-guest-tools"
	install -m 0644 "$TOOLS_ISO" "$TOOLS/usr/share/orbivisor/guest-tools/"
	install -m 0644 "$DEB_DIR/copyright" "$TOOLS/usr/share/doc/orbivisor-guest-tools/copyright"
	debian_dir "$TOOLS" "$DEB_DIR/guest-tools.control.in"
fi

mkdir -p "$OUT_DIR"
DEB="$OUT_DIR/orbivisor_${VERSION}_amd64.deb"
TRANS_DEB="$OUT_DIR/oplite_${VERSION}_amd64.deb"
dpkg-deb --build --root-owner-group -Zxz "$STAGE" "$DEB"
dpkg-deb --build --root-owner-group -Zxz "$TRANS" "$TRANS_DEB"
echo "$DEB"
echo "$TRANS_DEB"
if [ -n "$IMAGE_SRC" ]; then
	IMAGE_DEB="$OUT_DIR/orbivisor-restore-image_${VERSION}_amd64.deb"
	dpkg-deb --build --root-owner-group -Zxz "$IMAGE" "$IMAGE_DEB"
	echo "$IMAGE_DEB"
fi
if [ -n "$TOOLS_ISO" ]; then
	TOOLS_DEB="$OUT_DIR/orbivisor-guest-tools_${VERSION}_all.deb"
	dpkg-deb --build --root-owner-group -Zxz "$TOOLS" "$TOOLS_DEB"
	echo "$TOOLS_DEB"
fi
