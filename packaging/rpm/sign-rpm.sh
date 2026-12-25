#!/bin/sh
# RPM과 그 안의 파일마다 서명한다(계획 169): RPM은 GPG, 파일은 IMA 서명(rpm DB의 FILESIGNATURES에 남는다). 파일을 제자리에서 바꾼다.
# 빌드(build-rpm.sh)와 나눈 까닭: 비밀 키를 컴파일하는 기계에 두지 않는다. 묶음(scripts/update-bundle.sh)은 서명한 뒤에 만든다.
# 쓰는 법: packaging/rpm/sign-rpm.sh <rpm>…
#   ORBIVISOR_RPM_GPG_KEY_ID: GPG 서명 키(GPG 홈은 부르는 쪽 — GNUPGHOME)
#   ORBIVISOR_IMA_KEY: IMA 서명 키(암호 없는 ECDSA P-256 PEM)
# RPM이 실은 공개 키와 서명 키가 맞지 않으면 거절한다(그 판을 깐 노드가 다음 판을 거절하게 되므로).
# 필요한 것: rpm-sign, gnupg2, openssl, tar.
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
	# 꾸러미가 실은 키: 다음 판을 확인할 키라 이 판의 서명에도 맞아야 한다(바꾸는 중에는 옛 키와 새 키를 함께 싣는다).
	rm -rf "$WORK/files" "$WORK/shipped"
	mkdir "$WORK/files" "$WORK/shipped"
	rpm2archive -n - <"$signed" | tar -x -C "$WORK/files"
	keys=$WORK/files/usr/share/orbivisor/keys
	if [ -d "$keys" ]; then
		rpmkeys --dbpath "$WORK/shipped" --import "$keys/RPM-GPG-KEY-orbivisor" || die "rpm cannot import the package key in $rpm"
		rpmkeys --dbpath "$WORK/shipped" --define '_pkgverify_level all' -K "$signed" >&2 || die "$rpm does not carry the key that signed it"
		[ "$(openssl x509 -inform DER -in "$keys/ima-orbivisor.der" -noout -pubkey)" = "$(openssl pkey -in "$IMA" -passin pass: -pubout)" ] ||
			die "the IMA certificate in $rpm does not match $IMA"
	else
		echo "sign-rpm: warning: $rpm carries no public keys; nodes that install it do not check the next package" >&2
	fi
	cp "$signed" "$rpm.part"
	mv "$rpm.part" "$rpm"
	echo "$rpm"
done
