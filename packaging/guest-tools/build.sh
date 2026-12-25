#!/bin/bash
# 게스트 도구 ISO(계획 96 설계 §4.1)를 만든다: orbivisor-guest-tools-<판>.iso, 볼륨 이름표 OBVTOOLS.
#
# 쓰는 법: packaging/guest-tools/build.sh --out <dir> [--version <판>] [--agents <dir>] [--allow-missing]
#   --agents: 에이전트 바이너리 디렉터리 — orbivisor-agent.x86_64, orbivisor-agent.aarch64(정적 musl),
#             orbivisor-agent.amd64(FreeBSD), orbivisor-agent-x64.msi, orbivisor-agent-arm64.msi(Windows)
#   --allow-missing: 없는 바이너리는 빼고 만든다(개발·시험 — 설치 스크립트가 체크섬 줄이 없어 그 길은 실패한다).
#   서명: $ORBIVISOR_TOOLS_KEY(Ed25519 PEM 비밀 키 경로)가 있으면 SHA256SUMS.sig(openssl pkeyutl -rawin)를 만든다.
# 재현: 파일 시각을 SOURCE_DATE_EPOCH(없으면 마지막 커밋 시각)로, xorriso도 그 시각·정렬로 쓴다 — 같은 입력이면 같은 바이트.
# 필요한 것: bash, xorriso, sha256sum 또는 shasum.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out='' version='' agents='' allow_missing=0
while [ $# -gt 0 ]; do
	case "$1" in
	--out) out=$2; shift 2 ;;
	--version) version=$2; shift 2 ;;
	--agents) agents=$2; shift 2 ;;
	--allow-missing) allow_missing=1; shift ;;
	*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done
[ -n "$out" ] || { echo "--out is required" >&2; exit 2; }
[ -n "$version" ] || version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)
epoch=${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct 2>/dev/null || echo 0)}
commit=$(git -C "$root" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)

sha() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

stage=$(mktemp -d)
trap 'rm -rf "${stage:?}"' EXIT
mkdir -p "$stage/linux" "$stage/freebsd" "$stage/windows"
cp "$here"/linux/{install.sh,bootstrap.sh,orbivisor-agent.service,orbivisor-agent.openrc,orbivisor-agent.sysv,policy.toml} "$stage/linux/"
mkdir -p "$stage/linux/hooks" && cp "$here"/linux/hooks/{postgresql,mysql,oracle} "$stage/linux/hooks/"
cp "$here"/freebsd/{install.sh,orbivisor_agent.rc} "$stage/freebsd/"
cp "$here"/windows/install.ps1 "$stage/windows/"
cp "$here"/README.txt "$stage/"
for pair in linux/orbivisor-agent.x86_64 linux/orbivisor-agent.aarch64 freebsd/orbivisor-agent.amd64 \
	windows/orbivisor-agent-x64.msi windows/orbivisor-agent-arm64.msi; do
	name=${pair#*/}
	if [ -n "$agents" ] && [ -f "$agents/$name" ]; then
		cp "$agents/$name" "$stage/$pair"
	elif [ $allow_missing = 1 ]; then
		echo "build.sh: leaving out $pair" >&2
	else
		echo "build.sh: missing $name in --agents (or pass --allow-missing)" >&2
		exit 1
	fi
done
printf '%s\n%s\n' "$version" "$commit" >"$stage/VERSION"
sums=$(mktemp)
(cd "$stage" && find . -type f -print | sed 's|^\./||' | LC_ALL=C sort | while read -r f; do sha "$f"; done) >"$sums"
mv "$sums" "$stage/SHA256SUMS"
if [ -n "${ORBIVISOR_TOOLS_KEY:-}" ]; then
	openssl pkeyutl -sign -rawin -inkey "$ORBIVISOR_TOOLS_KEY" -in "$stage/SHA256SUMS" -out "$stage/SHA256SUMS.sig"
fi
find "$stage" -exec touch -h -d "@$epoch" {} + 2>/dev/null || find "$stage" -exec touch -h -t "$(date -u -r "$epoch" +%Y%m%d%H%M.%S)" {} +
chmod -R u=rwX,go=rX "$stage"
for f in linux/install.sh linux/bootstrap.sh linux/orbivisor-agent.openrc linux/orbivisor-agent.sysv \
	linux/hooks/postgresql linux/hooks/mysql linux/hooks/oracle freebsd/install.sh freebsd/orbivisor_agent.rc; do
	chmod 0755 "$stage/$f"
done

mkdir -p "$out"
iso="$out/orbivisor-guest-tools-$version.iso"
stamp=$(date -u -d "@$epoch" +%Y%m%d%H%M%S00 2>/dev/null || date -u -r "$epoch" +%Y%m%d%H%M%S00)
if ! SOURCE_DATE_EPOCH=$epoch xorriso -as mkisofs -V OBVTOOLS -J -joliet-long -R --modification-date="$stamp" \
	-o "$iso.tmp" "$stage" >"$stage.log" 2>&1; then
	cat "$stage.log" >&2
	rm -f "$stage.log"
	exit 1
fi
rm -f "$stage.log"
mv "$iso.tmp" "$iso"
(cd "$out" && sha "$(basename "$iso")" >"$(basename "$iso").sha256")
echo "$iso"
