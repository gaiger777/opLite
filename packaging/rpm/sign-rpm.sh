#!/bin/sh
# RPM과 그 안의 파일마다 서명한다(계획 169): RPM은 GPG, 파일은 IMA 서명(rpm DB의 FILESIGNATURES에 남는다). 파일을 제자리에서 바꾼다.
# 빌드(build-rpm.sh)와 나눈 까닭: 비밀 키를 컴파일하는 기계에 두지 않는다. 묶음(scripts/update-bundle.sh)은 서명한 뒤에 만든다.
# 쓰는 법: packaging/rpm/sign-rpm.sh <rpm>…
#   ORBIVISOR_RPM_GPG_KEY_ID: GPG 서명 키(GPG 홈은 부르는 쪽 — GNUPGHOME)
#   ORBIVISOR_IMA_KEY: IMA 서명 키(암호 없는 ECDSA P-256 PEM)
# 필요한 것: rpm-sign, gnupg2, openssl.
set -eu
umask 022

die() {
	echo "sign-rpm: $1" >&2
	exit 1
}

if [ $# -lt 1 ]; then
	echo "usage: $0 <rpm>..." >&2
	exit 2
fi
KEY=${ORBIVISOR_RPM_GPG_KEY_ID:-}
IMA=${ORBIVISOR_IMA_KEY:-}
[ -n "$KEY" ] || die "ORBIVISOR_RPM_GPG_KEY_ID is not set"
[ -n "$IMA" ] || die "ORBIVISOR_IMA_KEY is not set"
openssl pkey -in "$IMA" -passin pass: -noout -text 2>/dev/null | grep -q 'prime256v1' || die "$IMA is not an ECDSA P-256 private key without a passphrase"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
# 이 키만 든 rpm DB로 확인한다(이 기계의 다른 키로 맞는 일이 없게).
gpg --batch --armor --export "$KEY" >"$WORK/key.asc"
[ -s "$WORK/key.asc" ] || die "gpg has no key $KEY"
mkdir "$WORK/db"
rpmkeys --dbpath "$WORK/db" --import "$WORK/key.asc"

for rpm; do
	[ -f "$rpm" ] || die "$rpm is missing"
	signed=$WORK/$(basename "$rpm")
	cp "$rpm" "$signed"
	rpmsign --addsign --signfiles --fskpath="$IMA" --define "_gpg_name $KEY" "$signed" >"$WORK/log" 2>&1 || {
		cat "$WORK/log" >&2
		die "cannot sign $rpm"
	}
	rpmkeys --dbpath "$WORK/db" --define '_pkgverify_level all' -K "$signed" >&2 || die "the signature of $rpm does not verify"
	bare=$(rpm --dbpath "$WORK/db" -qp --qf '[%{FILEMODES:perms} %{FILENAMES} %{FILESIGNATURES}\n]' "$signed" | awk '/^-/ && NF < 3 { print $2 }')
	[ -z "$bare" ] || die "$rpm has files without a signature: $bare"
	cp "$signed" "$rpm.part"
	mv "$rpm.part" "$rpm"
	echo "$rpm"
done
