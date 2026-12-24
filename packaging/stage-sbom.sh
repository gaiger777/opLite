#!/bin/sh
# 패키지 트리에 SBOM(계획 153)을 싣는다: ORBIVISOR_SBOM_DIR(scripts/sbom.sh <dir> <version>의 결과)의 다섯 파일 →
# <stage>/usr/share/orbivisor/sbom/. build-deb.sh와 build-rpm.sh가 부른다.
# 쓰는 법: packaging/stage-sbom.sh <version> <stage>
# SBOM이 이 판, 이 저장소의 잠금 파일로 만든 것인지 본다 — 다르면 실제로 든 것과 다른 목록이 나간다. 정식 빌드
# (ORBIVISOR_LICENSE_KEYS)는 SBOM이 있어야 하고, 개발 패키지는 없으면 빼고 만든다.
# /usr/share/doc이 아닌 까닭: 문서를 빼고 까는 노드(dpkg path-exclude, dnf tsflags=nodocs)에도 남아야 한다.
set -eu
umask 022
VERSION=$1
STAGE=$2
ROOT=$(cd "$(dirname "$0")/.." && pwd)

die() {
	echo "stage-sbom: $1" >&2
	exit 1
}

DIR=${ORBIVISOR_SBOM_DIR:-}
if [ -z "$DIR" ]; then
	[ -z "${ORBIVISOR_LICENSE_KEYS:-}" ] || die "ORBIVISOR_SBOM_DIR is not set; a release package needs the SBOM (scripts/sbom.sh <dir> $VERSION)"
	exit 0
fi

sha256() {
	if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

mkdir -p "$STAGE/usr/share/orbivisor/sbom"
# 배포하는 프로그램만: 데몬, CLI, 게스트 에이전트(도구 ISO), 파일 복원 도우미(복원 이미지), 웹 UI. 나머지 크레이트는 이 안에 든다.
for name in orbivisord orbivisorctl orbivisor-agent orbivisor-restore web; do
	f=$DIR/$name.cdx.json
	lock=Cargo.lock
	[ "$name" != web ] || lock=web/pnpm-lock.yaml
	[ -f "$f" ] || die "$DIR has no $name.cdx.json (scripts/sbom.sh <dir> $VERSION)"
	grep -qF -- "\"name\":\"orbivisor:version\",\"value\":\"$VERSION\"" "$f" || die "$f was not made for $VERSION"
	grep -qF "\"name\":\"orbivisor:lock-sha256\",\"value\":\"$(sha256 "$ROOT/$lock")\"" "$f" || die "$f was not made from this $lock"
	install -m 0644 "$f" "$STAGE/usr/share/orbivisor/sbom/"
done
