#!/usr/bin/env python3
"""실험실 장애 주입(계획 109) — 실제 노드에 전원 끊김·망 끊김·디스크 오류를 넣고 기대 동작을 단언한다.

설계: docs/superpowers/specs/2026-12-16-lab-fault-injection-design.md. 결과는 docs/reliability.md "실험실 장애 주입".

클러스터 **밖**의 제어 호스트에서 돈다(결함을 넣는 노드에서 돌면 함께 죽는다). 노드마다 따로 닿는 ssh(노드 이름이 ssh 호스트
이름 — `--ssh-config`)와 HTTPS API(`--api 노드=URL`)가 있어야 한다. 노드에서는 `sudo`로 root 명령을 돌린다(`--sudo-password-file`
또는 암호 없는 sudo).

결함(`--scenarios`, 회차 `--rounds`):
  power  대상 노드에서 sysrq `b`(sync 없는 즉시 재설정 — 전원 뽑기와 같음, 기계는 저절로 다시 부팅). `poweroff`는 쓰지 않는다.
  net    대상 노드에 nft 표 `inet orbivisor_fault`로 다른 클러스터 멤버와 오가는 패킷을 모두 버림(먼저 systemd 타이머로 풀기를 예약).
  disk   대상 노드의 루프 파일 위 dm 장치(`orbivisor-fault`)에 둔 시험 풀의 VM 데이터 디스크에 EIO를 넣음(dm `error` 표).
  HA 경우 표(계획 117 — 회차마다 먼저 `POST /ha/simulate`로 예측을 받아 실제 결과와 비교, 보고의 `preview`):
  flap_short   `fence_after`의 절반 남짓 끊음(#3 — 아무 일 없음, 리스 끊김 기록)
  flap_mid     `fence_after`와 `recover_after` 사이 끊음(#4 — 같은 노드에서 다시 켬)
  pull_long    `recover_after` + 30초 끊음(#5 — 다른 노드에서 켬)
  flap_repeat  짧은 끊김 셋, 30초 간격(#6 — 불안정 표시)
  reboot       정상 재부팅(#7 — 기본 conditional은 freeze)
  daemon_kill  orbivisord SIGKILL(#8 — systemd가 다시 띄움)

실험실을 바꾸는 것: 이름이 `fl-<실행>`으로 시작하는 VM·볼륨·풀·그룹, 대상 노드의 nft 표·systemd 임시 유닛·dm 장치·루프 파일·
`/var/lib/orbivisor-fault`. 끝나거나 멈추면(SIGINT·SIGTERM) 모두 지운다. `--evacuate`면 대상의 다른 VM을 시작 전에 옮기고 끝에 되돌린다.

쓰는 법(실험실 — 노드마다 터널 127.0.0.1:810N → 노드:8006):
  scripts/fault-lab.py --ssh-config ~/lab/ssh_config --api svc01=https://127.0.0.1:8101 --api svc02=https://127.0.0.1:8102 \\
    --insecure --user admin --password-file ~/lab/admin-pw --sudo-password-file ~/lab/sudo-pw \\
    --target svc02 --evacuate --scenarios power,net,disk --rounds 2 --report fault-lab.json
끝 상태: 단언이 모두 통과하면 0, 하나라도 실패하면 1, 준비 실패(과반수 없음 등)는 2.
"""

import argparse
import http.cookiejar
import json
import os
import shlex
import signal
import ssl
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

FAULT_TABLE = "orbivisor_fault"
DM_NAME = "orbivisor-fault"
FAULT_DIR = "/var/lib/orbivisor-fault"
DATA_DISK_BYTES = 300 * 1024 * 1024  # 데이터 디스크를 크기로 알아보므로 부팅 디스크와 겹치지 않는 값
DEFAULT_IMAGE = ("https://dl-cdn.alpinelinux.org/alpine/v3.23/releases/cloud/"
                 "nocloud_alpine-3.23.4-aarch64-uefi-cloudinit-r0.qcow2")


def now_ms():
    return int(time.time() * 1000)


def log(msg):
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", file=sys.stderr, flush=True)


class Abort(Exception):
    """준비가 안 됨(끝 상태 2)"""


# ---------------------------------------------------------------- API

class Api:
    """노드 하나의 HTTPS API(세션 쿠키)"""

    def __init__(self, name, base, insecure, user, password):
        self.name, self.base = name, base.rstrip("/")
        ctx = ssl.create_default_context()
        if insecure:
            ctx.check_hostname = False
            ctx.verify_mode = ssl.CERT_NONE
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(
            urllib.request.HTTPSHandler(context=ctx), urllib.request.HTTPCookieProcessor(self.jar))
        self.user, self.password = user, password
        self.lock = threading.Lock()

    def login(self):
        st, body = self.call("POST", "/auth/login", {"username": self.user, "password": self.password},
                             timeout=10, relogin=False)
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
                raw = r.read()
                st = r.status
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

    def get(self, path, timeout=10):
        st, body = self.call("GET", path, timeout=timeout)
        return body if st == 200 else None


def items(body):
    if isinstance(body, dict):
        return body.get("items", [])
    return body or []


# ---------------------------------------------------------------- ssh

class Node:
    """ssh로 닿는 노드 하나(root 명령은 sudo)"""

    def __init__(self, name, ssh_config, sudo_password):
        self.name, self.ssh_config, self.sudo_password = name, ssh_config, sudo_password

    def ssh_base(self):
        base = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=2",
                "-o", "ServerAliveCountMax=2"]
        if self.ssh_config:
            base += ["-F", self.ssh_config]
        return base + [self.name]

    def root(self, script, timeout=60, check=True):
        """root 셸 스크립트를 돌려 (끝 상태, 표준 출력)."""
        if self.sudo_password is not None:
            cmd, stdin = "sudo -S -p '' sh -s", self.sudo_password + "\n" + script
        else:
            cmd, stdin = "sudo -n sh -s", script
        try:
            p = subprocess.run(self.ssh_base() + [cmd], input=stdin, capture_output=True, text=True,
                               timeout=timeout)
        except subprocess.TimeoutExpired:
            if check:
                raise RuntimeError(f"{self.name}: ssh timed out: {script[:80]}")
            return 255, ""
        if check and p.returncode != 0:
            raise RuntimeError(f"{self.name}: exit {p.returncode}: {script[:120]}: {p.stderr.strip()[-400:]}")
        return p.returncode, p.stdout

    def reachable(self):
        rc, out = self.root("echo ok", timeout=8, check=False)
        return rc == 0 and out.strip() == "ok"


class QemuWatcher(threading.Thread):
    """노드에서 1초마다 VM(uuid)들의 QEMU 수를 읽는 긴 ssh. 끊기면 다시 붙는다. 표본: (ms, {vm: 수}) — 닿지 않는 동안은 없음."""

    def __init__(self, node, vm_ids):
        super().__init__(daemon=True)
        self.node, self.vm_ids, self.samples = node, list(vm_ids), []
        self.stop = threading.Event()
        self.proc = None

    def run(self):
        # 'uui[d]': 이 셸 자신의 명령줄(패턴을 담음)은 맞지 않게
        checks = " ".join(f"{v}=$(pgrep -fc -- '-uui[d] {v}' || true)" for v in self.vm_ids)
        loop = f"while :; do echo \"$(date +%s%3N) {checks}\"; sleep 1; done"
        while not self.stop.is_set():
            try:
                self.proc = subprocess.Popen(self.node.ssh_base() + [loop], stdout=subprocess.PIPE,
                                             stderr=subprocess.DEVNULL, text=True)
                for line in self.proc.stdout:
                    if self.stop.is_set():
                        break
                    parts = line.split()
                    if not parts or not parts[0].isdigit():
                        continue
                    counts = {}
                    for kv in parts[1:]:
                        k, _, v = kv.partition("=")
                        counts[k] = int(v) if v.isdigit() else 0
                    self.samples.append((int(parts[0]), counts))
            except Exception:
                pass
            finally:
                if self.proc and self.proc.poll() is None:
                    self.proc.kill()
            self.stop.wait(2)

    def close(self):
        self.stop.set()
        if self.proc and self.proc.poll() is None:
            self.proc.kill()

    def running_at(self, vm, t_ms, slack=1500):
        """t 근처 표본에서 그 VM의 QEMU가 있었는지(None = 표본 없음)"""
        near = [c for (t, c) in self.samples if abs(t - t_ms) <= slack]
        if not near:
            return None
        return any(c.get(vm, 0) > 0 for c in near)


# ---------------------------------------------------------------- 쓰기 일꾼

class Writer(threading.Thread):
    """`stop`까지 API들에 차례로 그룹을 만든다(20 ms 간격, 5초 한도). 201을 받은 이름이 확인된 쓰기다."""

    def __init__(self, apis, prefix):
        super().__init__(daemon=True)
        self.apis, self.prefix = apis, prefix
        self.acked, self.failed = [], 0
        self.stop = threading.Event()

    def run(self):
        i = 0
        while not self.stop.is_set():
            name = f"{self.prefix}-{i}"
            api = self.apis[i % len(self.apis)]
            st, _ = api.call("POST", "/groups", {"name": name, "spec": {"members": [], "external": [],
                                                                        "description": ""}}, timeout=5)
            if st == 201:
                self.acked.append(name)
            else:
                self.failed += 1
            i += 1
            time.sleep(0.02)


def uuid_ms(uid):
    """UUIDv7의 만든 시각(ms)"""
    return int(uid.replace("-", "")[:12], 16)


def group_names(api):
    body = api.get("/groups", timeout=20)
    return None if body is None else {g["name"] for g in items(body)}


def missing_after(api, names, within):
    """`within`초 동안 그 API가 `names`를 모두 보기를 기다린 뒤 빠진 수. 끝내 읽지 못하면 None."""
    deadline = time.time() + within
    last = None
    while True:
        have = group_names(api)
        if have is not None:
            last = sum(1 for n in names if n not in have)
            if last == 0:
                return 0
        if time.time() > deadline:
            return last
        time.sleep(2)


# ---------------------------------------------------------------- 실행

class Run:
    def __init__(self, args):
        self.args = args
        self.run_id = time.strftime("%m%d%H%M")
        self.prefix = f"fl-{self.run_id}"
        sudo_pw = open(args.sudo_password_file).read().strip() if args.sudo_password_file else None
        password = open(args.password_file).read().strip() if args.password_file else os.environ.get(
            "FAULT_PASSWORD", "")
        self.apis = {}
        for spec in args.api:
            name, _, url = spec.partition("=")
            self.apis[name] = Api(name, url, args.insecure, args.user, password)
        self.nodes = {n: Node(n, args.ssh_config, sudo_pw) for n in self.apis}
        self.target = args.target
        if self.target not in self.apis:
            raise Abort(f"--target {self.target} needs --api {self.target}=URL")
        self.survivors = [n for n in self.apis if n != self.target]
        if not self.survivors:
            raise Abort("needs an API of at least one node other than the target")
        self.report = {"run": self.run_id, "target": self.target, "started_at": now_ms(), "scenarios": []}
        self.vms = {}            # 이 실행이 만든 VM 이름 → id
        self.volumes = []        # 이 실행이 만든 볼륨 이름
        self.pools = []          # 이 실행이 만든 풀 이름
        self.evacuated = []      # (VM id, 원래 노드 id)
        self.disk_ready = False
        self.failures = 0

    # ---- 조회
    def api(self, node=None):
        return self.apis[node or self.survivors[0]]

    def survivor_get(self, path, timeout=10):
        for n in self.survivors:
            body = self.apis[n].get(path, timeout=timeout)
            if body is not None:
                return body
        return None

    def cluster(self):
        return self.survivor_get("/cluster")

    def node_ids(self):
        return {n["name"]: n["id"] for n in items(self.survivor_get("/nodes"))}

    def vm(self, key):
        return self.survivor_get(f"/vms/{key}")

    def alert_firing(self, condition, subject_id):
        body = self.survivor_get("/alerts")
        if body is None:
            return None
        return any(a.get("condition") == condition and a.get("state") == "firing"
                   and (a.get("subject") or {}).get("id") == subject_id for a in body.get("alerts", []))

    def wait_task(self, task, within):
        """Task가 끝날 때까지 기다려 (state, error). 시간을 넘으면 ("timeout", None)."""
        tid = task["id"]
        deadline = time.time() + within
        while time.time() < deadline:
            t = self.survivor_get(f"/tasks/{tid}")
            st = (t or {}).get("status", {})
            if st.get("state") in ("succeeded", "failed"):
                return st["state"], st.get("error")
            time.sleep(2)
        return "timeout", None

    def call_ok(self, method, path, body=None, within=None, expect=(200, 201, 202, 204)):
        st, out = self.api().call(method, path, body, timeout=30)
        if st not in expect:
            raise RuntimeError(f"{method} {path}: {st} {out}")
        if within and st == 202 and isinstance(out, dict) and "id" in out:
            state, err = self.wait_task(out, within)
            if state != "succeeded":
                raise RuntimeError(f"{method} {path}: task {state}: {err}")
        return out

    def wait_until(self, what, fn, within, every=2):
        deadline = time.time() + within
        while time.time() < deadline:
            v = fn()
            if v:
                return v
            time.sleep(every)
        raise RuntimeError(f"timed out waiting for {what}")

    # ---- 준비
    def prepare(self):
        for a in self.apis.values():
            a.login()
        c = self.cluster()
        if not c:
            raise Abort("cannot read /cluster from the survivors")
        ids = self.node_ids()
        self.target_id = ids[self.target]
        self.survivor_ids = {ids[n] for n in self.survivors}
        voters = [m for m in c["members"] if m.get("voter")]
        others = [m for m in voters if m["id"] != self.target_id and m.get("online")]
        if len(others) * 2 <= len(voters):
            raise Abort(f"losing {self.target} leaves {len(others)} of {len(voters)} voters online — no majority; "
                        "add a witness (docs/guide/ha.md) before injecting faults")
        self.member_hosts = sorted({addr.rsplit(":", 1)[0]
                                    for m in c["members"] if m["id"] != self.target_id
                                    for addr in (m.get("cluster_addresses") or [m["cluster_address"]])
                                    + [m["address"]]})
        target_hosts = {m["address"].rsplit(":", 1)[0] for m in c["members"] if m["id"] == self.target_id}
        if set(self.member_hosts) & target_hosts:
            raise Abort("another member shares the target's address; cannot cut it alone")
        tnode = self.survivor_get(f"/nodes/{self.target}")
        ha = ((tnode or {}).get("status") or {}).get("ha") or {}
        self.recover_after = ha.get("recover_after_secs")
        self.fence_after = ha.get("fence_after_secs")
        # wdmd 노드: 죽은 데몬의 클라이언트 기한은 다시 뜬 데몬이 풀지 못해 노드가 재시작된다(계획 117) — 그때까지 지켜 본다.
        self.wdmd = bool((((tnode or {}).get("status") or {}).get("ha_profile") or {}).get("wdmd"))
        if not self.recover_after:
            raise Abort(f"{self.target} has no HA fencing (status.ha) — HA cannot be measured")
        self.machine = self.args.machine
        rules = items(self.survivor_get("/alert-rules"))
        self.offline_for = next((r["spec"].get("for_secs", 0) for r in rules
                                 if r["spec"]["condition"].get("kind") == "node_offline"), None)
        for n in self.nodes.values():
            if not n.reachable():
                raise Abort(f"cannot run root commands on {n.name} over ssh")
        self.report.update({"members": [{"name": m["name"], "voter": m.get("voter"), "witness": m.get("witness")}
                                        for m in c["members"]],
                            "recover_after_secs": self.recover_after, "fence_after_secs": self.fence_after,
                            "node_offline_for_secs": self.offline_for})
        foreign = [v for v in items(self.survivor_get("/vms"))
                   if (v.get("status") or {}).get("node") == self.target_id
                   and not v["name"].startswith("fl-")]
        if foreign and not self.args.evacuate:
            raise Abort("the target runs VMs this run did not create: " + ", ".join(v["name"] for v in foreign)
                        + " — move them or pass --evacuate")
        dest = ids[self.survivors[0]]
        for v in foreign:
            log(f"evacuate {v['name']} to {self.survivors[0]}")
            self.call_ok("POST", f"/vms/{v['id']}/migrate", {"node": self.survivors[0]}, within=900)
            self.evacuated.append((v["id"], self.target))
            self.wait_until(f"{v['name']} on {self.survivors[0]}",
                            lambda v=v: (self.vm(v["id"]) or {}).get("status", {}).get("node") == dest, 120)
        # 앞 실행이 남긴 것(SIGKILL 등)
        self.nodes[self.target].root(self.heal_net_script() + "\n" + self.disk_teardown_script(), check=False)

    def create_vm(self, name, spec):
        self.call_ok("POST", "/vms", {"name": name, "spec": spec})
        vid = self.wait_until(f"VM {name}", lambda: (self.vm(name) or {}).get("id"), 60)
        self.vms[name] = vid
        return vid

    def ensure_vm_on_target(self, name, ha):
        """대상에서 도는 시험 VM(디스크 없음, 256 MiB). 없으면 만들고, 다른 노드에 있으면 옮기고, 꺼져 있으면 켠다."""
        if name not in self.vms:
            self.create_vm(name, {"cpu": {"cores": 1}, "machine": self.machine, "memory_mib": 256, "ha": ha, "node": self.target_id, "power": "running",
                                  "disks": [], "nics": []})
        vid = self.vms[name]

        def state():
            v = self.vm(vid) or {}
            return v.get("status", {}).get("phase"), v.get("status", {}).get("node")

        phase, node = self.wait_until(f"{name} settled", lambda: (lambda s: s if s[0] in (
            "running", "stopped", "failed") else None)(state()), 300)
        if phase != "running":
            self.call_ok("POST", f"/vms/{vid}/actions/start", within=300)
        elif node != self.target_id:
            self.call_ok("POST", f"/vms/{vid}/migrate", {"node": self.target}, within=600)
        self.wait_until(f"{name} running on {self.target}",
                        lambda: state() == ("running", self.target_id), 300)
        return vid

    # ---- 단언
    def check(self, out, key, ok, value=None, why=""):
        res = "pass" if ok is True else "skip" if ok is None else "fail"
        out["assertions"][key] = {"result": res, "value": value, "why": why}
        if res == "fail":
            self.failures += 1
        log(f"  {key}: {res} {value if value is not None else ''} {why}")

    def double_run(self, watchers, vm, t_from, t_to):
        """[t_from, t_to] 동안 두 노드에서 그 VM의 QEMU가 함께 보인 표본 시각들"""
        both = []
        a, b = watchers
        for (t, c) in a.samples:
            if t_from <= t <= t_to and c.get(vm, 0) > 0 and b.running_at(vm, t):
                both.append(t)
        return both

    # ---- 전원
    HOLD_DROPIN = "/etc/systemd/system/orbivisord.service.d/fl-hold.conf"
    HOLD_FILE = f"{FAULT_DIR}/hold"

    def hold_script(self, on):
        """`on`이면 다음 부팅에서 orbivisord가 뜨지 않게(오래 꺼진 노드 흉내), 아니면 풀고 띄운다."""
        if on:
            return (f"mkdir -p {FAULT_DIR} $(dirname {self.HOLD_DROPIN}); touch {self.HOLD_FILE}; "
                    f"printf '[Unit]\\nConditionPathExists=!{self.HOLD_FILE}\\n' > {self.HOLD_DROPIN}; "
                    "systemctl daemon-reload; sync")  # sysrq b는 sync하지 않는다 — 표시는 디스크에 있어야 한다
        return (f"rm -f {self.HOLD_FILE} {self.HOLD_DROPIN}; systemctl daemon-reload; "
                "systemctl is-active -q orbivisord || systemctl start orbivisord; true")

    def scenario_power(self, rnd):
        """홀수 회차: 재부팅 뒤 orbivisord를 `--power-down-secs` 동안 띄우지 않음(오래 꺼진 노드 — HA가 옮김).
        짝수 회차: 곧바로 돌아옴(실험실 노드는 16초쯤에 다시 뜬다 — `recover_after`보다 짧아 HA VM은 제자리에서 다시 켜진다)."""
        out = {"scenario": "power", "round": rnd, "metrics": {}, "assertions": {}}
        held = rnd % 2 == 1
        ha_id = self.ensure_vm_on_target(f"{self.prefix}-ha", True)
        plain_id = self.ensure_vm_on_target(f"{self.prefix}-plain", False)
        leader_before = self.cluster()["leader"]
        m = out["metrics"]
        m["target_was_leader"] = leader_before == self.target_id
        m["held_down_secs"] = self.args.power_down_secs if held else 0
        watchers = [QemuWatcher(self.nodes[self.target], [ha_id, plain_id]),
                    QemuWatcher(self.nodes[self.survivors[0]], [ha_id, plain_id])]
        for w in watchers:
            w.start()
        writer = Writer([self.apis[n] for n in self.survivors], f"{self.prefix}-p{rnd}")
        writer.start()
        time.sleep(3)
        log(f"power round {rnd}: sysrq b on {self.target} (leader: {m['target_was_leader']}, "
            f"orbivisord held down: {m['held_down_secs']}s)")
        if held:
            self.nodes[self.target].root(self.hold_script(True), timeout=20)
        self.nodes[self.target].root("echo 1 > /proc/sys/kernel/sysrq; "
                                     "systemd-run --quiet --on-active=1 sh -c 'echo b > /proc/sysrq-trigger'",
                                     timeout=10, check=False)
        t0 = now_ms() + 1000
        released = not held
        deadline = time.time() + 900
        while time.time() < deadline:
            el = now_ms() - t0
            c = self.cluster() or {}
            if m["target_was_leader"] and "new_leader_ms" not in m and c.get("leader") \
                    and c["leader"] != self.target_id:
                m["new_leader_ms"] = el
            v = (self.vm(ha_id) or {}).get("status", {})
            if "ha_running_elsewhere_ms" not in m and v.get("phase") == "running" and v.get("node") in self.survivor_ids:
                m["ha_running_elsewhere_ms"] = el
            target_online = any(mm["id"] == self.target_id and mm.get("online") for mm in c.get("members", []))
            if "offline_seen_ms" not in m and not target_online and el > 0:
                m["offline_seen_ms"] = el
            if "alert_firing_ms" not in m and self.alert_firing("node_offline", self.target_id):
                m["alert_firing_ms"] = el
            if not released and el >= self.args.power_down_secs * 1000 and self.nodes[self.target].reachable():
                m["booted_and_held_ms"] = el
                self.nodes[self.target].root(self.hold_script(False), timeout=60, check=False)
                released = True
                log(f"  released orbivisord on {self.target} after {el} ms")
            if released and "offline_seen_ms" in m and "back_ms" not in m and target_online \
                    and self.apis[self.target].get("/cluster", timeout=5) is not None:
                m["back_ms"] = el
                log(f"  {self.target} back after {el} ms")
            if "back_ms" in m and "alert_cleared_ms" not in m and "alert_firing_ms" in m \
                    and self.alert_firing("node_offline", self.target_id) is False:
                m["alert_cleared_ms"] = el
            if "back_ms" in m and "ha_running_after_back_ms" not in m and v.get("phase") == "running":
                m["ha_running_after_back_ms"] = el
                m["ha_node_after_back"] = self.target if v.get("node") == self.target_id else "survivor"
            done = "back_ms" in m and "ha_running_after_back_ms" in m and (
                "alert_firing_ms" not in m or "alert_cleared_ms" in m)
            if done or ("back_ms" in m and el - m["back_ms"] > 180_000):
                break
            time.sleep(1)
        if not released:
            self.nodes[self.target].root(self.hold_script(False), timeout=60, check=False)
        writer.stop.set()
        writer.join()
        m["writes_acknowledged"], m["writes_failed"] = len(writer.acked), writer.failed
        lost_survivor = missing_after(self.api(), writer.acked, 30)
        lost_target = missing_after(self.apis[self.target], writer.acked, 60) if "back_ms" in m else None
        m["lost_on_survivor"], m["lost_on_target"] = lost_survivor, lost_target
        time.sleep(10)
        t_end = now_ms()
        for w in watchers:
            w.close()
        both = self.double_run(watchers, ha_id, t0, t_end)
        pv = (self.vm(plain_id) or {}).get("status", {})
        m["plain_vm_after"] = {"phase": pv.get("phase"),
                               "node": self.target if pv.get("node") == self.target_id else pv.get("node"),
                               "last_error": pv.get("last_error")}
        offline_ms = m.get("back_ms", 0) - m.get("offline_seen_ms", 0)
        self.check(out, "P1_no_lost_writes", lost_survivor == 0 and lost_target == 0,
                   {"survivor": lost_survivor, "target": lost_target, "acked": len(writer.acked)})
        if m["target_was_leader"]:
            self.check(out, "P2_new_leader", m.get("new_leader_ms", 1e12) <= 30_000, m.get("new_leader_ms"))
        else:
            self.check(out, "P2_new_leader", None, why="target was not the leader")
        if held:
            lim = (self.recover_after + 60) * 1000
            self.check(out, "P3_ha_recovered", m.get("ha_running_elsewhere_ms", 1e12) <= lim,
                       m.get("ha_running_elsewhere_ms"), f"limit {lim} ms")
        else:
            self.check(out, "P3_ha_recovered", m.get("ha_running_after_back_ms", 1e12) - m.get("back_ms", 0)
                       <= 120_000, {"after_back_ms": m.get("ha_running_after_back_ms"),
                                    "node": m.get("ha_node_after_back")},
                       "target returned before recover_after: HA VM runs again (any node) within 120 s")
        if self.offline_for is not None and offline_ms > (self.offline_for + 15) * 1000:
            self.check(out, "P4_offline_alert",
                       m.get("alert_firing_ms", 1e12) - m.get("offline_seen_ms", 0) <= (self.offline_for + 30) * 1000
                       and "alert_cleared_ms" in m and m["alert_cleared_ms"] - m.get("back_ms", 0) <= 90_000,
                       {"firing": m.get("alert_firing_ms"), "cleared": m.get("alert_cleared_ms")})
        else:
            self.check(out, "P4_offline_alert", None,
                       why=f"offline {offline_ms} ms, shorter than the rule's for_secs + 15")
        self.check(out, "P5_target_back", m.get("back_ms", 1e12) <= 600_000 + m["held_down_secs"] * 1000,
                   m.get("back_ms"))
        self.check(out, "P6_no_double_run", not both, len(both))
        return out

    # ---- 망
    def heal_net_script(self):
        return f"nft delete table inet {FAULT_TABLE} 2>/dev/null; systemctl stop 'fl-heal-*.timer' 2>/dev/null; true"

    def scenario_net(self, rnd):
        out = {"scenario": "net", "round": rnd, "metrics": {}, "assertions": {}}
        ha_id = self.ensure_vm_on_target(f"{self.prefix}-ha", True)
        watchers = [QemuWatcher(self.nodes[self.target], [ha_id]),
                    QemuWatcher(self.nodes[self.survivors[0]], [ha_id])]
        for w in watchers:
            w.start()
        writer = Writer([self.apis[n] for n in self.survivors], f"{self.prefix}-n{rnd}")
        writer.start()
        time.sleep(3)
        cut = self.args.cut_secs
        hosts = ", ".join(self.member_hosts)
        unit = f"fl-heal-{self.run_id}-{rnd}"
        rules = (f"table inet {FAULT_TABLE} {{\n"
                 f" chain input {{ type filter hook input priority -300; ip saddr {{ {hosts} }} drop; }}\n"
                 f" chain output {{ type filter hook output priority -300; ip daddr {{ {hosts} }} drop; }}\n}}\n")
        log(f"net round {rnd}: cut {self.target} from {hosts} for {cut}s")
        self.nodes[self.target].root(
            f"systemd-run --quiet --unit {unit} --on-active={cut + 60} nft delete table inet {FAULT_TABLE}\n"
            f"nft -f - <<'EOF'\n{rules}EOF\n", timeout=20)
        t0 = now_ms()
        m = out["metrics"]
        # 끊긴 쪽에 쓰기 하나(거절돼야 한다 — 다시 이은 뒤에도 적용되지 않아야 한다)
        probe = f"{self.prefix}-n{rnd}-minority"
        result = {}

        def minority_write():
            time.sleep(5)
            t = now_ms()
            st, body = self.apis[self.target].call("POST", "/groups", {"name": probe, "spec": {
                "members": [], "external": [], "description": ""}}, timeout=30)
            result.update(status=st, ms=now_ms() - t, code=(body or {}).get("code") if isinstance(body, dict) else body)

        mw = threading.Thread(target=minority_write, daemon=True)
        mw.start()
        while now_ms() - t0 < cut * 1000:
            el = now_ms() - t0
            if "ha_stopped_on_target_ms" not in m and watchers[0].samples and watchers[0].samples[-1][0] > t0 \
                    and watchers[0].samples[-1][1].get(ha_id, 0) == 0:
                m["ha_stopped_on_target_ms"] = el
            v = (self.vm(ha_id) or {}).get("status", {})
            if "ha_running_elsewhere_ms" not in m and v.get("phase") == "running" and v.get("node") in self.survivor_ids:
                m["ha_running_elsewhere_ms"] = el
            if "alert_firing_ms" not in m and self.alert_firing("node_offline", self.target_id):
                m["alert_firing_ms"] = el
            time.sleep(1)
        self.nodes[self.target].root(f"nft delete table inet {FAULT_TABLE}; systemctl stop {unit}.timer "
                                     "2>/dev/null; true", timeout=20, check=False)
        t_heal = now_ms()
        m["cut_ms"] = t_heal - t0
        log("  healed")
        mw.join(40)
        m["minority_write"] = dict(result)
        writer.stop.set()
        writer.join()
        m["writes_acknowledged"], m["writes_failed"] = len(writer.acked), writer.failed
        caught = None
        deadline = time.time() + 120
        while time.time() < deadline:
            have = group_names(self.apis[self.target])
            if have is not None and all(n in have for n in writer.acked):
                caught = now_ms() - t_heal
                break
            time.sleep(1)
        m["caught_up_after_heal_ms"] = caught
        lost_survivor = missing_after(self.api(), writer.acked, 30)
        lost_target = missing_after(self.apis[self.target], writer.acked, 30)
        m["lost_on_survivor"], m["lost_on_target"] = lost_survivor, lost_target
        applied = [n for n, a in self.apis.items() if probe in (group_names(a) or set())]
        m["minority_write_applied_on"] = applied
        cleared = None
        deadline = time.time() + 120
        while time.time() < deadline and "alert_firing_ms" in m:
            if self.alert_firing("node_offline", self.target_id) is False:
                cleared = now_ms() - t_heal
                break
            time.sleep(2)
        m["alert_cleared_after_heal_ms"] = cleared
        time.sleep(10)
        v = (self.vm(ha_id) or {}).get("status", {})
        m["ha_after_heal"] = {"phase": v.get("phase"), "on_survivor": v.get("node") in self.survivor_ids}
        t_end = now_ms()
        for w in watchers:
            w.close()
        both = self.double_run(watchers, ha_id, t0, t_end)
        on_target_after = watchers[0].running_at(ha_id, t_end - 3000, slack=3000)
        self.check(out, "N1_no_lost_writes", lost_survivor == 0 and lost_target == 0,
                   {"survivor": lost_survivor, "target": lost_target, "acked": len(writer.acked)})
        self.check(out, "N2_minority_refused", result.get("status") == 503 and result.get("ms", 1e9) <= 15_000
                   and not applied, {"status": result.get("status"), "ms": result.get("ms"),
                                     "code": result.get("code"), "applied_on": applied})
        self.check(out, "N3_self_fenced", m.get("ha_stopped_on_target_ms", 1e12) <= (self.fence_after + 15) * 1000,
                   m.get("ha_stopped_on_target_ms"))
        self.check(out, "N4_ha_recovered", m.get("ha_running_elsewhere_ms", 1e12) <= (self.recover_after + 60) * 1000,
                   m.get("ha_running_elsewhere_ms"))
        self.check(out, "N5_no_double_run", not both, len(both))
        if self.offline_for is not None and cut > self.offline_for + 15:
            self.check(out, "N6_offline_alert", "alert_firing_ms" in m and cleared is not None,
                       {"firing": m.get("alert_firing_ms"), "cleared_after_heal": cleared})
        else:
            self.check(out, "N6_offline_alert", None, why="cut shorter than the rule's for_secs + 15")
        self.check(out, "N7_caught_up", caught is not None and caught <= 60_000
                   and m["ha_after_heal"]["on_survivor"] and m["ha_after_heal"]["phase"] == "running"
                   and on_target_after is False,
                   {"caught_ms": caught, "ha": m["ha_after_heal"], "qemu_on_target": on_target_after})
        return out

    # ---- HA 경우 표(계획 117): 장애 미리보기의 예측과 실제를 함께 잰다
    def cut_net(self, secs, tag):
        """대상을 다른 멤버와 `secs`초 끊고(풀기 타이머 예약) 끊은 시각(ms)을 돌려준다. 풀기는 `heal_net`."""
        hosts = ", ".join(self.member_hosts)
        unit = f"fl-heal-{self.run_id}-{tag}"
        rules = (f"table inet {FAULT_TABLE} {{\n"
                 f" chain input {{ type filter hook input priority -300; ip saddr {{ {hosts} }} drop; }}\n"
                 f" chain output {{ type filter hook output priority -300; ip daddr {{ {hosts} }} drop; }}\n}}\n")
        self.nodes[self.target].root(
            f"systemd-run --quiet --unit {unit} --on-active={secs + 60} nft delete table inet {FAULT_TABLE}\n"
            f"nft -f - <<'EOF'\n{rules}EOF\n", timeout=20)
        return now_ms(), unit

    def heal_net(self, unit):
        self.nodes[self.target].root(f"nft delete table inet {FAULT_TABLE}; systemctl stop {unit}.timer "
                                     "2>/dev/null; true", timeout=20, check=False)

    def preview(self, scenario):
        """`POST /ha/simulate`(살아 남는 노드에 묻는다). 옛 판이면 None."""
        st, body = self.api().call("POST", "/ha/simulate", {"scenario": scenario, "horizon_secs": 600}, timeout=60)
        if st != 200:
            log(f"  preview: {st} {body}")
            return None
        return body

    def lease_losses(self, since_ms):
        """대상의 `node-lease-lost` 기록 작업(초) — `since_ms` 뒤에 만든 것"""
        out = []
        for t in items(self.survivor_get("/tasks?limit=200", timeout=30)):
            op = (t.get("spec") or {}).get("op") or {}
            if op.get("kind") == "node-lease-lost" and t["spec"].get("target") == self.target_id \
                    and uuid_ms(t["id"]) >= since_ms - 1000:
                out.append(op.get("secs"))
        return out

    def ha_case(self, rnd, case, scenario, fault, settle):
        """경우 하나: 미리보기 → 장애(`fault()`가 돌려준 시각부터 잼) → `settle`초 동안 HA VM을 지켜 봄 → 실제 결과와 예측 비교."""
        out = {"scenario": case, "round": rnd, "metrics": {}, "assertions": {}}
        ha_id = self.ensure_vm_on_target(f"{self.prefix}-ha", True)
        name = f"{self.prefix}-ha"
        sim = self.preview(scenario)
        predicted = next((v for v in (sim or {}).get("vms", []) if v["name"] == name), None)
        out["preview"] = {"vm": predicted, "events": [e for e in (sim or {}).get("events", [])
                                                      if not e.get("vms") or name in e["vms"]]}
        watcher = QemuWatcher(self.nodes[self.target], [ha_id])
        watcher.start()
        time.sleep(3)
        t0 = fault()
        m = out["metrics"]
        stopped = None
        deadline = time.time() + settle
        while time.time() < deadline:
            el = now_ms() - t0
            last = watcher.samples[-1] if watcher.samples else None
            # 표본이 5초 넘게 없으면 노드가 내려간 것이다(재부팅·watchdog 재시작) — 그 VM의 QEMU도 없다.
            if last and stopped is None and now_ms() - last[0] > 5000 and not self.nodes[self.target].reachable():
                stopped = max(0, last[0] - t0)
                m["ha_stopped_on_target_ms"] = stopped
                m["target_went_down_ms"] = stopped
            if last and last[0] > t0:
                running_here = last[1].get(ha_id, 0) > 0
                if not running_here and stopped is None:
                    stopped = el
                    m["ha_stopped_on_target_ms"] = el
                # 멈춘 뒤의 표본만(노드가 내려가기 전 마지막 표본은 아직 돌던 때다)
                if running_here and stopped is not None and last[0] - t0 > stopped \
                        and "ha_restarted_on_target_ms" not in m:
                    m["ha_restarted_on_target_ms"] = el
            v = (self.vm(ha_id) or {}).get("status", {})
            if "ha_running_elsewhere_ms" not in m and v.get("phase") == "running" and v.get("node") in self.survivor_ids:
                m["ha_running_elsewhere_ms"] = el
            time.sleep(1)
        watcher.close()
        v = (self.vm(ha_id) or {}).get("status", {})
        actual = ("moved" if v.get("node") in self.survivor_ids and v.get("phase") == "running"
                  else "restarted" if "ha_restarted_on_target_ms" in m
                  else "unaffected" if stopped is None else "stopped")
        m["outcome"] = actual
        m["lease_losses"] = self.lease_losses(t0)
        tnode = self.survivor_get(f"/nodes/{self.target}") or {}
        m["unstable"] = (tnode.get("status") or {}).get("unstable")
        want = (predicted or {}).get("outcome")
        self.check(out, "H1_outcome_matches_preview", None if want is None else actual == want,
                   {"actual": actual, "preview": want})
        down = (m.get("ha_running_elsewhere_ms") or m.get("ha_restarted_on_target_ms") or 0) - (stopped or 0)
        m["down_ms"] = max(0, down) if stopped is not None else 0
        return out

    def flap_cut(self, secs, tag):
        """`secs`초 끊고 곧 돌아온다(풀기는 따로 도는 스레드 — 끊긴 동안에도 지켜 본다). 끊은 시각(ms)."""
        t0, unit = self.cut_net(secs, tag)
        threading.Thread(target=lambda: (time.sleep(secs), self.heal_net(unit)), daemon=True).start()
        return t0

    def scenario_flap_short(self, rnd):
        """#3: `fence_after`의 절반만 끊음 → 아무 일 없음, 리스 끊김 기록 하나"""
        secs = max(1, self.fence_after // 2 + 1)
        out = self.ha_case(rnd, "flap_short", {"kind": "link_cut", "node": self.target, "back_after_secs": secs},
                           lambda: self.flap_cut(secs, f"fs{rnd}"), secs + 30)
        self.check(out, "H2_lease_loss_recorded", len(out["metrics"]["lease_losses"]) >= 1,
                   out["metrics"]["lease_losses"])
        return out

    def scenario_flap_mid(self, rnd):
        """#4: `fence_after`와 `recover_after` 사이에 돌아옴 → 같은 노드에서 다시 켬(전원 끄기 펜싱이 없을 때)"""
        secs = (self.fence_after + self.recover_after) // 2
        return self.ha_case(rnd, "flap_mid", {"kind": "link_cut", "node": self.target, "back_after_secs": secs},
                            lambda: self.flap_cut(secs, f"fm{rnd}"), secs + 60)

    def scenario_pull_long(self, rnd):
        """#5: `recover_after` + 30초 끊음 → 다른 노드에서 켬, 돌아온 노드는 켜지 않음"""
        secs = self.recover_after + 30
        return self.ha_case(rnd, "pull_long", {"kind": "link_cut", "node": self.target, "back_after_secs": secs},
                            lambda: self.flap_cut(secs, f"pl{rnd}"), secs + 40)

    def scenario_flap_repeat(self, rnd):
        """#6: 짧은 끊김 셋(30초 간격) → 불안정 표시"""
        secs = max(1, self.fence_after // 2 + 1)
        scenario = {"kind": "flap", "node": self.target, "cut_secs": secs, "gap_secs": 30, "times": 3}

        def rest():
            for k in "bc":
                time.sleep(secs + 30)
                self.flap_cut(secs, f"fr{rnd}{k}")

        def fault():
            t0 = self.flap_cut(secs, f"fr{rnd}a")
            threading.Thread(target=rest, daemon=True).start()
            return t0

        out = self.ha_case(rnd, "flap_repeat", scenario, fault, 3 * secs + 60 + 40)
        self.check(out, "H3_unstable", out["metrics"]["unstable"] is not None,
                   {"losses": out["metrics"]["lease_losses"], "unstable": out["metrics"]["unstable"]})
        return out

    def scenario_reboot(self, rnd):
        """#7: 정상 재부팅(기본 conditional = freeze) → 돌아오면 같은 노드에서 켬"""
        def fault():
            t0 = now_ms()
            self.nodes[self.target].root("systemd-run --quiet --on-active=1 systemctl reboot", timeout=20, check=False)
            return t0

        out = self.ha_case(rnd, "reboot", {"kind": "shutdown", "node": self.target, "reboot": True}, fault, 300)
        self.wait_until(f"{self.target} back", lambda: self.nodes[self.target].reachable(), 300, every=5)
        return out

    def scenario_daemon_kill(self, rnd):
        """#8: orbivisord를 SIGKILL → systemd가 다시 띄우고 HA VM은 그대로"""
        def fault():
            t0 = now_ms()
            self.nodes[self.target].root("systemctl kill -s KILL orbivisord", timeout=20)
            return t0

        # wdmd 노드는 기한 + fire_timeout 안에 재시작된다(recover_after - fence_after - 2초) — 그 뒤 다시 뜰 때까지 지켜 본다.
        settle = self.recover_after - self.fence_after + 120 if self.wdmd else 45
        out = self.ha_case(rnd, "daemon_kill", {"kind": "daemon_kill", "node": self.target}, fault, settle)
        self.wait_until(f"{self.target} back", lambda: self.nodes[self.target].reachable(), 300, every=5)
        return out

    # ---- 디스크
    def disk_teardown_script(self):
        return (f"umount -l {FAULT_DIR}/pool 2>/dev/null; dmsetup remove --force {DM_NAME} 2>/dev/null; "
                f"for l in $(losetup -j {FAULT_DIR}/disk.img -O NAME -n 2>/dev/null); do losetup -d $l; done; "
                f"rm -f {FAULT_DIR}/disk.img; rmdir {FAULT_DIR}/pool 2>/dev/null; true")

    def dm_table(self, kind):
        return (f"S=$(blockdev --getsz $(cat {FAULT_DIR}/loop)); "
                f"echo \"0 $S {'linear $(cat ' + FAULT_DIR + '/loop) 0' if kind == 'linear' else 'error'}\"")

    def dm_switch(self, kind):
        self.nodes[self.target].root(
            f"T=$({self.dm_table(kind)}); dmsetup suspend --noflush {DM_NAME} && dmsetup reload {DM_NAME} "
            f"--table \"$T\" && dmsetup resume {DM_NAME}", timeout=30)

    def dev_errors(self):
        """커널이 결함 장치(dm-N)에 대해 남긴 오류 줄 수 — 오류가 실제로 장치에 닿았는지의 바깥 증거"""
        rc, outp = self.nodes[self.target].root(
            f"M=$(dmsetup info -c --noheadings -o minor {DM_NAME} 2>/dev/null | tr -d ' '); "
            f"[ -n \"$M\" ] && dmesg | grep -cE \"dm-$M([^0-9]|$)\" || echo 0", timeout=15, check=False)
        v = outp.strip().splitlines()[-1] if outp.strip() else ""
        return int(v) if v.isdigit() else None

    def data_mtime(self):
        """결함 풀의 qcow2 가운데 가장 늦게 고친 때(초) — 게스트가 데이터 디스크에 쓰고 있는지"""
        rc, outp = self.nodes[self.target].root(
            f"stat -c %Y {FAULT_DIR}/pool/*.qcow2 2>/dev/null | sort -n | tail -1; date +%s", timeout=15, check=False)
        vals = [int(x) for x in outp.split() if x.isdigit()]
        return (vals[0], vals[-1]) if len(vals) == 2 else (None, vals[-1] if vals else None)

    def guest_writing(self, since):
        """노드 시각 `since` 뒤로 데이터 디스크 파일이 고쳐졌다"""
        mtime, _ = self.data_mtime()
        return mtime is not None and mtime > since

    def prepare_disk(self):
        tgt = self.nodes[self.target]
        local = next(p for p in items(self.survivor_get("/storage-pools")) if p["name"] == self.args.boot_pool)
        local_path = self.local_path = local["spec"]["backend"]["path"]
        pool_name = f"{self.prefix}-pool"
        image = os.path.basename(self.args.image)
        log(f"disk: loop file + dm {DM_NAME} + xfs on {self.target}; boot image {image}")
        tgt.root(f"""set -e
mkdir -p {FAULT_DIR}/cache {FAULT_DIR}/pool
[ -s {FAULT_DIR}/cache/{image} ] || curl -sfL -m 600 -o {FAULT_DIR}/cache/{image}.part {shlex.quote(self.args.image)} \
  && mv -f {FAULT_DIR}/cache/{image}.part {FAULT_DIR}/cache/{image} 2>/dev/null || true
test -s {FAULT_DIR}/cache/{image}
truncate -s 1G {FAULT_DIR}/disk.img
losetup -f --show {FAULT_DIR}/disk.img > {FAULT_DIR}/loop
T=$({self.dm_table('linear')}); dmsetup create {DM_NAME} --table "$T"
mkfs.xfs -q /dev/mapper/{DM_NAME}
mount /dev/mapper/{DM_NAME} {FAULT_DIR}/pool
chown --reference={local_path} {FAULT_DIR}/pool; chmod --reference={local_path} {FAULT_DIR}/pool
chcon --reference={local_path} {FAULT_DIR}/pool 2>/dev/null || true
cp {FAULT_DIR}/cache/{image} {local_path}/import/{self.prefix}-boot.qcow2.part
mv {local_path}/import/{self.prefix}-boot.qcow2.part {local_path}/import/{self.prefix}-boot.qcow2
""", timeout=900)
        self.call_ok("POST", "/storage-pools", {"name": pool_name, "spec": {
            "backend": {"kind": "dir", "path": f"{FAULT_DIR}/pool"}, "nodes": [self.target_id], "shared": False}})
        self.pools.append(pool_name)
        self.fault_pool = pool_name
        # 가져오기 폴더 목록은 풀 확인(15초)마다 읽힌다
        self.wait_until("boot image in the import folder", lambda: any(
            f.get("name") == f"{self.prefix}-boot.qcow2" for f in items(self.api().get(
                f"/storage-pools/{self.args.boot_pool}/import-files") or [])), 120, every=3)
        boot = f"{self.prefix}-boot"
        self.call_ok("POST", "/volumes/import/pool-file", {"name": boot, "pool": self.args.boot_pool,
                                                            "source_pool": self.args.boot_pool,
                                                            "file": f"{self.prefix}-boot.qcow2",
                                                            "node": self.target}, within=600)
        self.volumes.append(boot)
        data = f"{self.prefix}-data"
        self.call_ok("POST", "/volumes", {"name": data, "spec": {"pool": pool_name, "size_bytes": DATA_DISK_BYTES,
                                                                 "format": "qcow2"}}, within=300)
        self.volumes.append(data)
        sectors = DATA_DISK_BYTES // 512
        # 게스트 안 쓰기 일꾼: OpenRC `local` 서비스의 스크립트(cloud-init의 bootcmd·runcmd에서 띄운 뒤로 미는 프로세스는
        # 서비스가 끝날 때 정리된다). busybox dd라 `conv=fsync`(쓸 때마다 flush — QEMU는 writeback 캐시라 flush가 있어야
        # 오류가 게스트·QEMU에 보인다).
        writer = (f"#!/bin/sh\nD=\nfor d in /sys/class/block/*; do [ \"$(cat $d/size)\" = {sectors} ] && D=/dev/${{d##*/}}; done\n"
                  "echo \"fl-writer on $D\" > /dev/kmsg\n"
                  "( i=0; while :; do i=$((i+1)); dd if=/dev/urandom of=$D bs=4096 count=1 seek=$((i % 1000)) "
                  "conv=notrunc,fsync 2>/dev/null; sleep 0.2; done ) </dev/null >/dev/null 2>&1 &\n")
        user_data = ("#cloud-config\nwrite_files:\n  - path: /etc/local.d/fl-writer.start\n    permissions: '0755'\n"
                     "    content: " + json.dumps(writer) + "\n"
                     "runcmd:\n  - [rc-update, add, local, default]\n  - [rc-service, local, restart]\n")
        name = f"{self.prefix}-disk"
        self.create_vm(name, {"cpu": {"cores": 1}, "machine": self.machine, "memory_mib": 512, "node": self.target_id, "power": "running", "nics": [],
                              "disks": [{"volume": boot, "bus": "virtio-blk", "boot_order": 1},
                                        {"volume": data, "bus": "virtio-blk"}],
                              "cloud_init": {"user_data": user_data}})
        log("disk: waiting for the guest to boot and write (TCG — minutes)")
        _, created = self.data_mtime()
        self.wait_until("guest writes on the data disk", lambda: self.guest_writing(created + 30), 900, every=10)
        self.disk_ready = True

    def scenario_disk(self, rnd):
        out = {"scenario": "disk", "round": rnd, "metrics": {}, "assertions": {}}
        if not self.disk_ready:
            self.prepare_disk()
        vm_id = self.vms[f"{self.prefix}-disk"]
        # 같은 노드의 다른 VM(결함 풀을 쓰지 않음)이 영향받지 않아야 한다
        other_id = self.ensure_vm_on_target(f"{self.prefix}-plain", False)
        m = out["metrics"]
        writer = Writer([self.apis[n] for n in self.survivors], f"{self.prefix}-d{rnd}")
        writer.start()
        e0 = self.dev_errors()
        log(f"disk round {rnd}: EIO on {DM_NAME} for {self.args.disk_fault_secs}s")
        self.dm_switch("error")
        t0 = now_ms()
        # 결함 풀에 볼륨 만들기 → 분명한 실패여야 한다
        vol = f"{self.prefix}-vol{rnd}"
        st, task = self.api().call("POST", "/volumes", {"name": vol, "spec": {
            "pool": self.fault_pool, "size_bytes": 64 * 1024 * 1024, "format": "qcow2"}}, timeout=30)
        task_result = {}

        def wait_vol():
            if st == 202 and isinstance(task, dict):
                s_, err = self.wait_task(task, 180)
                task_result.update(state=s_, error=err, ms=now_ms() - t0)
            else:
                task_result.update(state=f"http {st}", error=task, ms=now_ms() - t0)

        tv = threading.Thread(target=wait_vol, daemon=True)
        tv.start()
        while now_ms() - t0 < self.args.disk_fault_secs * 1000:
            el = now_ms() - t0
            v = (self.vm(vm_id) or {}).get("status", {})
            if "vm_error_shown_ms" not in m and v.get("last_error"):
                m["vm_error_shown_ms"] = el
                m["vm_error"] = v["last_error"]
            time.sleep(2)
        e1 = self.dev_errors()
        api_alive = self.apis[self.target].get("/cluster", timeout=10) is not None
        other_ok = (self.vm(other_id) or {}).get("status", {}).get("phase") == "running"
        phase_in_fault = (self.vm(vm_id) or {}).get("status", {}).get("phase")
        self.dm_switch("linear")
        t_heal = now_ms()
        log("  healed the device")
        tv.join(200)
        m["volume_on_failed_pool"] = dict(task_result)
        if task_result.get("state") == "succeeded":
            self.volumes.append(vol)
        # 장치가 돌아와도 XFS는 로그 쓰기 오류로 스스로 내려간다(shutdown) — 그러면 운영자 복구(VM 끄기 → 다시 마운트 →
        # 켜기)를 한다. 내려가지 않았으면 그대로 오류 글이 사라지고 게스트가 다시 쓰기를 기다린다.
        rc, _ = self.nodes[self.target].root(f"touch {FAULT_DIR}/pool/.probe && rm -f {FAULT_DIR}/pool/.probe",
                                             timeout=15, check=False)
        m["filesystem_shut_down"] = rc != 0
        _, heal_clock = self.data_mtime()
        if m["filesystem_shut_down"]:
            log("  XFS shut down — operator recovery: stop VM, remount, start VM")
            self.api().call("POST", f"/vms/{vm_id}/actions/stop?mode=force", timeout=30)
            self.wait_until("disk VM stopped", lambda: (self.vm(vm_id) or {}).get("status", {}).get(
                "phase") in ("stopped", "failed"), 180)
            self.nodes[self.target].root(f"umount {FAULT_DIR}/pool && mount /dev/mapper/{DM_NAME} {FAULT_DIR}/pool",
                                         timeout=120)
            self.call_ok("POST", f"/vms/{vm_id}/actions/start", within=300)
            _, heal_clock = self.data_mtime()
        recovered = None
        deadline = time.time() + 900
        while time.time() < deadline:
            v = (self.vm(vm_id) or {}).get("status", {})
            if v.get("phase") == "running" and not v.get("last_error") and self.guest_writing(heal_clock + 5):
                recovered = now_ms() - t_heal
                break
            time.sleep(5)
        m["recovered_ms"] = recovered
        writer.stop.set()
        writer.join()
        m.update(device_error_lines={"before": e0, "fault_end": e1},
                 writes_acknowledged=len(writer.acked), writes_failed=writer.failed,
                 disk_vm_phase_in_fault=phase_in_fault)
        self.check(out, "D1_errors_reached_device", None not in (e0, e1) and e1 > e0,
                   {"kernel_error_lines": (e1 - e0) if None not in (e0, e1) else None})
        self.check(out, "D2_vm_shows_disk_error", m.get("vm_error_shown_ms", 1e12) <= 45_000,
                   {"ms": m.get("vm_error_shown_ms"), "last_error": m.get("vm_error")})
        self.check(out, "D3_volume_task_fails_clearly", task_result.get("state") == "failed"
                   and bool(task_result.get("error")) and task_result.get("ms", 1e9) <= 120_000, task_result)
        self.check(out, "D4_daemon_and_cluster_fine", api_alive and other_ok and len(writer.acked) > 0
                   and phase_in_fault == "running", {"api": api_alive, "other_vm": other_ok,
                                                     "acked": len(writer.acked), "disk_vm_phase": phase_in_fault})
        self.check(out, "D5_recovers", recovered is not None,
                   {"ms": recovered, "operator_remount": m["filesystem_shut_down"]})
        return out

    # ---- 정리
    def cleanup(self):
        log("cleanup")
        tgt = self.nodes[self.target]
        if tgt.reachable():
            tgt.root(self.hold_script(False), check=False)
            tgt.root(self.heal_net_script(), check=False)
            tgt.root(f"dmsetup info {DM_NAME} >/dev/null 2>&1 && {{ T=$({self.dm_table('linear')}); dmsetup suspend "
                     f"--noflush {DM_NAME}; dmsetup reload {DM_NAME} --table \"$T\"; dmsetup resume {DM_NAME}; }}; true",
                     check=False)
        for name, vid in list(self.vms.items()):
            self.api().call("POST", f"/vms/{vid}/actions/stop?mode=force", timeout=30)
        for name, vid in list(self.vms.items()):
            try:
                self.wait_until(f"{name} stopped", lambda vid=vid: (self.vm(vid) or {}).get("status", {}).get(
                    "phase") in ("stopped", "failed", None), 180)
            except RuntimeError as e:
                log(f"  {e}")
            st, body = self.api().call("DELETE", f"/vms/{vid}", timeout=30)
            if st not in (200, 202, 204, 404):
                log(f"  cannot delete VM {name}: {st} {body}")
        if tgt.reachable():  # XFS가 내려가 있으면 볼륨을 지울 수 있게 다시 마운트한다(VM은 위에서 껐다)
            tgt.root(f"mountpoint -q {FAULT_DIR}/pool && ! touch {FAULT_DIR}/pool/.probe 2>/dev/null && "
                     f"umount {FAULT_DIR}/pool && mount /dev/mapper/{DM_NAME} {FAULT_DIR}/pool; "
                     f"rm -f {FAULT_DIR}/pool/.probe; true", timeout=120, check=False)
        for vol in self.volumes:
            for _ in range(30):
                st, body = self.api().call("DELETE", f"/volumes/{vol}", timeout=30)
                if st in (200, 202, 204, 404):
                    break
                time.sleep(3)
            else:
                log(f"  cannot delete volume {vol}: {st} {body}")
        for pool in self.pools:
            for _ in range(40):  # 볼륨 지우기는 Task라 풀이 잠깐 더 쓰인다
                st, body = self.api().call("DELETE", f"/storage-pools/{pool}", timeout=30)
                if st in (200, 202, 204, 404):
                    break
                time.sleep(3)
            else:
                log(f"  cannot delete pool {pool}: {st} {body}")
        if tgt.reachable():
            tgt.root(self.disk_teardown_script() + f"; rm -f {FAULT_DIR}/loop; "
                     f"rm -f {getattr(self, 'local_path', '/nonexistent')}/import/{self.prefix}-boot.qcow2*; true", check=False)
        for _ in range(100):  # 목록은 한 번에 다 오지 않는다 — 남은 것이 없을 때까지
            mine = [g["name"] for g in items(self.api().get("/groups", timeout=60))
                    if g["name"].startswith(self.prefix)]
            if not mine:
                break
            for name in mine:
                self.api().call("DELETE", f"/groups/{name}", timeout=10)
        for vid, node in self.evacuated:
            log(f"  move {vid} back to {node}")
            st, body = self.api().call("POST", f"/vms/{vid}/migrate", {"node": node}, timeout=30)
            if st == 202:
                self.wait_task(body, 900)
            else:
                log(f"  cannot move {vid} back: {st} {body}")


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--api", action="append", required=True, help="NODE=https://host:port (each node)")
    p.add_argument("--ssh-config")
    p.add_argument("--insecure", action="store_true", help="do not verify the API certificate (tunnels)")
    p.add_argument("--user", default="admin")
    p.add_argument("--password-file")
    p.add_argument("--sudo-password-file")
    p.add_argument("--target", required=True)
    p.add_argument("--scenarios", default="power,net,disk")
    p.add_argument("--rounds", type=int, default=2)
    p.add_argument("--cut-secs", type=int, default=90)
    p.add_argument("--disk-fault-secs", type=int, default=60)
    p.add_argument("--power-down-secs", type=int, default=180,
                   help="odd power rounds keep orbivisord down this long after the reboot")
    p.add_argument("--evacuate", action="store_true")
    p.add_argument("--image", default=DEFAULT_IMAGE, help="cloud-init qcow2 for the disk VM")
    p.add_argument("--boot-pool", default="local")
    p.add_argument("--machine", default="virt", help="machine type of the test VMs (virt on aarch64, q35 on x86)")
    p.add_argument("--report", default="fault-lab.json")
    args = p.parse_args()
    try:
        run = Run(args)
    except Abort as e:
        log(f"error: {e}")
        return 2

    def on_signal(sig, _frame):
        raise KeyboardInterrupt(f"signal {sig}")

    signal.signal(signal.SIGTERM, on_signal)
    code = 0
    try:
        run.prepare()
        for scen in [x for x in args.scenarios.split(",") if x.strip()]:
            for rnd in range(1, args.rounds + 1):
                fn = getattr(run, f"scenario_{scen.strip()}")
                try:
                    res = fn(rnd)
                except Exception as e:  # 한 회차가 실패해도 기록하고 이어 간다
                    log(f"{scen} round {rnd} error: {e}")
                    res = {"scenario": scen, "round": rnd, "error": str(e), "assertions": {}}
                    run.failures += 1
                run.report["scenarios"].append(res)
                with open(args.report, "w") as f:
                    json.dump(run.report, f, indent=2)
        code = 1 if run.failures else 0
    except Abort as e:
        log(f"error: {e}")
        code = 2
    except KeyboardInterrupt as e:
        log(f"interrupted: {e}")
        code = 130
    finally:
        try:
            run.cleanup()
        except Exception as e:
            log(f"cleanup error: {e}")
            code = code or 1
        run.report["finished_at"] = now_ms()
        run.report["failures"] = run.failures
        with open(args.report, "w") as f:
            json.dump(run.report, f, indent=2)
        log(f"report {args.report}: {run.failures} failed assertion(s)")
    return code


if __name__ == "__main__":
    sys.exit(main())
