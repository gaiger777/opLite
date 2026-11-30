#!/usr/bin/env bash
# 실험실 장시간 측정(계획 79 §2 — CI `soak`의 실험실 판). 실제 클러스터의 orbivisord에 orbivisorctl로 시험 VM 만들기·켜기·끄기·지우기를
# 되풀이하고, 1분마다 노드별 orbivisord의 RSS·열린 FD·스레드 수·Raft 파일(cluster.redb) 크기와 그 1분 동안의 CLI 읽기 지연
# (`orbivisorctl vm list` 왕복 — CLI 시작 시간이 늘 더해진다)을 CSV로 남긴다. 끝에 데우기 뒤 기울기(최소제곱)로 판정한다.
#
# 실험실을 바꾸는 것은 이름이 `soak-`로 시작하는 시험 VM(디스크 없음, 256 MiB)을 만들고 지우는 것뿐이다. 볼륨·스냅샷·백업은
# 만들지 않는다(CI `soak`이 가짜 하이퍼바이저로 맡는다). 끝나거나 멈추면 이 실행이 만든 VM을 지운다.
#
# 쓰는 법(노드 하나에서, orbivisorctl이 로그인돼 있고 노드마다 ssh가 되는 곳 — 12시간은 systemd 임시 유닛으로):
#   systemd-run --unit soak-lab --setenv=SOAK_NODES="svc01 svc02" --setenv=SOAK_HOURS=12 \
#     --setenv=SOAK_REPORT=/root/soak-lab.csv --setenv=HOME=/root /root/soak-lab.sh
#   journalctl -u soak-lab -f
# 환경 변수:
#   SOAK_NODES   ssh로 닿는 노드 이름(공백으로 나눔, 기본 "svc01 svc02"). 이 호스트의 이름이면 ssh 없이 읽는다.
#   SOAK_HOURS   시간(기본 12, 소수 가능 — 0.1 = 6분)
#   SOAK_WARMUP  기울기에서 뺄 처음 분(기본 30)
#   SOAK_REPORT  CSV 경로(기본 ./soak-lab.csv)
#   ORBIVISORCTL orbivisorctl 경로(기본 orbivisorctl)
# 문턱(설계 §2): 데우기 뒤 RSS 1 MiB/시간, FD 1개/시간 — 넘으면 끝 상태 1.
set -euo pipefail

nodes=${SOAK_NODES:-"svc01 svc02"}
hours=${SOAK_HOURS:-12}
warmup=${SOAK_WARMUP:-30}
report=${SOAK_REPORT:-./soak-lab.csv}
ctl=${ORBIVISORCTL:-orbivisorctl}
minutes=$(awk -v h="$hours" 'BEGIN { m = int(h * 60 + 0.5); print (m < 1 ? 1 : m) }')
run=$(date +%m%d%H%M)
prefix="soak-$run"
here=$(hostname -s)
work=$(mktemp -d "${TMPDIR:-/tmp}/soak-lab.XXXXXX")

# 노드에서 한 줄: "rss_kib fds threads raft_bytes". orbivisord가 없으면 "0 0 0 0". 노드의 셸이 풀어 쓴다.
# shellcheck disable=SC2016
probe='pid=$(systemctl show -p MainPID --value orbivisord 2>/dev/null || echo 0)
if [ -z "$pid" ] || [ "$pid" = 0 ] || [ ! -r /proc/$pid/status ]; then echo "0 0 0 0"; exit 0; fi
rss=$(awk "/^VmRSS:/ {print \$2}" /proc/$pid/status)
thr=$(awk "/^Threads:/ {print \$2}" /proc/$pid/status)
fds=$(ls /proc/$pid/fd 2>/dev/null | wc -l)
db=$(find /var/lib/orbivisor -name cluster.redb -print -quit 2>/dev/null)
size=$( [ -n "$db" ] && stat -c %s "$db" || echo 0)
echo "$rss $fds $thr $size"'

on_node() {
  if [ "$1" = "$here" ]; then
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
    fi
    sleep 1
  done
}

pctl() { # 표준 입력의 수들의 백분위 $1(0~1)
  sort -n | awk -v p="$1" '{ v[NR] = $1 } END { if (NR == 0) { print 0; exit } i = int(p * NR + 0.999999); if (i < 1) i = 1; print v[i] }'
}

echo "minute,node,rss_kib,fds,threads,raft_bytes,cli_p50_ms,cli_p99_ms,reads,cycles,failures" >"$report"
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
  ok=$(grep -c ok "$work/cycles" 2>/dev/null || true)
  bad=$(grep -c fail "$work/cycles" 2>/dev/null || true)
  for node in $nodes; do
    read -r rss fds thr size < <(on_node "$node" || echo "0 0 0 0")
    line="$minute,$node,$rss,$fds,$thr,$size,$p50,$p99,$reads,${ok:-0},${bad:-0}"
    echo "$line" >>"$report"
    echo "soak $line" >&2
  done
done
touch "$work/stop"

# 판정: 데우기 뒤 노드별 기울기(시간당)
status=0
for node in $nodes; do
  verdict=$(awk -F, -v n="$node" -v w="$warmup" '
    NR > 1 && $2 == n && $1 > w && $3 > 0 {
      x = $1 / 60; k++; sx += x; sxx += x * x
      r = $3 / 1024; sr += r; sxr += x * r
      f = $4; sf += f; sxf += x * f
      t = $5; st += t; sxt += x * t
    }
    END {
      if (k < 3) { printf "%s: too few samples after warm-up (%d)\n", n, k; exit 2 }
      d = k * sxx - sx * sx
      rs = (k * sxr - sx * sr) / d; fs = (k * sxf - sx * sf) / d; ts = (k * sxt - sx * st) / d
      printf "%s: rss %+.2f MiB/h, fds %+.2f/h, threads %+.2f/h (%d samples)\n", n, rs, fs, ts, k
      if (rs > 1.0 || fs > 1.0) exit 1
    }' "$report") || status=1
  echo "soak-lab $verdict" >&2
done
echo "soak-lab: $(grep -c ok "$work/cycles" 2>/dev/null || true) cycles, $(grep -c fail "$work/cycles" 2>/dev/null || true) failed" >&2
[ ! -s "$work/errors" ] || { echo "soak-lab: last errors:" >&2; tail -n 5 "$work/errors" >&2; }
exit $status
