#!/bin/bash
# 취약점 권고 파일(계획 143-5b)에 서명한다: advisories.json 옆에 advisories.json.sig(Ed25519 64바이트, 파일 바이트 그대로)를 만든다.
# 도구 ISO의 SHA256SUMS.sig와 같은 키·같은 꼴이다(openssl pkeyutl -rawin). 가져오기: orbivisorctl advisories import advisories.json advisories.json.sig
#
# 쓰는 법: scripts/advisories-sign.sh <advisories.json>
#   키: $ORBIVISOR_TOOLS_KEY(Ed25519 PEM 비밀 키 경로). 공개 키 16진(빌드의 ORBIVISOR_TOOLS_PUBKEY 또는 [security] advisory_public_key)은
#   openssl pkey -in "$ORBIVISOR_TOOLS_KEY" -pubout -outform DER | tail -c 32 | xxd -p -c 32
# 필요한 것: bash, openssl 3, python3(JSON 꼴 확인).
set -euo pipefail

if [ $# -ne 1 ]; then
	echo "usage: $0 <advisories.json>" >&2
	exit 2
fi
file=$1
if [ -z "${ORBIVISOR_TOOLS_KEY:-}" ]; then
	echo "advisories-sign.sh: set ORBIVISOR_TOOLS_KEY to the Ed25519 PEM private key" >&2
	exit 1
fi
size=$(wc -c <"$file")
if [ "$size" -gt 1048576 ]; then
	echo "advisories-sign.sh: $file is larger than 1 MiB" >&2
	exit 1
fi
# 서명 전에 꼴을 본다: 항목 목록, 5000개까지, 칸 id·component·affected·severity
python3 -I - "$file" <<'PY'
import json, sys
items = json.load(open(sys.argv[1], encoding="utf-8"))
assert isinstance(items, list), "the file must be a JSON list"
assert len(items) <= 5000, "more than 5000 entries"
for a in items:
    for k in ("id", "component", "affected", "severity"):
        assert a.get(k), f"entry {a.get('id')!r} has no {k}"
    assert a["severity"] in ("low", "medium", "high", "critical"), f"entry {a['id']!r}: bad severity"
PY
openssl pkeyutl -sign -rawin -inkey "$ORBIVISOR_TOOLS_KEY" -in "$file" -out "$file.sig"
echo "signed $file -> $file.sig"
