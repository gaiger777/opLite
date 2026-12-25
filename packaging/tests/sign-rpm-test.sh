#!/bin/bash
# packaging/rpm/sign-rpm.sh를 실제 rpmsign으로 본다: 서명, 파일마다 IMA 서명, 노드가 하는 확인(rpmkeys)이 거절하는 것.
# el10에서 rpm-build·rpm-sign·ima-evm-utils·gnupg2·openssl이 있어야 한다. rpmsign이 없으면 건너뛴다.
#   docker run --rm -v "$PWD:/src:ro" rockylinux/rockylinux:10 sh -c 'dnf -y -q install rpm-build rpm-sign ima-evm-utils gnupg2 openssl && bash /src/packaging/tests/sign-rpm-test.sh'
set -eu
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
command -v rpmsign >/dev/null || {
	echo "skip: no rpmsign"
	exit 0
}
WORK="$(mktemp -d)"
trap 'gpgconf --kill all; rm -rf "$WORK"' EXIT
export GNUPGHOME="$WORK/gpg"
mkdir -m 700 "$GNUPGHOME"
FAILED=0
ok() { echo "ok   $1"; }
fail() {
	echo "FAIL $1"
	FAILED=1
}

for who in one two; do
	gpg --batch --quiet --passphrase '' --quick-gen-key "$who@test.invalid" rsa3072 sign never 2>/dev/null
	gpg --armor --export "$who@test.invalid" >"$WORK/$who.asc"
done
openssl req -new -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$WORK/ima.pem" -subj /CN=test -days 30 \
	-addext keyUsage=critical,digitalSignature -outform DER -out "$WORK/ima.der" 2>/dev/null
cat >"$WORK/t.spec" <<'SPEC'
Name: signtest
Version: 1
Release: 1
Summary: test
License: none
BuildArch: noarch
%description
test
%install
mkdir -p %{buildroot}/usr/share/signtest
echo hello >%{buildroot}/usr/share/signtest/a
echo world >%{buildroot}/usr/share/signtest/b
ln -s a %{buildroot}/usr/share/signtest/link
%files
/usr/share/signtest
SPEC
rpmbuild -bb --quiet --define "_topdir $WORK/rpm" "$WORK/t.spec" 2>/dev/null
cp "$WORK"/rpm/RPMS/noarch/*.rpm "$WORK/plain.rpm"
# carry <이름> <GPG 공개 키> <IMA 인증서>: 공개 키를 실은 꾸러미
carry() {
	sed -e "s|^echo hello.*|&\nmkdir -p %{buildroot}/usr/share/orbivisor/keys; cp $2 %{buildroot}/usr/share/orbivisor/keys/RPM-GPG-KEY-orbivisor; cp $3 %{buildroot}/usr/share/orbivisor/keys/ima-orbivisor.der|" \
		-e 's|^/usr/share/signtest$|&\n/usr/share/orbivisor|' "$WORK/t.spec" >"$WORK/$1.spec"
	rpmbuild -bb --quiet --define "_topdir $WORK/$1" "$WORK/$1.spec" 2>/dev/null
	cp "$WORK/$1"/RPMS/noarch/*.rpm "$WORK/$1.rpm"
}

# sign <이름> <GPG 키>: plain.rpm의 사본에 서명한다.
sign() {
	cp "$WORK/plain.rpm" "$WORK/$1.rpm"
	ORBIVISOR_RPM_GPG_KEY_ID=$2 ORBIVISOR_IMA_KEY=${IMA:-$WORK/ima.pem} bash "$ROOT/packaging/rpm/sign-rpm.sh" "$WORK/$1.rpm"
}
# checks <키 파일> <rpm>: 노드가 하는 것(orbivisor-api update_bundles.rs)과 같은 확인
checks() {
	rm -rf "$WORK/db"
	mkdir "$WORK/db"
	rpmkeys --dbpath "$WORK/db" --import "$1"
	rpmkeys --dbpath "$WORK/db" --define '_pkgverify_level all' -K "$2" >/dev/null 2>&1
}
accepts() { if checks "$2" "$3"; then ok "$1"; else fail "$1: 거절했다"; fi; }
refuses() { if checks "$2" "$3"; then fail "$1: 받았다"; else ok "$1: 거절"; fi; }

if [ "$(sign first one@test.invalid 2>/dev/null)" = "$WORK/first.rpm" ]; then ok "서명"; else fail "서명"; fi
sign other two@test.invalid >/dev/null 2>&1
accepts "맞는 키" "$WORK/one.asc" "$WORK/first.rpm"
refuses "서명 없음" "$WORK/one.asc" "$WORK/plain.rpm"
refuses "다른 키" "$WORK/one.asc" "$WORK/other.rpm"
cat "$WORK/one.asc" "$WORK/two.asc" >"$WORK/both.asc"
accepts "키 바꾸는 중: 옛 키로 서명" "$WORK/both.asc" "$WORK/first.rpm"
accepts "키 바꾸는 중: 새 키로 서명" "$WORK/both.asc" "$WORK/other.rpm"
cp "$WORK/first.rpm" "$WORK/bad.rpm"
printf X | dd of="$WORK/bad.rpm" bs=1 seek=$(($(stat -c %s "$WORK/bad.rpm") - 9)) conv=notrunc 2>/dev/null
refuses "바뀐 내용" "$WORK/one.asc" "$WORK/bad.rpm"

# 파일 서명은 우리 인증서로 맞고, 바뀐 파일에는 맞지 않는다.
printf 'hello\n' >"$WORK/a"
hex=$(rpm -qp --qf '[%{FILENAMES} %{FILESIGNATURES}\n]' "$WORK/first.rpm" 2>/dev/null | awk '$1 == "/usr/share/signtest/a" { print $2 }')
printf %b "$(printf %s "$hex" | sed 's/../\\x&/g')" >"$WORK/a.sig"
if evmctl ima_verify --sigfile --key "$WORK/ima.der" "$WORK/a" >/dev/null 2>&1; then ok "파일 서명"; else fail "파일 서명이 맞지 않는다"; fi
echo more >>"$WORK/a"
if evmctl ima_verify --sigfile --key "$WORK/ima.der" "$WORK/a" >/dev/null 2>&1; then fail "바뀐 파일을 받았다"; else ok "바뀐 파일: 거절"; fi

# 실패하면 파일을 바꾸지 않는다.
unchanged() {
	if sign keep "$2" >/dev/null 2>&1; then fail "$1: 거절하지 않았다"; elif cmp -s "$WORK/plain.rpm" "$WORK/keep.rpm"; then ok "$1: 거절, 파일 그대로"; else fail "$1: 파일이 바뀌었다"; fi
}
unchanged "없는 GPG 키" none@test.invalid
unchanged "GPG 키를 주지 않음" ""
openssl genpkey -algorithm ed25519 -out "$WORK/ed.pem"
IMA=$WORK/ed.pem unchanged "P-256이 아닌 IMA 키" one@test.invalid

# 꾸러미가 실은 공개 키가 서명 키와 맞는지
signs() { ORBIVISOR_RPM_GPG_KEY_ID=one@test.invalid ORBIVISOR_IMA_KEY=$WORK/ima.pem bash "$ROOT/packaging/rpm/sign-rpm.sh" "$1" >/dev/null 2>"$WORK/err"; }
mismatch() {
	carry "$2" "$3" "$4"
	if signs "$WORK/$2.rpm"; then fail "$1: 거절하지 않았다"; elif grep -q "$5" "$WORK/err"; then ok "$1: 거절"; else fail "$1: $(cat "$WORK/err")"; fi
}
openssl req -new -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$WORK/ima2.pem" -subj /CN=test2 -days 30 -outform DER -out "$WORK/ima2.der" 2>/dev/null
mismatch "실은 GPG 키가 다름" wronggpg "$WORK/two.asc" "$WORK/ima.der" "does not carry the key"
mismatch "실은 IMA 인증서가 다름" wrongima "$WORK/one.asc" "$WORK/ima2.der" "does not match"
carry both "$WORK/both.asc" "$WORK/ima.der"
if signs "$WORK/both.rpm" && ! grep -q warning "$WORK/err"; then ok "옛 키와 새 키를 함께 실음"; else fail "옛 키와 새 키: $(cat "$WORK/err")"; fi
cp "$WORK/plain.rpm" "$WORK/nokeys.rpm"
if signs "$WORK/nokeys.rpm" && grep -q "carries no public keys" "$WORK/err"; then ok "키를 싣지 않음: 경고"; else fail "키를 싣지 않음: $(cat "$WORK/err")"; fi
exit $FAILED
