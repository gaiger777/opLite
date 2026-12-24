#!/bin/sh
# SBOM(계획 127·153): Rust 작업 공간과 웹 UI의 CycloneDX JSON을 OUT 디렉터리에 만든다.
#   - Rust: cargo-cyclonedx — 크레이트마다 Cargo.lock 그대로의 의존성(빌드 의존성 포함, 모든 대상 플랫폼 — 만든 머신에 매이지 않게)
#   - 웹: cdxgen — pnpm-lock.yaml 기준(설치하지 않고 잠금 파일만 읽는다)
# 필요: cargo-cyclonedx(`cargo install cargo-cyclonedx --locked`), Node 20+(npx). CI `sbom` 작업이 돌리고 산출물
# `orbivisor-sbom`으로 올린다. 쓰임: scripts/sbom.sh dist/sbom [판]
# 파일마다 패키지 판(기본은 작업 공간 판)과 잠금 파일의 SHA-256을 적는다 — 패키지를 만들 때 packaging/stage-sbom.sh가 견준다.
# 저장소의 절대 경로(빌드한 사람·머신이 드러난다)는 지운다.
set -eu

OUT=${1:?usage: scripts/sbom.sh OUT_DIR [VERSION]}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=${2:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)}
# 판을 못 박는다(CI가 매번 새 판을 받아 돌리지 않게). 올릴 때는 바꾸고 결과를 본다.
CDXGEN=${CDXGEN:-@cyclonedx/cdxgen@11.11.0}

mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

cd "$ROOT"
cargo cyclonedx --format json --spec-version 1.5 --all-features --target all --override-filename orbivisor-sbom
for f in crates/*/orbivisor-sbom.json; do
	crate=$(basename "$(dirname "$f")")
	mv "$f" "$OUT/$crate.cdx.json"
done

# cdxgen은 잠금 파일만 읽고(설치·스크립트 없음) 웹 의존성 목록을 만든다.
npx --yes "$CDXGEN" --type js --no-recurse --no-install-deps --spec-version 1.5 \
	--output "$OUT/web.cdx.json" "$ROOT/web"

node - "$ROOT" "$OUT" "$VERSION" <<'JS'
const fs = require('fs'), path = require('path'), crypto = require('crypto')
const [root, out, version] = process.argv.slice(2)
const sha = f => crypto.createHash('sha256').update(fs.readFileSync(path.join(root, f))).digest('hex')
const locks = { rust: sha('Cargo.lock'), web: sha('web/pnpm-lock.yaml') }
for (const name of fs.readdirSync(out).filter(f => f.endsWith('.cdx.json'))) {
  const file = path.join(out, name)
  const text0 = fs.readFileSync(file, 'utf8').replaceAll(`file://${root}/`, 'file:///').replaceAll(root + '/', '')
  const bom = JSON.parse(text0)
  bom.metadata.component.version = version
  bom.metadata.properties = [
    ...(bom.metadata.properties ?? []),
    { name: 'orbivisor:version', value: version },
    { name: 'orbivisor:lock-sha256', value: name === 'web.cdx.json' ? locks.web : locks.rust },
  ]
  const text = JSON.stringify(bom)
  if (text.includes(root)) throw new Error(`${name} still has the path ${root}`)
  fs.writeFileSync(file, text + '\n')
}
JS

ls -l "$OUT"
