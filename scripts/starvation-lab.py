#!/usr/bin/env python3
"""실험실 호스트 굶김 시험(계획 147) — 노드의 CPU를 바쁜 고리로 채우고 메모리를 한계 가까이 잡아도 orbivisord가 죽지 않고,
HA 리스를 놓치지 않고, API가 답하는지 단언한다.

설계: docs/superpowers/specs/2026-12-23-plan147-host-reserve-design.md §5. scripts/fault-lab.py(계획 109)처럼 클러스터
**밖**의 제어 호스트에서 돈다. 노드마다 따로 닿는 ssh(노드 이름이 ssh 호스트 이름 — `--ssh-config`)와 HTTPS API
(`--api 노드=URL`)가 있어야 하고, 노드에서는 `sudo`로 root 명령을 돌린다.

단계:
  1 준비   대상의 orbivisord 유닛 값(OOMScoreAdjust=-900·CPUWeight=1000·MemoryMin·MemoryLow), 데몬의 oom_score_adj(-900),
           대상에서 도는 QEMU의 oom_score_adj(0 이상 — 데몬 값을 물려받지 않음), `GET /capacity`의 호스트 예약을 읽는다.
  2 예약   설정 `overcommit`이 있으면: 대상에 남은 자리보다 1 MiB 큰 꺼진 VM을 만들어 켜기가 409 `overcommit_memory`이고 글이
           host reserve를 말하는지 본다(VM은 지운다). 한도가 없으면 건너뛴다(한도 없이는 켜기를 막지 않는다).
  3 굶김   대상에 임시 systemd 유닛 둘을 `--secs` 동안 띄운다: `orbivisor-starve-cpu`(CPU 수 × 2개 바쁜 고리, CPUWeight=100 —
           VM 스코프와 같은 무게)와 `orbivisor-starve-mem`(MemAvailable − `--mem-margin-mib`를 잡고 만져 둠, OOM 점수 기본).
           그동안 2초마다 대상 API(`GET /nodes`)의 답과 걸린 시간, 다른 노드에서 본 대상의 `online`·`lease_losses`를 잰다.
  판정     데몬 MainPID·NRestarts 그대로, 새 리스 끊김 없음, 대상이 늘 online, API 실패 없음·가장 느린 답 < `--max-api-secs`,
           커널 OOM 기록에 orbivisord가 없음(먹는 쪽이 죽었으면 그것은 기대한 것 — 보고에 적는다).

실험실을 바꾸는 것: 임시 유닛 둘(끝나거나 멈추면 — SIGINT·SIGTERM — 멈춤)과 이름이 `sl-<실행>`으로 시작하는 VM(지움).

쓰는 법(실험실 — 노드마다 터널 127.0.0.1:810N → 노드:8006):
  scripts/starvation-lab.py --ssh-config ~/lab/ssh_config --api svc01=https://127.0.0.1:8101 --api svc02=https://127.0.0.1:8102 \\
    --insecure --user admin --password-file ~/lab/admin-pw --sudo-password-file ~/lab/sudo-pw \\
    --target svc02 --secs 600 --report starvation-lab.json
끝 상태: 단언이 모두 통과하면 0, 하나라도 실패하면 1, 준비 실패는 2.
"""

import argparse
import http.cookiejar
import json
import shlex
import signal
import ssl
import subprocess
import sys
import time
import urllib.error
import urllib.request

CPU_UNIT = "orbivisor-starve-cpu"
MEM_UNIT = "orbivisor-starve-mem"
# 메모리를 잡고 만져 둔 채 기다린다(64 MiB씩 — 중간에 OOM으로 죽어도 그때까지 잡은 만큼 압박이 된다).
MEM_HOG = (
    "import sys,time\n"
    "n=int(sys.argv[1]);held=[]\n"
    "for _ in range(n//64):\n"
    "    b=bytearray(64<<20)\n"
    "    for i in range(0,len(b),4096): b[i]=1\n"
    "    held.append(b)\n"
    "time.sleep(10**9)\n"
)


def log(msg):
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", file=sys.stderr, flush=True)


class Abort(Exception):
    """준비가 안 됨(끝 상태 2)"""


class Api:
    """노드 하나의 HTTPS API(세션 쿠키)"""

    def __init__(self, name, base, insecure, user, password):
        self.name, self.base = name, base.rstrip("/")
        ctx = ssl.create_default_context()
        if insecure:
            ctx.check_hostname = False
            ctx.verify_mode = ssl.CERT_NONE
        self.opener = urllib.request.build_opener(
            urllib.request.HTTPSHandler(context=ctx),
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.user, self.password = user, password

    def login(self):
        st, body = self.call("POST", "/auth/login", {"username": self.user, "password": self.password},
                             relogin=False)
        if st != 200:
            raise Abort(f"{self.name}: login failed ({st} {body})")

    def call(self, method, path, body=None, timeout=10, relogin=True):
        """(상태, JSON 또는 글). 닿지 않으면 (0, 까닭)."""
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + "/api/v1" + path, data=data, method=method)
        if data is not None:
            req.add_header("content-type", "application/json")
        try:
            with self.opener.open(req, timeout=timeout) as r:
                raw, st = r.read(), r.status
        except urllib.error.HTTPError as e:
            raw, st = e.read(), e.code
        except Exception as e:  # 연결 거절·시간 초과·TLS
            return 0, str(e)
        try:
            out = json.loads(raw) if raw else None
        except ValueError:
            out = raw.decode(errors="replace")
        if st == 401 and relogin:
            try:
                self.login()
            except Abort:
                return st, out
            return self.call(method, path, body, timeout, relogin=False)
        return st, out


class Node:
    """ssh로 닿는 노드 하나(root 명령은 sudo)"""

    def __init__(self, name, ssh_config, sudo_password):
        self.name, self.ssh_config, self.sudo_password = name, ssh_config, sudo_password

    def root(self, script, timeout=60, check=True):
        """root 셸 스크립트를 돌려 (끝 상태, 표준 출력)."""
        base = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"]
        if self.ssh_config:
            base += ["-F", self.ssh_config]
        if self.sudo_password is not None:
            cmd, stdin = "sudo -S -p '' sh -s", self.sudo_password + "\n" + script
        else:
            cmd, stdin = "sudo -n sh -s", script
        try:
            p = subprocess.run(base + [self.name, cmd], input=stdin, capture_output=True, text=True,
                               timeout=timeout)
        except subprocess.TimeoutExpired:
            if check:
                raise RuntimeError(f"{self.name}: ssh timed out: {script[:80]}")
            return 255, ""
        if check and p.returncode != 0:
            raise RuntimeError(f"{self.name}: exit {p.returncode}: {script[:120]}: {p.stderr.strip()[-400:]}")
        return p.returncode, p.stdout


def unit_props(node, unit, props):
    _, out = node.root(f"systemctl show {unit} " + " ".join(f"-p {p}" for p in props))
    return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)


def lease_losses(api, target):
    st, n = api.call("GET", f"/nodes/{target}")
    if st != 200:
        return None, None
    status = n.get("status", {})
    return status.get("online"), len(status.get("lease_losses") or [])


def capacity_row(api, target):
    st, cap = api.call("GET", "/capacity")
    if st != 200:
        raise Abort(f"GET /capacity: {st} {cap}")
    for row in cap.get("nodes", []):
        if row.get("node") == target:
            return row
    raise Abort(f"node {target} is not in GET /capacity")


def check(results, name, ok, detail):
    results.append({"check": name, "ok": bool(ok), "detail": detail})
    log(("PASS " if ok else "FAIL ") + f"{name}: {detail}")


def preflight(node, api, target, results):
    props = unit_props(node, "orbivisord", ["MainPID", "NRestarts", "OOMScoreAdjust", "CPUWeight",
                                             "MemoryMin", "MemoryLow"])
    check(results, "unit OOMScoreAdjust", props.get("OOMScoreAdjust") == "-900", props.get("OOMScoreAdjust"))
    check(results, "unit CPUWeight", props.get("CPUWeight") == "1000", props.get("CPUWeight"))
    check(results, "unit MemoryMin/MemoryLow", props.get("MemoryMin", "0") not in ("0", "")
          and props.get("MemoryLow", "0") not in ("0", ""), f"{props.get('MemoryMin')}/{props.get('MemoryLow')}")
    pid = props.get("MainPID", "0")
    if pid in ("", "0"):
        raise Abort(f"{target}: orbivisord is not running")
    _, adj = node.root(f"cat /proc/{pid}/oom_score_adj")
    check(results, "daemon oom_score_adj", adj.strip() == "-900", adj.strip())
    # 'qem[u]': 이 셸 자신의 명령줄은 맞지 않게
    _, out = node.root("for p in $(pgrep -f 'qem[u]-system' || true); do "
                       "echo \"$p $(cat /proc/$p/oom_score_adj 2>/dev/null)\"; done")
    qemu = [line.split() for line in out.splitlines() if len(line.split()) == 2]
    check(results, "QEMU oom_score_adj >= 0", all(int(a) >= 0 for _, a in qemu),
          f"{len(qemu)} QEMU: " + ", ".join(f"{p}={a}" for p, a in qemu[:8]))
    row = capacity_row(api, target)
    mem = row.get("memory", {})
    check(results, "host reserve shown", mem.get("host_reserve_mib") is not None,
          f"{mem.get('host_reserve_mib')} MiB ({mem.get('host_reserve_source')}) of {mem.get('total_mib')} MiB")
    return props, row


def reserve_refusal(api, target, row, run, results):
    """대상에 고정한 꺼진 VM이 어느 노드의 남은 자리보다 1 MiB 크면 켜기는 409 `overcommit_memory`(대상의 까닭 — 고정 노드에
    자리가 없으면 스케줄러가 다른 노드를 찾으므로 모든 노드보다 크게 만든다)."""
    limits = row.get("limits")
    if not limits:
        log("no overcommit setting: starts are not refused by memory; skipping the reserve refusal check")
        return
    st, cap = api.call("GET", "/capacity")
    left = max(max(0, r["limits"]["memory_allocatable_mib"] - r["limits"]["memory_committed_mib"])
               for r in cap["nodes"] if r.get("limits"))
    st, n = api.call("GET", f"/nodes/{target}")
    name = f"sl-{run}-big"
    spec = {"cpu": {"cores": 1}, "memory_mib": left + 1, "node": n["id"]}
    st, body = api.call("POST", "/vms", {"name": name, "spec": spec})
    if st not in (200, 201, 202):
        check(results, "reserve refusal", False, f"create {name}: {st} {body}")
        return
    try:
        st, body = api.call("POST", f"/vms/{name}/actions/start")
        message = body.get("message", "") if isinstance(body, dict) else str(body)
        code = body.get("code") if isinstance(body, dict) else None
        check(results, "reserve refusal", st == 409 and code == "overcommit_memory"
              and ("host reserve" in message or limits.get("host_reserve_mib", 0) == 0),
              f"{st} {code}: {message}")
    finally:
        api.call("DELETE", f"/vms/{name}")


def stop_hogs(node):
    node.root(f"systemctl stop {CPU_UNIT} {MEM_UNIT} 2>/dev/null; "
              f"systemctl reset-failed {CPU_UNIT} {MEM_UNIT} 2>/dev/null; true", check=False)


def starve(node, target_api, watch_api, target, secs, margin_mib, max_api_secs, props, results):
    _, loss0 = lease_losses(watch_api, target)
    _, out = node.root("nproc; awk '/MemAvailable/ {print int($2/1024)}' /proc/meminfo")
    cpus, avail = (int(x) for x in out.split())
    hog_mib = max(0, avail - margin_mib)
    log(f"{target}: {cpus} CPUs, {avail} MiB available → {cpus * 2} busy loops, {hog_mib} MiB held for {secs} s")
    stop_hogs(node)
    node.root(f"systemd-run --unit={CPU_UNIT} --property=CPUWeight=100 --property=RuntimeMaxSec={secs} "
              f"sh -c 'for i in $(seq {cpus * 2}); do (while :; do :; done) & done; wait'")
    node.root(f"systemd-run --unit={MEM_UNIT} --property=RuntimeMaxSec={secs} "
              f"python3 -c {shlex.quote(MEM_HOG)} {hog_mib}")
    since = time.strftime("%Y-%m-%d %H:%M:%S")
    samples, failures, offline = [], 0, 0
    end = time.time() + secs
    try:
        while time.time() < end:
            t0 = time.time()
            st, _ = target_api.call("GET", "/nodes", timeout=max_api_secs * 2)
            took = time.time() - t0
            online, _ = lease_losses(watch_api, target)
            samples.append({"at": int(t0), "status": st, "secs": round(took, 3), "online": online})
            failures += st != 200
            offline += online is False
            time.sleep(max(0.0, 2 - (time.time() - t0)))
    finally:
        _, mem_result = node.root(f"systemctl show {MEM_UNIT} -p Result --value", check=False)
        stop_hogs(node)
    after = unit_props(node, "orbivisord", ["MainPID", "NRestarts"])
    _, loss1 = lease_losses(watch_api, target)
    _, kills = node.root(f"journalctl -k --since '{since}' --no-pager | grep -i 'killed process' || true",
                         check=False)
    slowest = max((s["secs"] for s in samples), default=0)
    check(results, "daemon kept running", after.get("MainPID") == props.get("MainPID")
          and after.get("NRestarts") == props.get("NRestarts"),
          f"MainPID {props.get('MainPID')} → {after.get('MainPID')}, "
          f"NRestarts {props.get('NRestarts')} → {after.get('NRestarts')}")
    check(results, "no new lease loss", loss0 is not None and loss1 == loss0, f"{loss0} → {loss1}")
    check(results, "target stayed online", offline == 0, f"{offline} offline samples of {len(samples)}")
    check(results, "API answered", failures == 0 and slowest < max_api_secs,
          f"{failures} failures, slowest {slowest:.2f} s (limit {max_api_secs} s)")
    check(results, "OOM did not kill orbivisord", "orbivisord" not in kills,
          kills.strip()[-400:] or "no OOM kill")
    return {"samples": samples, "memory_hog_result": mem_result.strip(), "oom_kills": kills.strip()}


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--api", action="append", required=True, help="NODE=https://host:port (each node)")
    p.add_argument("--ssh-config")
    p.add_argument("--insecure", action="store_true", help="do not verify the API certificate (tunnels)")
    p.add_argument("--user", default="admin")
    p.add_argument("--password-file")
    p.add_argument("--sudo-password-file")
    p.add_argument("--target", required=True)
    p.add_argument("--secs", type=int, default=600, help="how long to starve the target")
    p.add_argument("--mem-margin-mib", type=int, default=256,
                   help="leave this much of MemAvailable when holding memory")
    p.add_argument("--max-api-secs", type=float, default=5.0)
    p.add_argument("--report", default="starvation-lab.json")
    a = p.parse_args()

    password = open(a.password_file).read().strip() if a.password_file else ""
    sudo = open(a.sudo_password_file).read().rstrip("\n") if a.sudo_password_file else None
    apis = {}
    for item in a.api:
        name, _, url = item.partition("=")
        apis[name] = Api(name, url, a.insecure, a.user, password)
    if a.target not in apis:
        print(f"--target {a.target} has no --api", file=sys.stderr)
        return 2
    others = [n for n in apis if n != a.target]
    watch = apis[others[0]] if others else apis[a.target]
    node = Node(a.target, a.ssh_config, sudo)
    run = time.strftime("%m%d%H%M%S")
    results, report = [], {"target": a.target, "run": run}

    def interrupted(*_):
        stop_hogs(node)
        sys.exit(2)

    signal.signal(signal.SIGINT, interrupted)
    signal.signal(signal.SIGTERM, interrupted)
    try:
        for api in apis.values():
            api.login()
        props, row = preflight(node, apis[a.target], a.target, results)
        report["capacity"] = row
        reserve_refusal(apis[a.target], a.target, row, run, results)
        report["starve"] = starve(node, apis[a.target], watch, a.target, a.secs, a.mem_margin_mib,
                                  a.max_api_secs, props, results)
    except Abort as e:
        log(f"not ready: {e}")
        return 2
    finally:
        report["results"] = results
        with open(a.report, "w") as f:
            json.dump(report, f, indent=2)
    failed = [r for r in results if not r["ok"]]
    log(f"{len(results) - len(failed)}/{len(results)} checks passed; report {a.report}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
