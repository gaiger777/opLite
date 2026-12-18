#!/bin/sh
# SBOM(계획 127): Rust 작업 공간과 웹 UI의 CycloneDX JSON을 OUT 디렉터리에 만든다.
#   - Rust: cargo-cyclonedx — 크레이트마다 Cargo.lock 그대로의 의존성(빌드·개발 의존성 포함)
#   - 웹: cdxgen — pnpm-lock.yaml 기준(설치하지 않고 잠금 파일만 읽는다)
# 필요: cargo-cyclonedx(`cargo install cargo-cyclonedx --locked`), Node 20+(npx). CI `sbom` 작업이 돌리고 산출물
# `orbivisor-sbom`으로 올린다. 쓰임: scripts/sbom.sh dist/sbom
set -eu

OUT=${1:?usage: scripts/sbom.sh OUT_DIR}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
# 판을 못 박는다(CI가 매번 새 판을 받아 돌리지 않게). 올릴 때는 바꾸고 결과를 본다.
CDXGEN=${CDXGEN:-@cyclonedx/cdxgen@11.11.0}

mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

cd "$ROOT"
cargo cyclonedx --format json --spec-version 1.5 --all-features --override-filename orbivisor-sbom
for f in crates/*/orbivisor-sbom.json; do
	crate=$(basename "$(dirname "$f")")
	mv "$f" "$OUT/$crate.cdx.json"
done

# cdxgen은 잠금 파일만 읽고(설치·스크립트 없음) 웹 의존성 목록을 만든다.
npx --yes "$CDXGEN" --type js --no-recurse --no-install-deps --spec-version 1.5 \
	--output "$OUT/web.cdx.json" "$ROOT/web"

ls -l "$OUT"
