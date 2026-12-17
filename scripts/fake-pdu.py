#!/usr/bin/env python3
"""실험실 가짜 스마트 PDU(계획 123). 표준 라이브러리만 쓴다.

snmp-pass  net-snmp snmpd의 pass_persist 처리기: APC PowerNet-MIB rPDU2 콘센트 표(번호·이름·W·0.1 kWh·켜짐)와 장치 입력 W를
           흉내 낸다. 진짜 snmpd가 SNMPv3 USM(SHA-256·AES)을 맡으므로 Orbivisor의 SNMP 클라이언트와 net-snmp의 상호 운용을 본다.
           snmpd.conf 예:
             createUser orbi-ro SHA-256 "authpass1" AES "privpass1"
             rouser orbi-ro priv .1
             createUser orbi-rw SHA-256 "authpass2" AES "privpass2"
             rwuser orbi-rw priv .1.3.6.1.4.1.318
             sysObjectID .1.3.6.1.4.1.318.1.3.4.6
             pass_persist .1.3.6.1.4.1.318.1.1.26 /usr/bin/python3 /opt/fake-pdu/fake-pdu.py snmp-pass
redfish    HTTPS Redfish 랙 PDU(`/redfish/v1/PowerEquipment/RackPDUs/1/Outlets`, `$expand`, `#Outlet.PowerControl`). 인증서·키는
           인자로, 계정 비밀번호는 환경 변수 FAKE_PDU_PASSWORD로(명령 인자에 두지 않는다).
             FAKE_PDU_PASSWORD=… python3 fake-pdu.py redfish --port 8443 --cert c.pem --key k.pem --user pdu-ro

콘센트 W는 기준값 ± 5 % 흔들림, 에너지는 W를 시간으로 적분해 쌓는다. 꺼진 콘센트는 0 W.
"""

import argparse
import base64
import json
import os
import random
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# 콘센트 번호 → 기준 W(0이면 빈 콘센트)
BASE_W = {1: 118.0, 2: 96.0, 3: 140.0, 4: 0.0, 5: 0.0, 6: 0.0, 7: 0.0, 8: 0.0}


class Outlets:
    def __init__(self):
        self.lock = threading.Lock()
        self.on = {n: True for n in BASE_W}
        self.wh = {n: 50_000.0 + 1000.0 * n for n in BASE_W}
        self.watts = {n: 0.0 for n in BASE_W}
        self.at = time.monotonic()
        self.tick()

    def tick(self):
        with self.lock:
            now = time.monotonic()
            dt = now - self.at
            self.at = now
            for n, base in BASE_W.items():
                w = base * random.uniform(0.95, 1.05) if self.on[n] and base > 0 else 0.0
                self.wh[n] += self.watts[n] * dt / 3600.0
                self.watts[n] = w

    def switch(self, n, on):
        with self.lock:
            self.on[n] = on


# ---------------------------------------------------------------------------------------------------------------------
# snmp-pass

APC = ".1.3.6.1.4.1.318.1.1.26"
METERED = APC + ".9.4.3.1"
STATUS = APC + ".9.2.3.1"
CONTROL = APC + ".9.2.4.1"
DEVICE_POWER = APC + ".4.3.1.5.1"


def oid_key(oid):
    return tuple(int(p) for p in oid.strip(".").split(".") if p)


def table(o):
    """지금 값: OID → (형식, 값)"""
    o.tick()
    rows = {}
    with o.lock:
        for n in BASE_W:
            rows[f"{METERED}.3.{n}"] = ("string", f"outlet-{n}")
            rows[f"{METERED}.4.{n}"] = ("integer", str(n))
            rows[f"{METERED}.7.{n}"] = ("integer", str(round(o.watts[n])))
            rows[f"{METERED}.11.{n}"] = ("integer", str(int(o.wh[n] // 100)))
            rows[f"{STATUS}.4.{n}"] = ("integer", str(n))
            rows[f"{STATUS}.5.{n}"] = ("integer", "2" if o.on[n] else "1")
            rows[f"{CONTROL}.4.{n}"] = ("integer", str(n))
            rows[f"{CONTROL}.5.{n}"] = ("integer", "2" if o.on[n] else "1")
        total = sum(o.watts.values())
    rows[DEVICE_POWER] = ("integer", str(round(total / 10)))
    return dict(sorted(rows.items(), key=lambda kv: oid_key(kv[0])))


def snmp_pass():
    o = Outlets()
    out = sys.stdout
    while True:
        line = sys.stdin.readline()
        if not line:
            return
        cmd = line.strip()
        if cmd == "PING":
            out.write("PONG\n")
        elif cmd in ("get", "getnext"):
            oid = sys.stdin.readline().strip()
            rows = table(o)
            found = None
            if cmd == "get":
                if oid in rows:
                    found = oid
            else:
                key = oid_key(oid)
                found = next((k for k in rows if oid_key(k) > key), None)
            if found is None:
                out.write("NONE\n")
            else:
                kind, value = rows[found]
                out.write(f"{found}\n{kind}\n{value}\n")
        elif cmd == "set":
            oid = sys.stdin.readline().strip()
            value = sys.stdin.readline().strip().split()
            key = oid_key(oid)
            control = oid_key(CONTROL + ".5")
            if key[: len(control)] == control and len(key) == len(control) + 1 and value[-1] in ("1", "2"):
                n = key[-1]
                if n in BASE_W:
                    o.switch(n, value[-1] == "1")
                    out.write("DONE\n")
                else:
                    out.write("no-such-name\n")
            else:
                out.write("not-writable\n")
        else:
            out.write("NONE\n")
        out.flush()


# ---------------------------------------------------------------------------------------------------------------------
# redfish

ROOT = "/redfish/v1/PowerEquipment/RackPDUs"


def outlet_json(o, n):
    return {
        "@odata.id": f"{ROOT}/1/Outlets/OUTLET{n}",
        "Id": f"OUTLET{n}",
        "Name": f"Outlet {n}",
        "PowerState": "On" if o.on[n] else "Off",
        "PowerWatts": {"Reading": round(o.watts[n], 1)},
        "EnergykWh": {"Reading": round(o.wh[n] / 1000.0, 3)},
    }


def redfish(args):
    password = os.environ.get("FAKE_PDU_PASSWORD")
    if not password:
        sys.exit("set FAKE_PDU_PASSWORD")
    want = "Basic " + base64.b64encode(f"{args.user}:{password}".encode()).decode()
    o = Outlets()

    class Handler(BaseHTTPRequestHandler):
        def send(self, status, body=None):
            data = b"" if body is None else json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def authorized(self):
            if self.headers.get("Authorization") == want:
                return True
            self.send(401, {"error": "unauthorized"})
            return False

        def do_GET(self):
            if not self.authorized():
                return
            o.tick()
            path = self.path.split("?")[0].rstrip("/")
            with o.lock:
                if path == ROOT:
                    return self.send(200, {"Members": [{"@odata.id": f"{ROOT}/1"}]})
                if path == f"{ROOT}/1":
                    return self.send(200, {"Id": "1", "Model": "FakeRack Redfish 1.0"})
                if path == f"{ROOT}/1/Outlets":
                    members = [outlet_json(o, n) for n in BASE_W]
                    if "$expand" not in self.path:
                        members = [{"@odata.id": m["@odata.id"]} for m in members]
                    return self.send(200, {"Members": members})
                if path == f"{ROOT}/1/Mains":
                    return self.send(200, {"Members": [{"Id": "AC1", "PowerWatts": {"Reading": round(sum(o.watts.values()), 1)}}]})
                for n in BASE_W:
                    if path == f"{ROOT}/1/Outlets/OUTLET{n}":
                        return self.send(200, outlet_json(o, n))
            self.send(404, {"error": "not found"})

        def do_POST(self):
            if not self.authorized():
                return
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(min(length, 4096)) or b"{}")
            for n in BASE_W:
                if self.path == f"{ROOT}/1/Outlets/OUTLET{n}/Actions/Outlet.PowerControl":
                    state = body.get("PowerState")
                    if state not in ("On", "Off"):
                        return self.send(400, {"error": "PowerState"})
                    o.switch(n, state == "On")
                    print(f"outlet {n} {state}", flush=True)
                    return self.send(204)
            self.send(404, {"error": "not found"})

        def log_message(self, fmt, *a):
            pass

    server = ThreadingHTTPServer(("0.0.0.0", args.port), Handler)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(args.cert, args.key)
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    print(f"fake Redfish PDU on :{args.port}", flush=True)
    server.serve_forever()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="mode", required=True)
    sub.add_parser("snmp-pass")
    r = sub.add_parser("redfish")
    r.add_argument("--port", type=int, default=8443)
    r.add_argument("--cert", required=True)
    r.add_argument("--key", required=True)
    r.add_argument("--user", default="pdu-ro")
    args = p.parse_args()
    if args.mode == "snmp-pass":
        snmp_pass()
    else:
        redfish(args)


if __name__ == "__main__":
    main()
