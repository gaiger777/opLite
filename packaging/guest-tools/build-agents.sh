#!/bin/bash
# 도구 ISO에 넣을 Orbivisor 게스트 에이전트를 빌드한다(계획 96-5): Linux x86_64·aarch64 정적 musl, 링커 rust-lld(C 툴체인
# 없이 교차 빌드 — `rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`). Windows MSI는 CI
# guest-agent-windows 작업이 wix/orbivisor-agent.wxs로 만들어 package 작업이 ISO에 넣고(계획 129), FreeBSD는 링크할 sysroot가 없어 아직 확인(check)만 한다(96-7).
# 쓰는 법: packaging/guest-tools/build-agents.sh --out <dir>   → <dir>/orbivisor-agent.{x86_64,aarch64}
# 에이전트가 알리는 판은 ORBIVISOR_VERSION으로 빌드에 넣는다(build.sh의 --version과 같게 — 없으면 크레이트 버전).
# 서명 확인 공개 키는 ORBIVISOR_TOOLS_PUBKEY(16진 64자)로 빌드에 넣는다(없으면 에이전트의 orbivisor-update가 거절한다).
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
out=''
while [ $# -gt 0 ]; do
	case "$1" in
	--out) out=$2; shift 2 ;;
	*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done
[ -n "$out" ] || { echo "--out is required" >&2; exit 2; }
mkdir -p "$out"
for arch in x86_64 aarch64; do
	target="$arch-unknown-linux-musl"
	var="CARGO_TARGET_$(echo "$target" | tr 'a-z-' 'A-Z_')_LINKER"
	(cd "$root" && env "$var=${!var:-rust-lld}" cargo build --release --locked -p orbivisor-agent --target "$target")
	cp "${CARGO_TARGET_DIR:-$root/target}/$target/release/orbivisor-agent" "$out/orbivisor-agent.$arch"
done
ls -l "$out"
