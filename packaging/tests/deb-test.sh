#!/bin/bash
# orbivisor 패키지와 전환 패키지 oplite를 Debian 13 컨테이너 안에서 설치해 본다(root, systemd는 돌지 않음).
# 셋째 인자(파일 복원 도우미 이미지 꾸러미 orbivisor-restore-image)가 있으면 그것도 설치해 파일 자리·판을 본다.
# 쓰는 법(CI): docker run --rm -v "$PWD:/work" debian:13 bash /work/packaging/tests/deb-test.sh /work/<orbivisor deb> /work/<oplite deb> [/work/<orbivisor-restore-image deb>]
set -eu

[ $# -eq 2 ] || [ $# -eq 3 ] || {
	echo "usage: $0 <orbivisor deb> <oplite deb> [<orbivisor-restore-image deb>]" >&2
	exit 2
}
DEB=$1
TRANS_DEB=$2
IMAGE_DEB=${3:-}

fail() {
	echo "deb-test: FAIL: $*" >&2
	exit 1
}

# 설치: 의존성은 미러에서 받는다.
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends "$DEB"

VERSION=$(dpkg-query -W -f '${Version}' orbivisor)
echo "deb-test: orbivisor $VERSION"

# 바이너리가 패키지 버전을 보인다(ORBIVISOR_VERSION으로 빌드). 옛 이름(링크)으로 불러도 --version의 이름은
# clap의 name(새 이름)이다 — 사용법 줄만 argv[0]을 따른다.
[ "$(orbivisord --version)" = "orbivisord $VERSION" ] || fail "orbivisord --version: $(orbivisord --version)"
[ "$(orbivisorctl --version)" = "orbivisorctl $VERSION" ] || fail "orbivisorctl --version: $(orbivisorctl --version)"
[ "$(opld --version)" = "orbivisord $VERSION" ] || fail "opld --version: $(opld --version)"
[ "$(oplctl --version)" = "orbivisorctl $VERSION" ] || fail "oplctl --version: $(oplctl --version)"

# 경로와 권한
UNIT=/usr/lib/systemd/system/orbivisord.service
for path in /usr/bin/orbivisord /usr/bin/orbivisorctl; do
	[ "$(stat -c '%a %U' "$path")" = "755 root" ] || fail "$path: $(stat -c '%a %U' "$path")"
done
for path in "$UNIT" /usr/share/orbivisor/orbivisord.toml.example /usr/share/doc/orbivisor/copyright; do
	[ "$(stat -c '%a %U' "$path")" = "644 root" ] || fail "$path: $(stat -c '%a %U' "$path")"
done
# SBOM(계획 153): CI 패키지는 늘 싣는다. 판은 패키지 판이다.
for name in orbivisord orbivisorctl orbivisor-agent orbivisor-restore web; do
	path=/usr/share/orbivisor/sbom/$name.cdx.json
	[ "$(stat -c '%a %U' "$path")" = "644 root" ] || fail "$path: $(stat -c '%a %U' "$path" 2>&1)"
	grep -qF "\"name\":\"orbivisor:version\",\"value\":\"$VERSION\"" "$path" || fail "$path: 판이 $VERSION이 아니다"
done
# 옛 이름은 상대 심볼릭 링크
[ "$(readlink /usr/bin/opld)" = orbivisord ] || fail "/usr/bin/opld: $(readlink /usr/bin/opld)"
[ "$(readlink /usr/bin/oplctl)" = orbivisorctl ] || fail "/usr/bin/oplctl: $(readlink /usr/bin/oplctl)"
ALIAS=/usr/lib/systemd/system/opld.service
[ "$(readlink "$ALIAS")" = orbivisord.service ] || fail "$ALIAS: $(readlink "$ALIAS")"
[ ! -e /usr/share/orbivisor/opld.toml.example ] || fail "옛 이름 예시 설정이 있다"

# md5sums(dpkg --verify)
[ -s /var/lib/dpkg/info/orbivisor.md5sums ] || fail "md5sums 없음"
dpkg --verify orbivisor || fail "dpkg --verify orbivisor"

# 유닛 파일 검사
systemd-analyze verify "$UNIT" || fail "systemd-analyze verify $UNIT"
grep -qx 'ExecStart=/usr/bin/orbivisord' "$UNIT" || fail "ExecStart: $(grep ExecStart "$UNIT")"

# 설정이 없으면 유닛 조건이 거짓이다(설치가 설정을 만들지 않는다). 새 경로나 옛 경로 중 하나면 된다.
grep -qx 'ConditionPathExists=|/etc/orbivisor/orbivisord.toml' "$UNIT" || fail "ConditionPathExists(새) 없음"
grep -qx 'ConditionPathExists=|/etc/opl/opld.toml' "$UNIT" || fail "ConditionPathExists(옛) 없음"
[ ! -e /etc/orbivisor/orbivisord.toml ] || fail "/etc/orbivisor/orbivisord.toml이 있다"

# systemd가 돌지 않아도 postinst가 enable 링크(새 이름)를 만든다.
LINK=/etc/systemd/system/multi-user.target.wants/orbivisord.service
[ -L "$LINK" ] || fail "enable 링크 없음"
[ ! -e /etc/systemd/system/multi-user.target.wants/opld.service ] || fail "옛 이름 enable 링크가 있다"
[ "$(systemctl is-enabled orbivisord.service)" = enabled ] || fail "is-enabled orbivisord: $(systemctl is-enabled orbivisord.service 2>&1)"

# 전환 패키지: orbivisor 같은 버전에 의존하고 유지 스크립트가 없다. 지워도 orbivisor는 그대로다.
apt-get install -y --no-install-recommends "$TRANS_DEB"
[ "$(dpkg-query -W -f '${Version}' oplite)" = "$VERSION" ] || fail "oplite 버전: $(dpkg-query -W -f '${Version}' oplite)"
[ "$(dpkg-deb -f "$TRANS_DEB" Depends)" = "orbivisor (= $VERSION)" ] || fail "oplite Depends: $(dpkg-deb -f "$TRANS_DEB" Depends)"
for script in preinst postinst prerm postrm; do
	[ ! -e "/var/lib/dpkg/info/oplite.$script" ] || fail "전환 패키지에 $script가 있다"
done
dpkg --verify oplite || fail "dpkg --verify oplite"
apt-get remove -y oplite
[ "$(dpkg-query -W -f '${db:Status-Status}' oplite 2>/dev/null || true)" != installed ] || fail "oplite가 지워지지 않음"
[ "$(dpkg-query -W -f '${Status}' orbivisor)" = "install ok installed" ] || fail "oplite를 지우자 orbivisor가 바뀜"
[ -L "$LINK" ] || fail "oplite를 지운 뒤 enable 링크 없음"
[ -x /usr/bin/opld ] || fail "oplite를 지운 뒤 /usr/bin/opld 없음"

# 파일 복원 도우미 이미지(계획 69): orbivisor 같은 판에 의존, /usr/share/orbivisor/restore/x86_64의 커널·initrd·manifest,
# manifest의 이미지 판이 꾸러미 판. 지우면 파일이 사라지고 orbivisor는 그대로다.
if [ -n "$IMAGE_DEB" ]; then
	[ "$(dpkg-deb -f "$IMAGE_DEB" Depends)" = "orbivisor (= $VERSION)" ] || fail "image Depends: $(dpkg-deb -f "$IMAGE_DEB" Depends)"
	apt-get install -y --no-install-recommends "$IMAGE_DEB"
	[ "$(dpkg-query -W -f '${Version}' orbivisor-restore-image)" = "$VERSION" ] || fail "orbivisor-restore-image 버전"
	R=/usr/share/orbivisor/restore/x86_64
	for path in "$R/vmlinuz" "$R/initrd.img" "$R/proxy.img" "$R/manifest.json" /usr/share/doc/orbivisor-restore-image/copyright \
		/usr/share/doc/orbivisor-restore-image/debian.lock /usr/share/doc/orbivisor-restore-image/proxy.lock; do
		[ "$(stat -c '%a %U' "$path")" = "644 root" ] || fail "$path: $(stat -c '%a %U' "$path" 2>&1)"
	done
	grep -q "\"image_version\": \"orbivisor $VERSION lock-" "$R/manifest.json" || fail "manifest: $(cat "$R/manifest.json")"
	grep -q '"arch": "x86_64"' "$R/manifest.json" || fail "manifest arch: $(cat "$R/manifest.json")"
	# initrd는 zstd, 커널은 bzImage, 해시는 manifest와 같다
	[ "$(od -An -tx1 -N4 "$R/initrd.img" | tr -d ' ')" = 28b52ffd ] || fail "initrd.img is not zstd"
	[ "$(dd if="$R/vmlinuz" bs=1 skip=514 count=4 2>/dev/null)" = HdrS ] || fail "vmlinuz is not a bzImage"
	for f in vmlinuz initrd.img proxy.img; do
		grep -q "\"$f\": \"$(sha256sum "$R/$f" | cut -d' ' -f1)\"" "$R/manifest.json" || fail "$f hash is not in manifest.json"
	done
	dpkg --verify orbivisor-restore-image || fail "dpkg --verify orbivisor-restore-image"
	apt-get remove -y orbivisor-restore-image
	[ ! -e "$R/initrd.img" ] || fail "orbivisor-restore-image를 지운 뒤 initrd.img가 남음"
	[ "$(dpkg-query -W -f '${Status}' orbivisor)" = "install ok installed" ] || fail "이미지를 지우자 orbivisor가 바뀜"
fi

# purge: enable 링크와 데몬이 쓴 APT 소스 파일은 지우고, 데이터(/var/lib/orbivisor)와 설정(/etc/orbivisor)은 남긴다.
mkdir -p /var/lib/orbivisor /etc/orbivisor
echo keep >/var/lib/orbivisor/deb-test.marker
echo keep >/etc/orbivisor/deb-test.marker
SOURCES=/etc/apt/sources.list.d/oplite.sources
printf '# managed by opld; edits are overwritten\nTypes: deb\n' >"$SOURCES"
dpkg --purge orbivisor
[ ! -e "$SOURCES" ] || fail "purge 뒤 opld가 쓴 소스 파일이 남음"
if [ -e "$LINK" ] || [ -L "$LINK" ]; then fail "purge 뒤 enable 링크가 남음"; fi
[ -f /var/lib/orbivisor/deb-test.marker ] || fail "purge가 /var/lib/orbivisor를 지웠다"
[ -f /etc/orbivisor/deb-test.marker ] || fail "purge가 /etc/orbivisor를 지웠다"

echo "deb-test: 모두 통과"
