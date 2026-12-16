#!/usr/bin/env python3
"""Orbivisor 공개 백업 API 예제 클라이언트 (계획 113 — docs/guide/backup-api.md).

표준 라이브러리만 쓴다. 바깥 백업 소프트웨어가 할 일을 그대로 보인다:

  backup  VM의 디스크를 디렉터리에 raw 파일로 받는다. 같은 디렉터리에 앞 백업이 있으면 그 체크포인트에서
          바뀐 구역만 받아 덮어쓴다(증분). 다 받으면 commit해 다음 체크포인트를 남긴다.
  restore 디렉터리의 raw 파일 하나를 볼륨에 쓴다(볼륨을 쓰는 VM은 꺼져 있어야 한다). 0인 구역은 zero로 보낸다.

  export ORBIVISOR_URL=https://vip:8006 ORBIVISOR_TOKEN=... ORBIVISOR_CA=/path/ca.pem
  backup-api-client.py backup web01 ./bk/web01
  backup-api-client.py restore ./bk/web01/disk0.raw restored-root
  backup-api-client.py --self-test

디렉터리에는 disk<i>.raw와 state.json(마지막 체크포인트·디스크 크기)이 남는다.
"""

import argparse
import json
import os
import ssl
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

CHUNK = 16 << 20  # 한 요청 바이트(서버 한도 64 MiB)
EXTENT_PAGE = 1 << 30


class ApiError(Exception):
    def __init__(self, status, body):
        super().__init__(f"HTTP {status}: {body}")
        self.status = status
        self.body = body


def context():
    ca = os.environ.get("ORBIVISOR_CA")
    if os.environ.get("ORBIVISOR_INSECURE") == "1":
        ctx = ssl.create_default_context()
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        return ctx
    return ssl.create_default_context(cafile=ca) if ca else ssl.create_default_context()


def request(method, url, headers=None, body=None, want_json=True):
    req = urllib.request.Request(url, method=method, headers=headers or {}, data=body)
    try:
        with urllib.request.urlopen(req, context=context(), timeout=300) as r:
            data = r.read()
            if not want_json:
                return data
            return json.loads(data) if data else None
    except urllib.error.HTTPError as e:
        text = e.read().decode(errors="replace")
        try:
            text = json.loads(text)
        except ValueError:
            pass
        raise ApiError(e.code, text) from None


class Control:
    """제어 평면(평소 인증)"""

    def __init__(self, base, token):
        self.base = base.rstrip("/") + "/api/v1"
        self.headers = {"authorization": f"Bearer {token}", "content-type": "application/json"}

    def call(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        return request(method, self.base + path, self.headers, data)

    def wait(self, sid, states, timeout=600):
        until = time.time() + timeout
        while time.time() < until:
            s = self.call("GET", f"/backup-sessions/{sid}")
            if s["state"] in states:
                return s
            if s["state"] == "failed":
                raise RuntimeError(f"session {sid} failed: {s.get('error')}")
            time.sleep(0.5)
        raise TimeoutError(f"session {sid} did not reach {states}")


class Data:
    """데이터 평면(세션 노드, 티켓)"""

    def __init__(self, url, ticket):
        self.url = url
        self.headers = {"x-backup-ticket": ticket}

    def info(self):
        return request("GET", self.url, self.headers)

    def extents(self, disk, kind, size):
        out, offset = [], 0
        while offset is not None and offset < size:
            q = urllib.parse.urlencode({"kind": kind, "offset": offset, "length": EXTENT_PAGE})
            page = request("GET", f"{self.url}/disks/{disk}/extents?{q}", self.headers)
            out.extend((e["offset"], e["length"]) for e in page["extents"])
            offset = page.get("next")
        return out

    def read(self, disk, offset, length):
        h = dict(self.headers, range=f"bytes={offset}-{offset + length - 1}")
        return request("GET", f"{self.url}/disks/{disk}", h, want_json=False)

    def write(self, disk, offset, data):
        h = dict(self.headers)
        h["content-range"] = f"bytes {offset}-{offset + len(data) - 1}/*"
        h["content-type"] = "application/octet-stream"
        request("PUT", f"{self.url}/disks/{disk}", h, data)

    def zero(self, disk, offset, length):
        h = dict(self.headers, **{"content-type": "application/json"})
        body = json.dumps({"offset": offset, "length": length}).encode()
        request("POST", f"{self.url}/disks/{disk}/zero", h, body)

    def finish(self, commit):
        h = dict(self.headers, **{"content-type": "application/json"})
        request("POST", f"{self.url}/finish", h, json.dumps({"commit": commit}).encode())


def split(ranges, chunk=CHUNK):
    """구역을 한 요청 크기로 자른다."""
    for off, length in ranges:
        at = off
        while at < off + length:
            n = min(chunk, off + length - at)
            yield at, n
            at += n


def zero_runs(data, base, min_run=64 << 10):
    """`data`에서 0인 구간(`min_run` 이상)과 데이터 구간을 (offset, length, is_zero)로."""
    out, i, n = [], 0, len(data)
    while i < n:
        j = i
        if data[i] == 0:
            while j < n and data[j] == 0:
                j += 1
            if j - i >= min_run:
                out.append((base + i, j - i, True))
                i = j
                continue
        j = i + 1
        while j < n and not (data[j] == 0 and data[j : j + min_run] == bytes(min(min_run, n - j))):
            j += 1
        out.append((base + i, j - i, False))
        i = j
    return out


def open_session(ctl, path, body):
    opened = ctl.call("POST", path, body)
    ctl.wait(opened["id"], ("ready",))
    data_url = os.environ.get("ORBIVISOR_DATA_URL_OVERRIDE") or opened["data_url"]
    return opened, Data(data_url, opened["ticket"])


def backup(ctl, vm, out):
    os.makedirs(out, exist_ok=True)
    state_file = os.path.join(out, "state.json")
    state = json.load(open(state_file)) if os.path.exists(state_file) else {}
    body = {"since": state["checkpoint"]} if state.get("checkpoint") else {}
    opened, d = open_session(ctl, f"/vms/{urllib.parse.quote(vm)}/backup-sessions", body)
    commit = False
    try:
        info = d.info()
        if info.get("warning"):
            print("warning:", info["warning"], file=sys.stderr)
        incremental = info["incremental"] and state.get("sizes") == [x["size"] for x in info["disks"]]
        if body and not incremental:
            print("full backup:", info.get("full_reason") or "disks changed", file=sys.stderr)
        moved = 0
        for disk in info["disks"]:
            i, size = disk["index"], disk["size"]
            path = os.path.join(out, f"disk{i}.raw")
            kind = "changed" if incremental else "allocated"
            ranges = d.extents(i, kind, size)
            # 전체 백업은 새 파일(truncate가 만든 구멍 = 할당되지 않은 0 구역), 증분은 앞 파일에 덮어쓴다.
            mode = "r+b" if incremental and os.path.exists(path) else "wb"
            with open(path, mode) as f:
                f.truncate(size)
                for off, n in split(ranges):
                    f.seek(off)
                    f.write(d.read(i, off, n))
                    moved += n
            print(f"disk{i} ({disk['volume']}): {kind} {sum(n for _, n in ranges)} bytes")
        commit = True
        state = {"checkpoint": info.get("checkpoint"), "sizes": [x["size"] for x in info["disks"]],
                 "session": opened["id"], "vm": vm}
    finally:
        d.finish(commit)
    s = ctl.wait(opened["id"], ("committed", "aborted"))
    if commit:
        state["checkpoint"] = s.get("checkpoint")
        json.dump(state, open(state_file, "w"), indent=2)
        print(f"done: {moved} bytes, next checkpoint {state['checkpoint']}")


def restore(ctl, path, volume):
    opened, d = open_session(ctl, f"/volumes/{urllib.parse.quote(volume)}/restore-sessions", {})
    commit = False
    try:
        size = d.info()["disks"][0]["size"]
        total = os.path.getsize(path)
        if total > size:
            raise SystemExit(f"{path} has {total} bytes but the volume has {size}")
        with open(path, "rb") as f:
            at = 0
            while at < total:
                buf = f.read(min(CHUNK, total - at))
                for off, n, is_zero in zero_runs(buf, at):
                    if is_zero:
                        d.zero(0, off, n)
                    else:
                        d.write(0, off, buf[off - at : off - at + n])
                at += len(buf)
        if total < size:
            d.zero(0, total, size - total)
        commit = True
    finally:
        d.finish(commit)
    ctl.wait(opened["id"], ("committed", "aborted"))
    print(f"restored {total} bytes to volume {volume}")


def self_test():
    assert list(split([(0, 10), (20, 5)], chunk=4)) == [(0, 4), (4, 4), (8, 2), (20, 4), (24, 1)]
    data = b"ab" + bytes(10) + b"c"
    assert zero_runs(data, 100, min_run=4) == [(100, 2, False), (102, 10, True), (112, 1, False)]
    assert zero_runs(bytes(8), 0, min_run=4) == [(0, 8, True)]
    assert zero_runs(b"x", 0, min_run=4) == [(0, 1, False)]
    print("self-test ok")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--self-test", action="store_true")
    sub = p.add_subparsers(dest="cmd")
    b = sub.add_parser("backup")
    b.add_argument("vm")
    b.add_argument("dir")
    r = sub.add_parser("restore")
    r.add_argument("file")
    r.add_argument("volume")
    args = p.parse_args()
    if args.self_test:
        return self_test()
    if not args.cmd:
        p.error("choose backup or restore")
    ctl = Control(os.environ["ORBIVISOR_URL"], os.environ["ORBIVISOR_TOKEN"])
    if args.cmd == "backup":
        backup(ctl, args.vm, args.dir)
    else:
        restore(ctl, args.file, args.volume)


if __name__ == "__main__":
    main()
