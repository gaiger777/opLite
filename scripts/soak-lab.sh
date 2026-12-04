#!/usr/bin/env bash
# 실험실 장시간 측정(계획 79 §2 — CI `chaos-soak`의 soak와 짝). 실제 클러스터의 orbivisord에 orbivisorctl로 시험 VM 만들기·켜기·끄기·지우기를
# 되풀이하고, 1분마다 노드별 orbivisord의 RSS·열린 FD·스레드 수·Raft 파일(cluster.redb) 크기와 그 1분 동안의 CLI 읽기 지연
# (`orbivisorctl vm list` 왕복 — CLI 시작 시간이 늘 더해진다), VM 상태 디렉터리 수, 계량 곁 장부(`metering.redb`, 계획 87) 크기를 CSV로 남긴다. 끝에 기울기(최소제곱)와
# RSS 천장, 남은 상태 디렉터리로 판정한다.
#
# 실험실을 바꾸는 것은 이름이 `soak-`로 시작하는 시험 VM(디스크 없음, 256 MiB)과 API 토큰 `soak-lab-…`을 만들고 지우는 것뿐이다.
# 볼륨·스냅샷·백업은 만들지 않는다. 끝나거나 멈추면 이 실행이 만든 VM과 토큰을 지운다.
#
# 이것은 "실제 QEMU 쪽(QMP·모니터·프로세스 생애)이 새는가"를 본다. CI soak(가짜 하이퍼바이저, 노드 셋이 분에 수십 바퀴)과는 일이
# 달라 그 RSS 기울기의 원인(Raft 로그·저장소 캐시)을 가리지 못한다 — 그 질문은 같은 `soak-it` 시험을 배포 서버에서 길게 돌려
# 답한다(`SOAK_MINUTES=180 cargo test -p orbivisord --features soak-it --test soak`, docs/reliability.md).
#
# 로그인 세션은 12시간이면 끝나므로 시작할 때 API 토큰을 만들어 그것으로 돈다(로그인 정보 파일을 베껴 토큰만 바꾼다). 토큰에는
# 만료가 없으므로 권한을 VM 만들기·켜기·끄기·지우기와 읽기로 좁히고(SOAK_TOKEN_SCOPE), 끝날 때 지우며, 시작할 때 앞 실행이
# 남긴(SIGKILL·재부팅) `soak-lab-*` 토큰도 지운다.
#
# root로 돌릴 것: 일반 사용자는 root 데몬의 /proc/<pid>/fd와 /var/lib/orbivisor의 Raft 파일을 읽지 못해 fds·raft_bytes가 0으로
# 찍힌다(0이 보이면 노드마다 한 번 경고한다).
# 쓰는 법(노드 하나에서 root로, orbivisorctl이 로그인돼 있고 노드마다 ssh가 되는 곳 — 12시간은 systemd 임시 유닛으로):
#   systemd-run --unit soak-lab --setenv=SOAK_NODES="svc01 svc02" --setenv=SOAK_HOURS=12 \
#     --setenv=SOAK_REPORT=/root/soak-lab.csv --setenv=HOME=/root /root/soak-lab.sh
#   journalctl -u soak-lab -f
# 환경 변수:
#   SOAK_NODES   ssh로 닿는 노드 이름(공백으로 나눔, 기본 "svc01 svc02"). 이 호스트의 노드면 ssh 없이 읽는다 — 이 호스트의
#                이름(`hostname`·`hostname -s`)이거나, `orbivisorctl node list`에서 주소가 이 호스트의 IP인 노드다.
#   SOAK_LOCAL   ssh 없이 읽을 노드 이름(공백으로 나눔). 주면 위의 자동 판정 대신 이것만 쓴다.
#   SOAK_HOURS   시간(기본 12, 소수 가능 — 0.1 = 6분)
#   SOAK_WARMUP  기울기에서 뺄 처음 분(기본 30)
#   SOAK_REPORT  CSV 경로(기본 ./soak-lab.csv)
#   ORBIVISORCTL orbivisorctl 경로(기본 orbivisorctl)
#   SOAK_MAX_FAILURES  실패한 바퀴·읽기의 비율 상한(%, 기본 1)
#   SOAK_TOKEN_SCOPE   토큰 권한 범위(기본 system.read,cluster.read,vm.create,vm.delete,vm.power@root)
#   SOAK_RSS_HEADROOM  RSS 천장의 여유(MiB, 기본 128 — 저장소 캐시 `[runtime] store_cache_mib`의 크기. 기본값은 물리 메모리의
#                      1/64(32~256)라 메모리 8 GiB 노드는 118, 16 GiB부터 256이다)
#   SOAK_RSS_SLOPE     뒤 절반의 RSS 기울기 문턱(MiB/시간, 기본 4)
#   SOAK_HISTORY_MIB   클러스터의 설정 이력 한도(설정 `history.max_total_mib`, 기본 64) — Raft 파일 상한을 셈한다
#   SOAK_RAFT_CAP      Raft 파일 상한(MiB, 기본 8 × SOAK_HISTORY_MIB + 64)
# 판정(설계 §2, 12시간 soak 뒤 고침 — docs/reliability.md). 넘으면 끝 상태 1:
# - FD: 데우기 뒤 기울기 1개/시간.
# - RSS 천장: 가장 큰 RSS ≤ 첫 표본 + SOAK_RSS_HEADROOM + 끝의 Raft 파일 크기. RSS는 저장소(캐시·스냅샷 사본)를 따라 한 번
#   차고 멈춘다 — 저장소는 설정 이력 상한(기본 64 MiB)까지 몇 시간 차므로 "데우기 30분 뒤 1 MiB/시간"은 새지 않아도 넘는다.
#   저장소에 묶인 것은 캐시(여유)와 스냅샷 사본(본문은 파일의 절반 이하)뿐이라 그 합을 넘으면 저장소로 설명되지 않는 메모리다.
# - RSS 기울기: 뒤 절반의 기울기 ≤ SOAK_RSS_SLOPE. 뒤 절반이 3시간보다 짧거나 그동안 Raft 파일이 자랐으면(저장소가 아직 차는
#   중) 적기만 하고 판정하지 않는다 — 짧은 실행은 천장만 본다.
#   기울기는 표본이 셋보다 적으면(10분쯤보다 짧은 실행) 적지 않고 건너뛴다(FD 기울기도).
# - Raft 파일: 끝 크기 ≤ SOAK_RAFT_CAP. 이력 한도 H에서 살아 있는 자료는 약 2.5 H(이력 H + 시간 색인 0.1 H + 이력을 base64로
#   다시 싣는 스냅샷 1.4 H), 스냅샷을 다시 쓰는 동안 한 벌 더(1.4 H) = 3.9 H, redb는 모자라면 파일을 두 배로 늘리므로 그 두 배
#   아래 = 8 H. 여기에 이력이 아닌 것(리소스·끝난 Task·Raft 로그)의 몫 64 MiB — 기본 576 MiB(12시간 실행은 460). 6시간 넘는
#   실행에서 뒤 절반에 파일이 자라도 실패다(이 속도면 이력이 한도에 닿기 전 5.5시간째에 마지막 계단을 밟는다 — 그 뒤로도 자라면
#   상한에 묶이지 않은 것이다).
# - 상태 디렉터리: 끝에 `/var/lib/orbivisor/vm`의 디렉터리 수 ≤ 남아 있는 VM 수 + 2(지운 VM의 UEFI 변수가 남지 않는다).
# - 실패 비율이 상한을 넘거나 마지막 한 시간(짧은 실행은 끝 1/4)에 성공한 바퀴가 없음.
set -euo pipefail

nodes=${SOAK_NODES:-"svc01 svc02"}
hours=${SOAK_HOURS:-12}
warmup=${SOAK_WARMUP:-30}
report=${SOAK_REPORT:-./soak-lab.csv}
ctl=${ORBIVISORCTL:-orbivisorctl}
max_failures=${SOAK_MAX_FAILURES:-1}
minutes=$(awk -v h="$hours" 'BEGIN { m = int(h * 60 + 0.5); print (m < 1 ? 1 : m) }')
run=$(date +%m%d%H%M)
prefix="soak-$run"
work=$(mktemp -d "${TMPDIR:-/tmp}/soak-lab.XXXXXX")
token="soak-lab-$run"

# 만료 없는 API 토큰으로 도는 로그인 정보 파일(세션 12시간 한도를 넘는다)
# orbivisorctl처럼 새 파일이 없으면 이름 바꾸기 앞의 옛 파일을 쓴다.
base_config=${ORBIVISOR_CONFIG:-$HOME/.config/orbivisor/orbivisorctl.json}
if [ -z "${ORBIVISOR_CONFIG:-}" ] && [ ! -e "$base_config" ] && [ -e "$HOME/.config/opl/oplctl.json" ]; then
  base_config=$HOME/.config/opl/oplctl.json
fi
scope=${SOAK_TOKEN_SCOPE:-system.read,cluster.read,vm.create,vm.delete,vm.power@root}
for old in $("$ctl" token list 2>/dev/null | awk 'index($1, "soak-lab-") == 1 { print $1 }'); do
  "$ctl" token delete "$old" >/dev/null 2>&1 && echo "soak-lab: removed the leftover token $old" >&2 || true
done
# TERM·INT에도 EXIT 트랩이 돌게(토큰·VM을 지운다)
trap 'exit 143' TERM INT
trap 'ORBIVISOR_CONFIG="$base_config" "$ctl" token delete "$token" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
secret=$("$ctl" token create "$token" --scope "$scope" | awk 'NF { last = $0 } END { print last }')
[ -n "$secret" ] || { echo "soak-lab: cannot create the API token" >&2; exit 2; }
python3 - "$base_config" "$secret" >"$work/ctl.json" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
config["token"] = sys.argv[2]
print(json.dumps(config))
PY
chmod 600 "$work/ctl.json"
export ORBIVISOR_CONFIG="$work/ctl.json"

# ssh 없이 읽을 노드: SOAK_LOCAL, 없으면 이 호스트의 이름과 `node list`에서 주소(host:port)가 이 호스트의 IP인 노드
# (실험실은 노드 이름 svc01과 호스트 이름이 다르다).
if [ -n "${SOAK_LOCAL:-}" ]; then
  local_nodes=$SOAK_LOCAL
else
  local_nodes="$(hostname) $(hostname -s) $("$ctl" -o json node list 2>/dev/null |
    python3 -c '
import json, sys
ips = set(sys.argv[1].split()) | {"127.0.0.1", "::1", "localhost"}
for n in json.load(sys.stdin):
    host = n.get("spec", {}).get("address", "").rsplit(":", 1)[0].strip("[]")
    if host in ips:
        print(n["name"])
' "$(hostname -I 2>/dev/null || true)" || true)"
fi
echo "soak-lab: reading locally: $(tr -s ' \n' ' ' <<<"$local_nodes")" >&2

# 노드에서 한 줄: "rss_kib fds threads raft_bytes vm_dirs ledger_bytes". orbivisord가 없으면 "0 0 0 0 0 0". 노드의 셸이 풀어 쓴다.
# 곁 장부는 cluster.redb 옆의 metering.redb다(계량을 켜기 전·옛 판이면 0).
# shellcheck disable=SC2016
probe='pid=$(systemctl show -p MainPID --value orbivisord 2>/dev/null || echo 0)
if [ -z "$pid" ] || [ "$pid" = 0 ] || [ ! -r /proc/$pid/status ]; then echo "0 0 0 0 0 0"; exit 0; fi
rss=$(awk "/^VmRSS:/ {print \$2}" /proc/$pid/status)
thr=$(awk "/^Threads:/ {print \$2}" /proc/$pid/status)
fds=$(ls /proc/$pid/fd 2>/dev/null | wc -l)
db=$(find /var/lib/orbivisor -name cluster.redb -print -quit 2>/dev/null)
size=$( [ -n "$db" ] && stat -c %s "$db" || echo 0)
dirs=$(ls "${db%/cluster/cluster.redb}/vm" 2>/dev/null | wc -l)
ledger=$( [ -n "$db" ] && [ -f "${db%/cluster.redb}/metering.redb" ] && stat -c %s "${db%/cluster.redb}/metering.redb" || echo 0)
echo "$rss $fds $thr $size $dirs $ledger"'

is_local() {
  local n
  for n in $local_nodes; do [ "$n" = "$1" ] && return 0; done
  return 1
}

on_node() {
  if is_local "$1"; then
    sh -c "$probe"
  else
    ssh -o BatchMode=yes -o ConnectTimeout=10 "$1" sh -s <<<"$probe"
  fi
}

# shellcheck disable=SC2329 # trap이 부른다
cleanup() {
  touch "$work/stop"
  wait 2>/dev/null || true
  for vm in $("$ctl" vm list 2>/dev/null | awk -v p="$prefix-" 'index($1, p) == 1 {print $1}'); do
    "$ctl" vm stop "$vm" --force >/dev/null 2>&1 || true
    "$ctl" vm delete "$vm" >/dev/null 2>&1 || true
  done
  "$ctl" token delete "$token" >/dev/null 2>&1 ||
    ORBIVISOR_CONFIG="$base_config" "$ctl" token delete "$token" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

# 일꾼: VM 하나의 생애를 되풀이한다. 실패는 세어 두고 계속한다(실험실은 길어서 하나로 멈추지 않는다).
worker() {
  local n=0 vm
  while [ ! -e "$work/stop" ]; do
    vm="$prefix-$n"
    if "$ctl" vm create "$vm" --memory 256 --start >/dev/null 2>>"$work/errors" &&
      "$ctl" vm stop "$vm" --force >/dev/null 2>>"$work/errors" &&
      "$ctl" vm delete "$vm" >/dev/null 2>>"$work/errors"; then
      echo ok >>"$work/cycles"
    else
      echo fail >>"$work/cycles"
      "$ctl" vm stop "$vm" --force >/dev/null 2>&1 || true
      "$ctl" vm delete "$vm" >/dev/null 2>&1 || true
    fi
    n=$((n + 1))
  done
}

# 읽기 지연: 1초마다 `vm list` 왕복(밀리초)
reader() {
  local t0 t1
  while [ ! -e "$work/stop" ]; do
    t0=$(date +%s%N)
    if "$ctl" vm list >/dev/null 2>&1; then
      t1=$(date +%s%N)
      echo $(((t1 - t0) / 1000000)) >>"$work/reads"
    else
      echo x >>"$work/read-failures"
    fi
    sleep 1
  done
}

pctl() { # 표준 입력의 수들의 백분위 $1(0~1)
  sort -n | awk -v p="$1" '{ v[NR] = $1 } END { if (NR == 0) { print 0; exit } i = int(p * NR + 0.999999); if (i < 1) i = 1; print v[i] }'
}

: >"$work/read-failures"
echo "minute,node,rss_kib,fds,threads,raft_bytes,cli_p50_ms,cli_p99_ms,reads,read_failures,cycles,failures,vm_dirs,ledger_bytes" >"$report"
echo "soak-lab: $minutes min on $nodes, VMs $prefix-*, report $report" >&2
worker &
reader &
start=$(date +%s)
for minute in $(seq 1 "$minutes"); do
  sleep $((start + minute * 60 - $(date +%s))) 2>/dev/null || true
  [ -e "$work/reads" ] && mv "$work/reads" "$work/reads.now" || : >"$work/reads.now"
  p50=$(pctl 0.5 <"$work/reads.now")
  p99=$(pctl 0.99 <"$work/reads.now")
  reads=$(wc -l <"$work/reads.now" | tr -d ' ')
  read_failed=$(wc -l <"$work/read-failures" 2>/dev/null | tr -d ' ' || true)
  ok=$(grep -c ok "$work/cycles" 2>/dev/null || true)
  bad=$(grep -c fail "$work/cycles" 2>/dev/null || true)
  for node in $nodes; do
    read -r rss fds thr size dirs ledger < <(on_node "$node" || echo "0 0 0 0 0 0")
    if [ ! -e "$work/warned-$node" ] && { [ "$rss" = 0 ] || [ "$fds" = 0 ] || [ "$size" = 0 ]; }; then
      touch "$work/warned-$node"
      echo "soak-lab: warning: $node reported 0 (rss $rss, fds $fds, raft $size) — orbivisord down, ssh failed, or not run as root" >&2
    fi
    line="$minute,$node,$rss,$fds,$thr,$size,$p50,$p99,$reads,${read_failed:-0},${ok:-0},${bad:-0},${dirs:-0},${ledger:-0}"
    echo "$line" >>"$report"
    echo "soak $line" >&2
  done
done
touch "$work/stop"

# 판정(머리말의 "판정"): 노드별 FD 기울기(데우기 뒤), RSS 천장과 뒤 절반의 RSS 기울기, 남은 상태 디렉터리
status=0
vms=$("$ctl" vm list 2>/dev/null | awk 'NR > 1' | wc -l | tr -d ' ')
for node in $nodes; do
  verdict=$(awk -F, -v n="$node" -v w="$warmup" -v total="$minutes" -v vms="${vms:-0}" \
    -v headroom="${SOAK_RSS_HEADROOM:-128}" -v limit="${SOAK_RSS_SLOPE:-4}" \
    -v cap="${SOAK_RAFT_CAP:-$((8 * ${SOAK_HISTORY_MIB:-64} + 64))}" '
    NR > 1 && $2 == n && $3 > 0 {
      r = $3 / 1024; x = $1 / 60
      if (!seen++) first = r
      if (r > peak) peak = r
      raft = $6 / 1048576; dirs = $13; ledger = $14 / 1048576
      if ($1 > w) { k++; sx += x; sxx += x * x; sf += $4; sxf += x * $4; st += $5; sxt += x * $5 }
      if ($1 > w && $1 > total / 2) {
        h++; hx += x; hxx += x * x; hr += r; hxr += x * r
        if (h == 1) { raft0 = raft; from = $1 }
      }
    }
    END {
      if (!seen) { printf "%s: no samples\n", n; exit 2 }
      ceiling = first + headroom + raft
      bad = (peak > ceiling || raft > cap || dirs > vms + 2)
      printf "%s: ", n
      if (k < 3 || h < 3) {
        printf "slopes skipped (too few samples after warm-up: %d)", k
      } else {
        d = k * sxx - sx * sx
        fs = (k * sxf - sx * sf) / d; ts = (k * sxt - sx * st) / d
        rs = (h * hxr - hx * hr) / (h * hxx - hx * hx)
        judged = (total - from >= 180 && raft == raft0)
        printf "rss %+.2f MiB/h over the second half%s, fds %+.2f/h, threads %+.2f/h (%d samples)", \
          rs, (judged ? "" : " (not judged: short run or the store still grew)"), fs, ts, k
        if (fs > 1.0 || (judged && rs > limit)) bad = 1
        if (total >= 360 && raft > raft0) { printf ", raft file still grew in the second half (%.0f -> %.0f MiB)", raft0, raft; bad = 1 }
      }
      printf ", peak %.0f MiB (first %.0f, ceiling %.0f = first + %d + raft file), raft file %.0f MiB (cap %d), metering ledger %.1f MiB, %d VM state dirs for %d VMs\n", \
        peak, first, ceiling, headroom, raft, cap, ledger, dirs, vms
      exit bad
    }' "$report") || status=1
  echo "soak-lab $verdict" >&2
done
# 실패 비율과 끝 구간의 진행(세션·토큰이 끊겨 일이 멈추면 RSS 기울기만으로는 통과처럼 보인다)
ok=$(grep -c ok "$work/cycles" 2>/dev/null || true)
bad=$(grep -c fail "$work/cycles" 2>/dev/null || true)
reads_ok=$(awk -F, 'NR > 1 { s += $9 } END { print s + 0 }' "$report")
reads_bad=$(wc -l <"$work/read-failures" 2>/dev/null | tr -d ' ' || true)
echo "soak-lab: ${ok:-0} cycles, ${bad:-0} failed; ${reads_ok} reads, ${reads_bad:-0} failed" >&2
if ! awk -v ok="${ok:-0}" -v bad="${bad:-0}" -v rok="$reads_ok" -v rbad="${reads_bad:-0}" -v max="$max_failures" '
  BEGIN { exit !((ok + bad > 0 && bad * 100 <= max * (ok + bad)) && (rok + rbad > 0 && rbad * 100 <= max * (rok + rbad))) }'; then
  echo "soak-lab: more than $max_failures% of the cycles or reads failed (or none ran)" >&2
  status=1
fi
tail_from=$(awk -v m="$minutes" 'BEGIN { t = (m > 240 ? m - 60 : int(m * 3 / 4)); print t }')
if ! awk -F, -v t="$tail_from" 'NR > 1 && $1 == t { a = $11 } NR > 1 { z = $11 } END { exit !(z > a) }' "$report"; then
  echo "soak-lab: no cycle succeeded after minute $tail_from" >&2
  status=1
fi
[ ! -s "$work/errors" ] || { echo "soak-lab: last errors:" >&2; tail -n 5 "$work/errors" >&2; }
exit $status
