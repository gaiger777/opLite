#!/usr/bin/env bash
# 가짜 EDAC 정정 오류 늘리기(계획 82 §7.7): 지금 시나리오의 mc0·DIMM_B1 정정 오류 수를 N(기본 1)만큼 올린다. 수집기는 60초마다
# 읽고, 오류 수만 바뀌면 노드 상태에 많아야 1분에 한 번 쓴다.
# 쓰는 법: scripts/fakehw/ecc-bump.sh [N] [뿌리]
set -euo pipefail
n=${1:-1}
root=${2:-/var/lib/orbivisor-test/hw}
mc="$root/sys/devices/system/edac/mc/mc0"
for f in "$mc/ce_count" "$mc/dimm1/dimm_ce_count"; do
  echo $(( $(cat "$f") + n )) > "$f"
done
echo "mc0 ce_count: $(cat "$mc/ce_count")"
