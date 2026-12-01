#!/usr/bin/env python3
"""가짜 Redfish BMC(계획 82 §7.7 — 실험실·부하 시험용, 표준 라이브러리만).

노드 하나의 BMC처럼 시스템·섀시·전원 공급 장치·팬·온도·메모리 요약·저장 장치·이벤트 기록을 내보낸다. 옛 스키마
(`Chassis/1/Power`·`Thermal`)와 새 스키마(`PowerSubsystem`·`ThermalSubsystem`)를 고를 수 있다. Basic 인증을 요구하고
요청 수를 센다(`GET /_stats` — 인증 없음).

쓰는 법:
  scripts/fake-redfish.py [--port 8443] [--user monitor] [--password pw] [--schema old|new] [--tls]
  --tls면 openssl로 자체 서명 인증서를 만들어 HTTPS로 띄운다(orbivisord 설정은 insecure: true).

상태 바꾸기(인증 없음):
  curl -X POST localhost:8443/_scenario -d '{"psu2": "absent"}'      # absent | fail | ok
  curl -X POST localhost:8443/_scenario -d '{"fan3": "fail"}'        # fail | ok
  curl -X POST localhost:8443/_scenario -d '{"temp": 98}'            # CPU1 온도(°C, 95 이상 위험)
  curl -X POST localhost:8443/_scenario -d '{"log": "PSU2 lost AC", "severity": "Critical"}'
  curl -X POST localhost:8443/_scenario -d '{"raid": "degraded"}'    # degraded | ok
  curl -X POST localhost:8443/_scenario -d '{"schema": "new"}'
  curl -X POST localhost:8443/_scenario -d '{"down": true}'          # 모든 Redfish 요청에 503
  curl -X POST localhost:8443/_scenario -d '{"reset": true}'         # 처음 상태로
  curl localhost:8443/_stats                                          # {"requests": N, "paths": {...}}
"""

import argparse
import base64
import json
import os
import ssl
import subprocess
import sys
import tempfile
import threading
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOCK = threading.Lock()


def fresh_state(schema):
    return {
        "schema": schema,
        "psu": {"1": "ok", "2": "ok"},
        "fans": {"1": "ok", "2": "ok", "3": "ok"},
        "temp": 45,
        "raid": "ok",
        "logs": [],
        "down": False,
    }


STATE = {}
STATS = {"requests": 0, "paths": {}}


def status(health, state="Enabled"):
    return {"State": state, "Health": health}


def psu_health(v):
    return {"ok": "OK", "fail": "Critical", "absent": None}[v]


def worst(healths):
    order = {"OK": 0, "Warning": 1, "Critical": 2}
    hs = [h for h in healths if h]
    return max(hs, key=lambda h: order[h]) if hs else "OK"


def redundancy_ok(s):
    return all(v == "ok" for v in s["psu"].values())


def temp_health(s):
    return "Critical" if s["temp"] >= 95 else ("Warning" if s["temp"] >= 85 else "OK")


def rollup(s):
    hs = [psu_health(v) or "Critical" for v in s["psu"].values()]
    hs += ["Critical" if v == "fail" else "OK" for v in s["fans"].values()]
    hs.append(temp_health(s))
    hs.append("Warning" if s["raid"] == "degraded" else "OK")
    return worst(hs)


def psu_member(i, v):
    st = status(psu_health(v) or "OK", "Absent" if v == "absent" else "Enabled")
    if v == "absent":
        st.pop("Health")
    return {"MemberId": i, "Name": f"PSU{i}", "Status": st, "PowerInputWatts": 0 if v != "ok" else 180}


def fan_member(i, v):
    return {
        "MemberId": i,
        "Name": f"Fan{i}",
        "Reading": 0 if v == "fail" else 5800 + int(i) * 20,
        "ReadingUnits": "RPM",
        "Status": status("Critical" if v == "fail" else "OK"),
    }


def document(path, s):
    """경로의 JSON(없으면 None)"""
    base = "/redfish/v1"
    sysp = f"{base}/Systems/1"
    ch = f"{base}/Chassis/1"
    if path in (base, base + "/"):
        return {"@odata.id": base, "Systems": {"@odata.id": f"{base}/Systems"}, "Chassis": {"@odata.id": f"{base}/Chassis"}}
    if path == f"{base}/Systems":
        return {"Members": [{"@odata.id": sysp}]}
    if path == sysp:
        return {
            "@odata.id": sysp,
            "Id": "1",
            "PowerState": "On",
            "Status": {"State": "Enabled", "Health": rollup(s), "HealthRollup": rollup(s)},
            "MemorySummary": {"TotalSystemMemoryGiB": 256, "Status": {"Health": "OK", "HealthRollup": "OK"}},
            "Links": {"Chassis": [{"@odata.id": ch}]},
            "LogServices": {"@odata.id": f"{sysp}/LogServices"},
            "Storage": {"@odata.id": f"{sysp}/Storage"},
        }
    if path == f"{sysp}/Storage":
        return {"Members": [{"@odata.id": f"{sysp}/Storage/RAID.Integrated.1"}]}
    if path == f"{sysp}/Storage/RAID.Integrated.1":
        h = "Warning" if s["raid"] == "degraded" else "OK"
        return {"Id": "RAID.Integrated.1", "Name": "PERC H755", "Status": {"State": "Enabled", "Health": h, "HealthRollup": h}}
    if path == f"{sysp}/LogServices":
        return {"Members": [{"@odata.id": f"{sysp}/LogServices/Sel"}]}
    if path == f"{sysp}/LogServices/Sel":
        return {"Id": "Sel", "Entries": {"@odata.id": f"{sysp}/LogServices/Sel/Entries"}}
    if path == f"{sysp}/LogServices/Sel/Entries":
        return {"Members": list(reversed(s["logs"]))}
    if path == f"{base}/Chassis":
        return {"Members": [{"@odata.id": ch}]}
    if path == ch:
        return {"@odata.id": ch, "Id": "1", "Status": {"State": "Enabled", "Health": rollup(s), "HealthRollup": rollup(s)}}
    if s["schema"] == "old":
        if path == f"{ch}/Power":
            red = "OK" if redundancy_ok(s) else "Critical"
            return {
                "PowerSupplies": [psu_member(i, v) for i, v in sorted(s["psu"].items())],
                "Redundancy": [{"MemberId": "0", "Mode": "N+1", "Status": status(red)}],
            }
        if path == f"{ch}/Thermal":
            return {
                "Fans": [fan_member(i, v) for i, v in sorted(s["fans"].items())],
                "Temperatures": [
                    {"MemberId": "0", "Name": "CPU1 Temp", "ReadingCelsius": s["temp"], "Status": status(temp_health(s))},
                    {"MemberId": "1", "Name": "Inlet Temp", "ReadingCelsius": 24, "Status": status("OK")},
                ],
            }
        return None
    # 새 스키마
    if path == f"{ch}/PowerSubsystem":
        red = "OK" if redundancy_ok(s) else "Critical"
        return {
            "Status": {"State": "Enabled", "HealthRollup": worst([psu_health(v) or "Critical" for v in s["psu"].values()])},
            "PowerSupplies": {"@odata.id": f"{ch}/PowerSubsystem/PowerSupplies"},
            "PowerSupplyRedundancy": [{"RedundancyType": "Failover", "MinNeededInGroup": 1, "Status": status(red)}],
        }
    if path == f"{ch}/PowerSubsystem/PowerSupplies":
        return {"Members": [{"@odata.id": f"{ch}/PowerSubsystem/PowerSupplies/{i}"} for i in sorted(s["psu"])]}
    for i, v in s["psu"].items():
        if path == f"{ch}/PowerSubsystem/PowerSupplies/{i}":
            m = psu_member(i, v)
            m["Id"] = m.pop("MemberId")
            return m
    if path == f"{ch}/ThermalSubsystem":
        return {
            "Status": {"State": "Enabled", "HealthRollup": worst(["Critical" if v == "fail" else "OK" for v in s["fans"].values()] + [temp_health(s)])},
            "Fans": {"@odata.id": f"{ch}/ThermalSubsystem/Fans"},
            "ThermalMetrics": {"@odata.id": f"{ch}/ThermalSubsystem/ThermalMetrics"},
        }
    if path == f"{ch}/ThermalSubsystem/Fans":
        return {"Members": [{"@odata.id": f"{ch}/ThermalSubsystem/Fans/{i}"} for i in sorted(s["fans"])]}
    for i, v in s["fans"].items():
        if path == f"{ch}/ThermalSubsystem/Fans/{i}":
            f = fan_member(i, v)
            return {"Id": i, "Name": f["Name"], "Status": f["Status"], "SpeedPercent": {"SpeedRPM": f["Reading"]}}
    if path == f"{ch}/ThermalSubsystem/ThermalMetrics":
        return {
            "TemperatureReadingsCelsius": [
                {"DataSourceUri": f"{ch}/Sensors/CPU1Temp", "DeviceName": "CPU1 Temp", "Reading": s["temp"]},
                {"DataSourceUri": f"{ch}/Sensors/InletTemp", "DeviceName": "Inlet Temp", "Reading": 24},
            ]
        }
    return None


class Handler(BaseHTTPRequestHandler):
    server_version = "FakeRedfish/1.0"

    def log_message(self, fmt, *args):
        if self.server.verbose:
            sys.stderr.write("%s %s\n" % (self.address_string(), fmt % args))

    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n) or b"{}")

    def do_GET(self):
        path = self.path.split("?")[0].rstrip("/") or "/"
        if path == "/_stats":
            with LOCK:
                return self.reply(200, STATS)
        with LOCK:
            STATS["requests"] += 1
            STATS["paths"][path] = STATS["paths"].get(path, 0) + 1
            s = json.loads(json.dumps(STATE))
        if self.headers.get("Authorization") != self.server.auth:
            return self.reply(401, {"error": "unauthorized"})
        if s["down"]:
            return self.reply(503, {"error": "busy"})
        doc = document(path, s)
        if doc is None:
            return self.reply(404, {"error": "not found"})
        return self.reply(200, doc)

    def do_POST(self):
        path = self.path.split("?")[0]
        if path == "/_stats/reset":
            with LOCK:
                STATS["requests"] = 0
                STATS["paths"] = {}
            return self.reply(200, STATS)
        if path != "/_scenario":
            return self.reply(405, {"error": "read only"})
        change = self.body()
        with LOCK:
            if change.get("reset"):
                STATE.clear()
                STATE.update(fresh_state(self.server.schema))
            for k in ("psu1", "psu2"):
                if k in change:
                    STATE["psu"][k[-1]] = change[k]
            for k in ("fan1", "fan2", "fan3"):
                if k in change:
                    STATE["fans"][k[-1]] = change[k]
            for k in ("temp", "raid", "schema", "down"):
                if k in change:
                    STATE[k] = change[k]
            if "log" in change:
                n = len(STATE["logs"]) + 1
                STATE["logs"].append({
                    "Id": str(n),
                    "Created": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                    "Severity": change.get("severity", "Critical"),
                    "Message": change["log"],
                })
            out = json.loads(json.dumps(STATE))
        return self.reply(200, out)


def self_signed(dir):
    key, cert = os.path.join(dir, "key.pem"), os.path.join(dir, "cert.pem")
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=fake-redfish",
         "-keyout", key, "-out", cert],
        check=True, capture_output=True,
    )
    return cert, key


def main():
    p = argparse.ArgumentParser(description="fake Redfish BMC for Orbivisor hardware tests")
    p.add_argument("--host", default="0.0.0.0")
    p.add_argument("--port", type=int, default=8443)
    p.add_argument("--user", default="monitor")
    p.add_argument("--password", default="pw")
    p.add_argument("--schema", choices=["old", "new"], default="old")
    p.add_argument("--tls", action="store_true", help="HTTPS with a self-signed certificate (needs openssl)")
    p.add_argument("--verbose", action="store_true")
    a = p.parse_args()
    STATE.update(fresh_state(a.schema))
    server = ThreadingHTTPServer((a.host, a.port), Handler)
    server.auth = "Basic " + base64.b64encode(f"{a.user}:{a.password}".encode()).decode()
    server.schema = a.schema
    server.verbose = a.verbose
    scheme = "http"
    if a.tls:
        cert, key = self_signed(tempfile.mkdtemp(prefix="fake-redfish-"))
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        scheme = "https"
    print(f"fake redfish on {scheme}://{a.host}:{server.server_address[1]} (schema {a.schema})", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
