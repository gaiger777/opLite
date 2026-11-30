#!/usr/bin/env bash
# 간헐 실패 확인(계획 79): 같은 cargo test를 N번 돌려 실패 수와 첫 실패의 로그를 보인다.
# 쓰는 법: scripts/flaky.sh <cargo test 인자…> -- <N>
#   예: scripts/flaky.sh -p orbivisor-api --test vms failed_start_fails_the_task -- --test-threads 8 -- 50
# 마지막 `-- N`만 이 스크립트의 것이고 그 앞은 모두 cargo test에 그대로 준다(안쪽 `--`도). 로그는 FLAKY_LOG_DIR(기본 임시 폴더)에.
# 빌드가 실패하면 곧바로 멈추고, 한 회차에서 시험이 하나도 돌지 않았으면(이름 필터가 틀림) 실패로 센다.
# 시험 하나만 되풀이하면 부하에 따른 경쟁을 덜 드러낸다 — 원래 실패가 전체 묶음 부하에서 났으면 그 묶음 전체(`--test vms`)를
# 되풀이하거나 이 스크립트를 여러 개 함께 띄운다.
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
if ! cargo test --no-run ${build[@]+"${build[@]}"} >"$dir/build.log" 2>&1; then
  echo "build failed (log: $dir/build.log)" >&2
  tail -n 30 "$dir/build.log" >&2
  exit 2
fi
failed=0
first=
for i in $(seq 1 "$n"); do
  log="$dir/run-$i.log"
  # 돈 시험이 하나도 없으면(`test result: ok. 0 passed`만) 실패로 센다.
  if cargo test "${args[@]}" >"$log" 2>&1 && grep -Eq '^test result: ok\. [1-9]' "$log"; then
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
