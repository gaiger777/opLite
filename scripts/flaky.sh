#!/usr/bin/env bash
# 간헐 실패 확인(계획 79): 같은 cargo test를 N번 돌려 실패 수와 첫 실패의 로그를 보인다.
# 쓰는 법: scripts/flaky.sh <cargo test 인자…> -- <N>
#   예: scripts/flaky.sh -p orbivisor-api --test vms failed_start_fails_the_task -- --test-threads 8 -- 50
# 마지막 `-- N`만 이 스크립트의 것이고 그 앞은 모두 cargo test에 그대로 준다(안쪽 `--`도). 로그는 FLAKY_LOG_DIR(기본 임시 폴더)에.
set -euo pipefail
if [ $# -lt 3 ] || [ "${*: -2:1}" != "--" ]; then
  echo "usage: $0 <cargo test args…> -- <N>" >&2
  exit 2
fi
n=${*: -1}
case $n in '' | *[!0-9]*) echo "N must be a number: $n" >&2; exit 2 ;; esac
args=("${@:1:$#-2}")
dir=${FLAKY_LOG_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/flaky.XXXXXX")}
mkdir -p "$dir"
# 처음 한 번 빌드해 두어 회차마다의 시간에 빌드가 섞이지 않게 한다.
build=()
for a in "${args[@]}"; do
  [ "$a" != "--" ] || break
  build+=("$a")
done
cargo test --no-run ${build[@]+"${build[@]}"} >/dev/null 2>&1 || true
failed=0
first=
for i in $(seq 1 "$n"); do
  log="$dir/run-$i.log"
  if cargo test "${args[@]}" >"$log" 2>&1; then
    printf '.'
  else
    printf 'F'
    failed=$((failed + 1))
    [ -n "$first" ] || first=$log
  fi
done
echo
echo "$failed/$n failed (logs: $dir)"
if [ -n "$first" ]; then
  echo "--- first failure: $first"
  tail -n 60 "$first"
  exit 1
fi
