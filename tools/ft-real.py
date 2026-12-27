#!/usr/bin/env python3
"""두 노드 실물의 무중단 이중화 시험(계획 177 Task 9).

  ft-real.py up            두 노드에 시험 폴더, 이름공간, vxlan을 만든다
  ft-real.py run [고를 것]  vCPU 1·2 x (primary secondary cut reboot) x 3번. 예: run 1:cut:1
  ft-real.py down          만든 것을 모두 치운다

노드의 Orbivisor, VM, 방화벽, 브리지는 건드리지 않는다. 손님 망(ftg0)과 두 QEMU 사이의 망(ftl0)은 저마다 vxlan이다.
환경: FT_SSH_CONFIG(호스트 svc01·svc02), FT_SUDO_PW(파일), FT_PAYLOAD(qemu_ft·qemu-ft/·guest/가 든 폴더), FT_OUT(결과 폴더)
"""
import concurrent.futures as cf, json, os, queue, subprocess, sys, threading, time, uuid

NODES = ["svc01", "svc02"]
ADDR = ["192.168.0.181", "192.168.0.182"]
BASE = "/home/admin/ftr"
PORT = 14789
SSH = ["ssh", "-F", os.environ["FT_SSH_CONFIG"]]
PW = open(os.environ["FT_SUDO_PW"], "rb").read().rstrip(b"\n") + b"\n"
KINDS = ["primary", "secondary", "cut", "reboot"]
MORE = ["idle", "reboot-primary"]  # 고를 때만: 말이 없던 손님이 넘어간 뒤 새 연결, 손님이 재부팅한 뒤 주를 죽임


def root(n, script, check=True):
    p = subprocess.run(SSH + [NODES[n], "sudo -S -p '' bash -s"], input=PW + script.encode(), capture_output=True, timeout=120)
    if check and p.returncode:
        raise RuntimeError(f"{NODES[n]}: {p.stderr.decode()[-2000:]}")
    return p.stdout.decode()


def both(f):
    with cf.ThreadPoolExecutor(2) as ex:
        return list(ex.map(f, [0, 1]))


def lane_up(n, lane):
    ns, me, peer = f"ftr{lane}", ADDR[n], ADDR[1 - n]
    vx = lambda dev, vni: (f"ip link add {dev}{lane} type vxlan id {vni} local {me} remote {peer} dstport {PORT} dev enp0s1\n"
                           f"ip link set {dev}{lane} netns {ns} name {dev}0\n")
    client = f"ip -n {ns} addr add 10.9.0.2/24 dev oplft0\n" if n == 0 else ""
    return (f"ip netns add {ns}\n" + vx("ftg", 17700 + lane) + vx("ftl", 17710 + lane) +
            f"ip -n {ns} link set lo up\n"
            f"ip -n {ns} link add oplft0 type bridge vlan_filtering 1\n"
            f"ip -n {ns} link set oplft0 address 02:00:00:00:0{lane}:0{n + 1}\n"
            f"ip -n {ns} link set ftg0 master oplft0\n{client}"
            f"ip -n {ns} addr add 10.9.1.{n + 1}/24 dev ftl0\n"
            f"for d in oplft0 ftg0 ftl0; do ip -n {ns} link set $d up; done\n")


def up():
    pay = os.environ["FT_PAYLOAD"]
    def send(n):
        tar = subprocess.Popen(["tar", "--no-xattrs", "-C", pay, "-cz", "."], stdout=subprocess.PIPE)
        subprocess.run(SSH + [NODES[n], f"mkdir {BASE} && tar -C {BASE} -xz"], stdin=tar.stdout, check=True, timeout=120)
    both(send)
    both(lambda n: root(n, "set -e\n" + lane_up(n, 1) + lane_up(n, 2)))
    for lane in (1, 2):
        print(lane, root(0, f"ip netns exec ftr{lane} ping -c2 -W2 10.9.1.2 | tail -2"))


def down():
    # 이 시험이 만든 것만: 우리 폴더의 QEMU와 에이전트, 이름공간 둘(vxlan도 함께 사라진다), 폴더
    print(both(lambda n: root(n, f"pkill -9 -f '{BASE}/' ; sleep 0.5; ip netns del ftr1; ip netns del ftr2; rm -rf {BASE}; ip netns list; ls -d {BASE}; pgrep -af {BASE}/", False)))


def fresh(lane):
    """시험마다 같은 MAC을 쓴다. 지난 시험이 남긴 것과 브리지가 외운 자리를 지운다."""
    ns = f"ftr{lane}"
    both(lambda n: root(n, f"""pkill -9 -f 'guest=ft-it.*{BASE}/{lane}/'
        for t in $(ip -n {ns} -o link | grep -oE '\\bop[0-9a-f]{{10}}n[01]\\b'); do ip -n {ns} link del $t; done
        bridge -n {ns} fdb flush dev ftg0 master dynamic; true"""))


class Agent:
    def __init__(self, n, lane, cores, vm):
        d = f"{BASE}/{lane}"
        env = (f"FT_REAL_DIR={d} FT_REAL_NODE={n} FT_REAL_CORES={cores} FT_REAL_VM={vm} FT_REAL_CERTS={BASE}/certs/{n} "
               f"ORBIVISOR_TEST_FT_GUEST={BASE}/guest")
        # /opt는 이 프로세스의 마운트 이름공간에서만 바뀐다.
        inner = (f"rm -rf {d}; mount -t tmpfs tmpfs /opt && mkdir -p /opt/orbivisor/qemu-ft && "
                 f"mount --bind {BASE}/qemu-ft /opt/orbivisor/qemu-ft && exec env {env} {BASE}/qemu_ft --ignored --exact real_agent --nocapture 2>&1")
        cmd = f"sudo -S -p '' ip netns exec ftr{lane} unshare -m bash -c '{inner}'"
        self.n, self.lines, self.log = n, queue.Queue(), []
        self.p = subprocess.Popen(SSH + [NODES[n], cmd], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        threading.Thread(target=self.read, daemon=True).start()
        self.p.stdin.write(PW); self.p.stdin.flush()
        self.answer(30)

    def read(self):
        for raw in self.p.stdout:
            line = raw.decode(errors="replace").rstrip("\n")
            self.log.append(f"{time.time():.3f} {line}")
            # 시험 틀이 앞에 붙이는 말 뒤에 올 수도 있다
            at = max(line.find("= "), line.find("! ")) if line.startswith("test real_agent") else 0
            line = line[max(at, 0):]
            if line.startswith(("= ", "! ")):
                self.lines.put(line)
        self.lines.put("! agent ended: " + " | ".join(self.log[-6:]))

    def answer(self, limit):
        line = self.lines.get(timeout=limit)
        if line.startswith("! "):
            raise RuntimeError(f"{NODES[self.n]}: {line}")
        return line[2:].split(" ", 1) + [""]

    def ask(self, cmd, limit=90):
        self.p.stdin.write((cmd + "\n").encode()); self.p.stdin.flush()
        ms, text = self.answer(limit)[:2]
        return int(ms), text.strip()

    def count(self):
        w = self.ask("count")[1].split()
        return (w[0], int(w[1])) if len(w) == 2 else ("", 0)

    def moves(self, by, limit=60):
        boot, start = self.count()
        end = time.time() + limit
        while True:
            now, n = self.count()
            assert not boot or now == boot, "손님이 다시 켜짐"
            if n >= start + by:
                return
            assert time.time() < end, f"{NODES[self.n]}의 손님이 {n}에서 멈춤"
            time.sleep(0.1)

    def close(self):
        try:
            self.p.stdin.close(); self.p.wait(20)
        except Exception:
            self.p.kill()


def scenario(lane, cores, kind, turn):
    vm = str(uuid.uuid4())
    out = {"cores": cores, "kind": kind, "turn": turn}
    fresh(lane)
    with cf.ThreadPoolExecutor(2) as ex:
        a, b = ex.map(lambda n: Agent(n, lane, cores, vm), [0, 1])
    try:
        a.ask("boot"); a.moves(5)
        links = b.ask("secondary")[1]
        out["protect_ms"] = a.ask("protect " + links, 120)[0]
        b.moves(10)
        a.ask("client"); time.sleep(5)
        for x in (a, b):
            assert x.ask("progress")[1].startswith("true false"), "짝으로 돌지 않음"
        assert b.ask("frames")[1] == "0", "보조가 말함"
        boot, _ = a.count()
        loser = None
        if kind == "primary":
            a.ask("kill"); time.sleep(1.5)
            out["take_over_ms"] = b.ask("take_over")[0]; win = b
        elif kind == "idle":
            a.ask("finish"); time.sleep(3)
            a.ask("kill"); time.sleep(1.5)
            out["take_over_ms"] = b.ask("take_over")[0]; win = b
            out["connect_ms"] = a.ask("client")[0]; time.sleep(1)
            assert out["connect_ms"] < 1000, "넘어간 뒤 새 연결이 늦음"
        elif kind == "secondary":
            b.ask("kill"); time.sleep(1.0)
            a.ask("close"); out["take_over_ms"] = a.ask("take_over")[0]; win = a
        elif kind == "cut":
            a.ask("link down"); time.sleep(1.0)
            a.ask("close"); before = a.ask("frames")[1]; time.sleep(0.5)
            out["take_over_ms"] = b.ask("take_over")[0]; win, loser = b, a
        else:
            a.ask("finish")  # 시험 손님은 연결을 하나씩 받는다
            a.ask("reboot"); end = time.time() + 60
            while a.count()[0] in ("", boot):
                assert time.time() < end, "손님이 다시 켜지지 않음"
                time.sleep(0.2)
            boot = a.count()[0]; a.moves(40)
            out["after_reboot"] = [a.ask("progress")[1], b.ask("progress")[1]]
            out["secondary_boot_same"] = b.count()[0] == boot
            out["secondary_frames"] = int(b.ask("frames")[1])
            out["secondary_oops"] = int(root(1, f"cat {BASE}/{lane}/state/vm/*/serial.log | grep -c 'Internal error'", False))
            assert out["secondary_frames"] == 0, "보조가 말함"
            if kind == "reboot":
                assert out["secondary_boot_same"] and not out["secondary_oops"], "보조의 손님이 주와 다름"
                b.ask("stop"); a.ask("close"); a.ask("take_over"); win = a
            else:
                a.ask("kill"); time.sleep(1.5)
                b.ask("take_over"); win = b
                b.moves(10, 15)
        out["merge_ms"] = win.ask("merge", 120)[0]
        win.moves(25 if kind == "cut" else 10)
        assert win.count()[0] == boot, "이긴 손님이 다시 켜짐"
        if loser:
            out["loser_frames"] = int(loser.ask("frames")[1]) - int(before)
            assert "Some" in loser.ask("status")[1], "진 쪽이 이미 죽어 있어 끊김을 보지 못함"
            assert out["loser_frames"] == 0, "진 쪽이 말함"
            loser.ask("stop"); loser.ask("link up")
        if not kind.startswith("reboot"):
            n, worst = a.ask("finish")[1].split()
            out.update(replies=int(n), worst_ms=int(worst))
        win.ask("pause")
        now, n = win.count()
        missing = win.ask(f"missing {now} {n}")[1]
        out.update(written=n, missing=int(missing.split()[0]))
        assert out["missing"] == 0, f"빠진 쓰기 {missing}"
        out["ok"] = True
    except Exception as e:
        out.update(ok=False, why=f"{type(e).__name__}: {e}")
    name = f"{cores}-{kind}-{turn}"
    path = os.path.join(os.environ["FT_OUT"], name)
    for x in (a, b):
        x.close()
        open(f"{path}.{NODES[x.n]}.log", "w").write("\n".join(x.log))
    for n in (0, 1):
        open(f"{path}.{NODES[n]}.colo", "w").write(root(n, f"cat {BASE}/{lane}/colo.log 2>/dev/null; true", False))
        if not out["ok"]:
            open(f"{path}.{NODES[n]}.serial", "w").write(root(n, f"tail -c 20000 {BASE}/{lane}/state/vm/*/serial.log {BASE}/{lane}/state/vm/*/qemu.log; true", False))
    print(json.dumps(out, ensure_ascii=False), flush=True)
    return out


def main():
    if sys.argv[1] in ("up", "down"):
        return globals()[sys.argv[1]]()
    picks = [p.split(":") for p in sys.argv[2:]]
    want = [(c, k, t) for t in (1, 2, 3) for k in KINDS + (MORE if picks else []) for c in (1, 2)]
    if picks:
        want = [w for w in want if any(str(w[0]) == p[0] and w[1] == p[1] and str(w[2]) == p[2] for p in picks)]
    lanes = int(os.environ.get("FT_LANES", "2"))
    # 길마다 vCPU 수가 하나다
    with cf.ThreadPoolExecutor(lanes) as ex:
        runs = ex.map(lambda i: [scenario(i + 1, *w) for w in want if lanes == 1 or w[0] == i + 1], range(lanes))
        done = [r for lane in runs for r in lane]
    json.dump(done, open(os.path.join(os.environ["FT_OUT"], "result.json"), "w"), ensure_ascii=False, indent=1)
    good = sum(r["ok"] for r in done)
    print(f"{good}/{len(done)}")
    sys.exit(good != len(done))


main()
