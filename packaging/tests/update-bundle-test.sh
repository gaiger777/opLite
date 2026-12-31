#!/bin/bash
# scripts/update-bundle.sh가 만드는 묶음(항목 차례·꼴·서명·해시)과 거절하는 것, packaging/rpm의 유지 스크립트(가짜 systemctl)와
# build-rpm.sh의 확인(가짜 rpmbuild)을 본다. bash, openssl 3, python3만 있으면 되고 macOS에서도 돈다.
# 쓰는 법: bash packaging/tests/update-bundle-test.sh
set -eu
unset ORBIVISOR_LICENSE_KEYS ORBIVISOR_RPM_KEYS_DIR ORBIVISOR_DEV_LICENSE ORBIVISOR_TOOLS_KEY NOTES
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAILED=0
ok() { echo "ok   $1"; }
fail() {
	echo "FAIL $1"
	FAILED=1
}

openssl genpkey -algorithm ed25519 -out "$WORK/key.pem" 2>/dev/null
openssl pkey -in "$WORK/key.pem" -pubout -out "$WORK/pub.pem"
export ORBIVISOR_TOOLS_KEY="$WORK/key.pem"
RPM=orbivisor-0.2.0-1.el10.aarch64.rpm
DEB=orbivisor_0.2.0_amd64.deb
printf 'rpm bytes' >"$WORK/$RPM"
head -c 3000 /dev/zero >"$WORK/$DEB"

NOTES='고친 것 "하나"' bash "$ROOT/scripts/update-bundle.sh" 0.2.0 "$WORK/out" "$WORK/$RPM" "$WORK/$DEB" >"$WORK/stdout"
B="$WORK/out/orbivisor-0.2.0.orbu"
if [ "$(cat "$WORK/stdout")" = "$B" ] && [ "$(tar tf "$B" | tr '\n' ' ')" = "manifest.json manifest.sig $RPM $DEB " ]; then
	ok "항목 차례: 목록, 서명, 준 차례의 패키지"
else
	fail "항목: $(tar tf "$B")"
fi
mkdir "$WORK/x"
tar xf "$B" -C "$WORK/x"
{
	printf 'orbivisor-update-bundle-v1\n'
	cat "$WORK/x/manifest.json"
} >"$WORK/message"
if openssl pkeyutl -verify -rawin -pubin -inkey "$WORK/pub.pem" -in "$WORK/message" -sigfile "$WORK/x/manifest.sig" >/dev/null 2>&1; then
	ok "서명이 앞 글과 목록에 맞는다"
else
	fail "서명이 맞지 않는다"
fi
if python3 -I - "$WORK/x" "$RPM" "$DEB" <<'PY'; then
import hashlib, json, os, sys
d, rpm, deb = sys.argv[1:]
m = json.load(open(os.path.join(d, "manifest.json"), encoding="utf-8"))
assert (m["format"], m["version"], m["notes"]) == (1, "0.2.0", '고친 것 "하나"'), m
want = [(rpm, "rpm", "aarch64", ["rhel:10"]), (deb, "deb", "x86_64", ["debian:13", "ubuntu:24"])]
assert [(p["file"], p["kind"], p["arch"], p["os"]) for p in m["packages"]] == want, m
for p in m["packages"]:
    data = open(os.path.join(d, p["file"]), "rb").read()
    assert (p["size"], p["sha256"]) == (len(data), hashlib.sha256(data).hexdigest()), p
PY
	ok "목록: 판·바뀐 점·종류·아키텍처·OS·크기·해시"
else
	fail "목록이 다르다"
fi

if bash "$ROOT/scripts/update-bundle.sh" 0.1.60 "$WORK/notes" "$WORK/$RPM" >/dev/null &&
	tar xOf "$WORK/notes/orbivisor-0.1.60.orbu" manifest.json | python3 -I -c '
import json, re, sys
heads = re.findall(r"^# Orbivisor (\S+) — [0-9-]+$", json.load(sys.stdin)["notes"], re.M)
assert heads[:3] == ["0.1.60", "0.1.59", "0.1.58"] and len(heads) <= 10, heads'; then
	ok "릴리스 노트: 그 판과 앞 판들, 새 판부터"
else
	fail "릴리스 노트가 다르다"
fi

# refuses <이름> <판> <파일…>: 0이 아닌 코드로 끝나고 묶음을 남기지 않는다.
refuses() {
	what=$1
	shift
	version=$1
	shift
	if bash "$ROOT/scripts/update-bundle.sh" "$version" "$WORK/bad" "$@" >/dev/null 2>&1; then
		fail "$what: 거절하지 않았다"
	elif [ -n "$(ls "$WORK/bad" 2>/dev/null)" ]; then
		fail "$what: 파일이 남았다"
	else
		ok "$what: 거절"
	fi
}
refuses "릴리스 노트가 없는 판" 0.2.0 "$WORK/$RPM"
export NOTES=x
cp "$WORK/$RPM" "$WORK/orbivisor.rpm"
refuses "OS를 알 수 없는 이름" 0.2.0 "$WORK/orbivisor.rpm"
refuses "같은 파일 두 번" 0.2.0 "$WORK/$RPM" "$WORK/$RPM"
refuses "없는 파일" 0.2.0 "$WORK/none-1.el10.x86_64.rpm"
refuses "경로가 든 판" ../0.2.0 "$WORK/$RPM"
ORBIVISOR_TOOLS_KEY='' refuses "키 없음" 0.2.0 "$WORK/$RPM"

# --- RPM 유지 스크립트: 가짜 systemctl·getent·semodule. is-enabled의 답은 $WORK/enabled가 있는지다.
mkdir -p "$WORK/fakebin" "$WORK/systemd"
for tool in useradd semodule; do
	printf '#!/bin/sh\necho "%s $*" >>"%s/calls"\n' "$tool" "$WORK" >"$WORK/fakebin/$tool"
done
printf '#!/bin/sh\nexit 2\n' >"$WORK/fakebin/getent"
printf '#!/bin/sh\nexit 0\n' >"$WORK/fakebin/selinuxenabled"
cat >"$WORK/fakebin/systemctl" <<SH
#!/bin/sh
case \$1 in is-enabled) [ -f "$WORK/enabled" ]; exit ;; esac
echo "systemctl \$*" >>"$WORK/calls"
SH
chmod 0755 "$WORK"/fakebin/*
: >"$WORK/orbivisor.cil"
# script <이름> <$1>: 부른 명령을 한 줄에 하나씩
script() {
	: >"$WORK/calls"
	PATH="$WORK/fakebin:$PATH" ORBIVISOR_SYSTEMD_DIR="$WORK/systemd" ORBIVISOR_SUBID_DIR="$WORK" ORBIVISOR_SELINUX_CIL="$WORK/orbivisor.cil" \
		sh "$ROOT/packaging/rpm/$1" "$2"
	cut -d' ' -f1-3 "$WORK/calls" | tr '\n' ';'
}
is() {
	if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: $2"; fi
}
is "처음 설치: 사용자·SELinux 모듈, 데몬은 켜지 않음" "$(script post 1)" \
	"useradd --system --user-group;useradd --system --user-group;semodule -i $WORK/orbivisor.cil;systemctl daemon-reload;"
: >"$WORK/enabled"
is "켜져 있으면 다시 시작" "$(script post 2)" \
	"useradd --system --user-group;useradd --system --user-group;semodule -i $WORK/orbivisor.cil;systemctl daemon-reload;systemctl restart orbivisord.service;"
is "공유 폴더 사용자의 번호는 한 번만" "$(cat "$WORK/subuid" "$WORK/subgid")" "orbivisor-share:2000000000:65536
orbivisor-share:2000000000:65536"
is "업그레이드의 preun은 아무것도 하지 않는다" "$(script preun 1)" ""
is "지울 때 멈춘다" "$(script preun 0)" "systemctl disable --now;"

# --- build-rpm.sh의 확인
mkdir "$WORK/bin"
for b in orbivisord orbivisorctl; do
	printf '#!/bin/sh\necho "%s 0.2.0"\n' "$b" >"$WORK/bin/$b"
	chmod 0755 "$WORK/bin/$b"
done
# shellcheck disable=SC2016 # 가짜 rpmbuild 안에서 풀린다
printf '#!/bin/sh\nfor a; do case $a in "_rpmdir "*) d=${a#_rpmdir };; "stage "*) s=${a#stage };; esac; done\nmkdir -p "$d/aarch64"; (cd "$s" && find . ! -type d | sort) >"$d/aarch64/%s"\n' "$RPM" >"$WORK/fakebin/rpmbuild"
chmod 0755 "$WORK/fakebin/rpmbuild"
# 가짜 rpmkeys: 본문이 broken인 키는 읽지 못한다.
# shellcheck disable=SC2016 # 가짜 rpmkeys 안에서 풀린다
printf '#!/bin/sh\nfor a; do f=$a; done\n! grep -q "^broken" "$f"\n' >"$WORK/fakebin/rpmkeys"
chmod 0755 "$WORK/fakebin/rpmkeys"
build() {
	PATH="$WORK/fakebin:$PATH" ORBIVISOR_BIN_DIR="$WORK/bin" sh "$ROOT/packaging/rpm/build-rpm.sh" "$1" "$WORK/rpms" 2>"$WORK/stderr"
}
if build 0.2.0 >/dev/null; then fail "구독 키 없이 만들었다"; else ok "구독 키가 없으면 거절"; fi
export ORBIVISOR_DEV_LICENSE=1
if build 0.3.0 >/dev/null; then fail "다른 판의 바이너리로 만들었다"; else ok "바이너리의 판이 다르면 거절"; fi
if build 0.2.0-rc1 >/dev/null; then fail "'-'가 든 판을 받았다"; else ok "RPM이 받지 않는 판은 거절"; fi
if [ "$(build 0.2.0)" = "$WORK/rpms/$RPM" ] && [ "$(tr '\n' ' ' <"$WORK/rpms/$RPM")" = "./usr/bin/oplctl ./usr/bin/opld ./usr/bin/orbivisorctl ./usr/bin/orbivisord ./usr/lib/sysctl.d/60-orbivisor.conf ./usr/lib/systemd/system/ceph-volume@.service.d/orbivisor.conf ./usr/lib/systemd/system/opld.service ./usr/lib/systemd/system/orbivisord.service ./usr/share/doc/orbivisor/copyright ./usr/share/orbivisor/ceph-volume/sitecustomize.py ./usr/share/orbivisor/orbivisord.toml.example ./usr/share/orbivisor/selinux/orbivisor.cil " ]; then
	ok "RPM의 파일 자리"
else
	fail "RPM: $(cat "$WORK/stderr" "$WORK/rpms/$RPM" 2>&1)"
fi
# SBOM(계획 153): 확인은 deb와 같은 packaging/stage-sbom.sh(build-deb-test.sh가 자세히 본다)
mkdir "$WORK/sbom"
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
for f in orbivisord orbivisorctl orbivisor-agent orbivisor-restore web; do
	lock=Cargo.lock
	[ "$f" != web ] || lock=web/pnpm-lock.yaml
	printf '{"name":"orbivisor:version","value":"0.2.0"},{"name":"orbivisor:lock-sha256","value":"%s"}\n' "$(sha "$ROOT/$lock")" >"$WORK/sbom/$f.cdx.json"
done
export ORBIVISOR_SBOM_DIR="$WORK/sbom"
if build 0.2.0 >/dev/null && [ "$(grep -c '^./usr/share/orbivisor/sbom/.*\.cdx\.json$' "$WORK/rpms/$RPM")" = 5 ]; then
	ok "RPM에 SBOM 다섯 파일"
else
	fail "RPM SBOM: $(cat "$WORK/stderr")"
fi
# 서명 공개 키(계획 169)
mkdir "$WORK/keys"
printf -- '-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nx\n-----END PGP PUBLIC KEY BLOCK-----\n' >"$WORK/keys/RPM-GPG-KEY-orbivisor"
if ORBIVISOR_RPM_KEYS_DIR="$WORK/keys" build 0.2.0 >/dev/null; then fail "IMA 인증서 없이 만들었다"; else ok "서명 공개 키가 하나라도 빠지면 거절"; fi
openssl req -new -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$WORK/ima.pem" -subj /CN=test -days 30 \
	-outform DER -out "$WORK/keys/ima-orbivisor.der" 2>/dev/null
if ORBIVISOR_RPM_KEYS_DIR="$WORK/keys" build 0.2.0 >/dev/null && [ "$(grep '/keys/' "$WORK/rpms/$RPM" | LC_ALL=C sort | tr '\n' ' ')" = "./usr/share/orbivisor/keys/RPM-GPG-KEY-orbivisor ./usr/share/orbivisor/keys/ima-orbivisor.der " ]; then
	ok "RPM에 서명 공개 키 둘"
else
	fail "RPM 서명 키: $(cat "$WORK/stderr")"
fi
cp "$WORK/keys/RPM-GPG-KEY-orbivisor" "$WORK/good.asc"
sed 's/^x$/broken/' "$WORK/good.asc" >"$WORK/keys/RPM-GPG-KEY-orbivisor"
if ORBIVISOR_RPM_KEYS_DIR="$WORK/keys" build 0.2.0 >/dev/null; then
	fail "rpm이 못 읽는 공개 키를 실었다"
elif grep -q 'rpm cannot import' "$WORK/stderr"; then
	ok "rpm이 못 읽는 공개 키는 거절"
else
	fail "못 읽는 공개 키: $(cat "$WORK/stderr")"
fi
cp "$WORK/good.asc" "$WORK/keys/RPM-GPG-KEY-orbivisor"
echo '# release-key' >>"$WORK/bin/orbivisord"
if ORBIVISOR_LICENSE_KEYS=release-key build 0.2.0 >/dev/null; then
	fail "서명 공개 키 없이 정식 RPM을 만들었다"
elif grep -q 'ORBIVISOR_RPM_KEYS_DIR is not set' "$WORK/stderr"; then
	ok "정식 RPM은 서명 공개 키가 있어야 한다"
else
	fail "정식 RPM의 서명 키: $(cat "$WORK/stderr")"
fi
# 파일 복원 도우미 이미지: 이 판과 이 머신의 것만 싣는다.
mkdir "$WORK/image"
ARCH=$(uname -m) KERNEL=vmlinuz
case $ARCH in arm64 | aarch64) ARCH=aarch64 KERNEL=Image ;; esac
image() { printf '{\n  "arch": "%s",\n  "image_version": "orbivisor %s lock-x"\n}\n' "$1" "$2" >"$WORK/image/manifest.json"; }
image "$ARCH" 0.2.0
touch "$WORK/image/$KERNEL" "$WORK/image/initrd.img"
export ORBIVISOR_RESTORE_IMAGE_DIR="$WORK/image"
if build 0.2.0 >/dev/null; then fail "빠진 이미지를 실었다"; else ok "이미지 파일이 빠지면 거절"; fi
touch "$WORK/image/proxy.img"
if build 0.2.0 >/dev/null && [ "$(grep -c "^./usr/share/orbivisor/restore/$ARCH/" "$WORK/rpms/$RPM")" = 4 ] && grep -q '/doc/orbivisor/restore-image/debian.lock' "$WORK/rpms/$RPM"; then
	ok "RPM에 도우미 이미지"
else
	fail "RPM 이미지: $(cat "$WORK/stderr" "$WORK/rpms/$RPM")"
fi
image "$ARCH" 0.1.9
if build 0.2.0 >/dev/null; then fail "다른 판의 이미지를 실었다"; else ok "이미지의 판이 다르면 거절"; fi
image riscv64 0.2.0
if build 0.2.0 >/dev/null; then fail "다른 아키텍처의 이미지를 실었다"; else ok "이미지의 아키텍처가 다르면 거절"; fi
unset ORBIVISOR_RESTORE_IMAGE_DIR
if ORBIVISOR_LICENSE_KEYS=release-key ORBIVISOR_RPM_KEYS_DIR="$WORK/keys" build 0.2.0 >/dev/null; then
	fail "이미지 없이 정식 RPM을 만들었다"
elif grep -q 'ORBIVISOR_RESTORE_IMAGE_DIR is not set' "$WORK/stderr"; then
	ok "정식 RPM은 도우미 이미지가 있어야 한다"
else
	fail "정식 RPM의 이미지: $(cat "$WORK/stderr")"
fi
cp "$WORK/ima.pem" "$WORK/keys/ima-orbivisor.der"
if ORBIVISOR_RPM_KEYS_DIR="$WORK/keys" build 0.2.0 >/dev/null; then fail "비밀 키를 실었다"; else ok "비밀 키가 섞이면 거절"; fi
rm "$WORK/sbom/web.cdx.json"
if build 0.2.0 >/dev/null; then fail "SBOM이 빠졌는데 만들었다"; else ok "SBOM 파일이 빠지면 거절"; fi
unset ORBIVISOR_SBOM_DIR
if ORBIVISOR_LICENSE_KEYS=release-key build 0.2.0 >/dev/null; then
	fail "SBOM 없이 정식 RPM을 만들었다"
elif grep -q 'ORBIVISOR_SBOM_DIR is not set' "$WORK/stderr"; then
	ok "정식 RPM은 SBOM이 있어야 한다"
else
	fail "정식 RPM: $(cat "$WORK/stderr")"
fi

[ "$FAILED" -eq 0 ] && echo "update-bundle-test: 모두 통과"
exit "$FAILED"
