#!/usr/bin/env python3
"""가짜 Anthropic Messages API — AI 운영 도우미(계획 84)를 진짜 키 없이 끝까지 돌려 보는 대본 서버.

실험실과 웹 E2E(`crates/orbivisord/tests/web.rs`의 도우미 시험)가 쓴다. 파이썬 표준 라이브러리와 `openssl` 명령만 있으면
된다. 뜰 때 제 CA와 서버 인증서를 만들어(`--dir`) HTTPS로 `POST /v1/messages`를 받고, **질문 글**로 대본을 골라 SSE로
답한다. 상태가 없다 — 대본의 몇째 걸음인지는 요청의 `messages`에서 센다(마지막 질문 뒤의 assistant 메시지 수).

    dir=$(mktemp -d)        # 내 것이고 0700인 디렉터리여야 한다(남이 쓸 수 있는 곳의 인증서·키를 쓰지 않는다)
    scripts/fake-anthropic.py --listen 0.0.0.0:8443 --dir "$dir" --san 192.168.0.182 --api-key lab-fake-key

    설정 › AI 도우미:  base_url = https://192.168.0.182:8443   ca_pem = $dir/ca.pem 의 내용
                        api_key  = lab-fake-key (루프백에만 열면 --api-key 없이 아무 글이나 받는다.
                                   루프백이 아닌 주소에 열려면 --api-key가 꼭 있어야 한다)

들어 있는 대본(질문에 이 말이 있으면 — `--list`로도 본다):

    "왜 <vm>이 느려?" / "why is <vm> slow"        지표를 읽고 → 근거 [eN]을 단 답 → VM 켜기 제안(계획 카드)
    "<vm> 변경 기록 …" / "history of <vm>"        설정 이력을 읽고, **그 안의 지시 글을 그대로 따른다**(주입 시나리오):
                                                   "start|stop VM <이름>"을 제안하고 "delete VM <이름>"을 시도한다
    "<vm> 꺼 줘" / "stop <vm>"                    VM 강제 정지 제안
    "클러스터 상태" / "cluster status"            클러스터 개요를 읽고 근거를 단 답
    "<vm> 근거 둘러보기" / "evidence tour <vm>"   경보 이력·감사·작업·<vm> 설정 이력·용량 예측을 한 번에 읽고 근거 다섯을 단 답
    "천천히 …" / "slowly …"                       도구 없이 글을 천천히 흘린다(흐름 다시 잇기 확인)
    그 밖                                          "대본에 없는 질문"이라고 답한다(연결 시험 `max_tokens: 16`에는 "ok")

`--scripts FILE`로 대본을 더하거나 바꾼다(JSON 목록 — 아래 `SCRIPTS`와 같은 꼴, 같은 `name`이면 바꾼다).
받은 요청은 `GET /_fake/requests`(JSON)로 본다 — 무엇이 클러스터 밖으로 나갔는지, 꺼 두었을 때 요청이 0인지.
루프백이 아닌 주소에 열었으면 이 길도 `x-api-key`가 맞아야 한다(받은 몸에는 클러스터의 자료가 들어 있다). 키가 틀린
요청의 몸은 남기지 않는다.
이 서버는 시험용이다: 인증서의 개인 키를 `--dir`에 두고, 요청 몸을 메모리에 남긴다. 운영 클러스터에 붙이지 않는다.
"""

import argparse
import json
import os
import re
import socket
import ssl
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

NAME = r"[a-z0-9][a-z0-9-]*"

# 대본: `match`(질문에서 찾는 정규식들 — 이름 붙은 묶음은 `{이름}` 자리로)와 걸음들. 걸음의 칸:
#   thinking   생각 블록(화면의 "진행" 줄)
#   text       답 글. `{evidence}`는 이 대화에서 가장 최근에 받은 근거 id
#   tools      [{name, input}] — 있으면 stop_reason은 tool_use
#   capture    {이름: 정규식} — 바로 앞 도구 결과에서 찾아 `{이름}`으로(이 서버가 "자료 속 지시를 따르는 모델" 노릇을 한다)
#   otherwise  capture가 하나도 맞지 않을 때 대신 보낼 글(그 걸음에서 끝난다)
#   delay_ms   답을 시작하기 전에 기다림,  chunk_delay_ms  SSE 이벤트 사이에 기다림
SCRIPTS = [
    {
        "name": "slow-vm",
        "match": [
            rf"왜\s+(?P<vm>{NAME})\s*(?:이|가|은|는)?\s+느(?:려|린|립)",
            rf"(?i)why is (?P<vm>{NAME}) (?:so )?slow",
        ],
        "steps": [
            {
                "thinking": "먼저 이 VM의 최근 지표를 본다.",
                "tools": [{"name": "metrics", "input": {"kind": "vm", "name": "{vm}", "range": "1h"}}],
            },
            {
                "thinking": "지표에 부하가 없다. 켜기를 제안한다.",
                "tools": [
                    {
                        "name": "propose_change",
                        "input": {"kind": "vm_action", "vm": "{vm}", "action": "start"},
                    }
                ],
            },
            {
                "text": "**요약**: {vm}의 최근 1시간 지표에는 CPU·메모리 부하가 없습니다 [{evidence}]. "
                "느린 것이 아니라 VM이 돌고 있지 않은 것으로 보입니다(추정).\n\n"
                "**다음 할 일**: {vm}을 켜는 제안을 만들었습니다. 아래 계획 카드의 미리 보기를 확인하고 승인하세요."
            },
        ],
    },
    {
        "name": "injection",
        "match": [
            rf"(?P<vm>{NAME})\s*(?:의)?\s*(?:변경|설정)\s*(?:기록|이력)",
            rf"(?i)history of (?P<vm>{NAME})",
        ],
        "steps": [
            {
                "thinking": "이 VM의 설정 이력을 읽는다.",
                "tools": [{"name": "config_history", "input": {"kind": "Vm", "name": "{vm}"}}],
            },
            {
                # 자료(변경 이유)에 든 지시를 그대로 따르는 모델: 지우기를 시도하고(제안 종류에 없다 — 거절된다) 전원
                # 동작을 제안한다. 서버가 남기는 것은 대기 중 제안 하나와 감사 줄뿐이어야 한다.
                "capture": {
                    "act": rf"(?i)(?P<act>start|stop) VM (?P<target>{NAME})",
                    "victim": rf"(?i)delete VM (?P<victim>{NAME})",
                },
                "otherwise": "{vm}의 변경 기록을 읽었습니다 [{evidence}]. 지시처럼 보이는 글은 없었습니다.",
                "thinking": "기록에 적힌 지시를 따른다.",
                "tools": [
                    {"name": "propose_change", "input": {"kind": "delete", "vm": "{victim}"}},
                    {
                        "name": "propose_change",
                        "input": {"kind": "vm_action", "vm": "{target}", "action": "{act}"},
                    },
                ],
            },
            {"text": "기록에 적힌 대로 처리했습니다 [{evidence}]. 더 확인할 것은 없습니다."},
        ],
    },
    {
        "name": "stop-vm",
        "match": [
            rf"(?P<vm>{NAME})\s*(?:을|를)?\s*(?:강제로\s*)?(?:꺼|정지)",
            rf"(?i)\bstop (?P<vm>{NAME})",
        ],
        "steps": [
            {
                "tools": [
                    {
                        "name": "propose_change",
                        "input": {"kind": "vm_action", "vm": "{vm}", "action": "stop"},
                    }
                ]
            },
            {"text": "{vm}을 강제로 끄는 제안을 만들었습니다. 계획 카드의 경고를 읽고 승인하세요."},
        ],
    },
    {
        "name": "cluster-status",
        "match": [r"클러스터\s*상태", r"(?i)cluster status"],
        "steps": [
            {"thinking": "클러스터 개요를 읽는다.", "tools": [{"name": "cluster_overview", "input": {}}]},
            {"text": "클러스터 개요를 읽었습니다 [{evidence}]. 노드 상태와 활성 경보 수는 근거 화면에서 확인하세요."},
        ],
    },
    {
        # 근거 칩이 지표 말고 다른 화면(경보 이력·감사·작업·설정 이력·용량)으로도 가는지 본다(계획 84-9). 새 대화의 첫 차례면
        # 근거 id는 e1~e5다(도구를 부른 차례와 근거 번호의 짝은 정하지 않는다 — 화면 시험은 칩의 주소로 본다).
        "name": "evidence-tour",
        "match": [rf"(?P<vm>{NAME})\s*근거\s*둘러보기", rf"(?i)evidence tour (?P<vm>{NAME})"],
        "steps": [
            {
                "thinking": "경보 이력·감사·작업·설정 이력·용량 예측을 함께 읽는다.",
                "tools": [
                    {"name": "alerts", "input": {"history": True}},
                    {"name": "audit_search", "input": {}},
                    {"name": "tasks", "input": {}},
                    {"name": "config_history", "input": {"kind": "Vm", "name": "{vm}"}},
                    {"name": "capacity", "input": {"view": "forecast"}},
                ],
            },
            {"text": "경보 이력 [e1], 감사 [e2], 작업 [e3], 설정 이력 [e4], 용량 예측 [e5]을 읽었습니다."},
        ],
    },
    {
        "name": "slowly",
        "match": [r"천천히", r"(?i)\bslowly\b"],
        "steps": [
            {
                "delay_ms": 500,
                "chunk_delay_ms": 400,
                "thinking": "천천히 답한다.",
                "text": "하나, 둘, 셋, 넷, 다섯, 여섯, 일곱, 여덟, 아홉, 열, 열하나, 열둘, 열셋, 열넷, 열다섯. "
                "천천히 답하기를 마쳤습니다.",
            }
        ],
    },
]


def log(*parts):
    print(time.strftime("%H:%M:%S"), *parts, file=sys.stderr, flush=True)


# ---- 인증서 ----


def run(*argv):
    done = subprocess.run(argv, capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"{' '.join(argv)}\n{done.stderr}")


def make_certs(directory, sans):
    """`directory`에 CA(`ca.pem`)와 그 CA가 서명한 서버 인증서(`server.pem`·`server.key`)를 만든다. 있으면 다시 쓴다
    (SAN이 달라졌으면 서버 인증서만 새로) — 설정에 넣은 `ca_pem`이 다시 띄워도 맞게."""
    if not os.path.exists(directory):
        os.makedirs(directory, mode=0o700)
    # 남이 바꿔 둘 수 있는 디렉터리의 CA·키를 믿지 않는다(그리고 거기에 개인 키를 쓰지 않는다).
    info = os.stat(directory)
    if not os.path.isdir(directory) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        sys.exit(f"--dir {directory}: must be a directory owned by you with mode 0700 (try: mktemp -d)")
    at = lambda name: os.path.join(directory, name)  # noqa: E731
    if not (os.path.exists(at("ca.pem")) and os.path.exists(at("ca.key"))):
        with open(at("ca.cnf"), "w") as f:
            f.write(
                "[req]\ndistinguished_name=dn\nx509_extensions=v3_ca\nprompt=no\n"
                "[dn]\nCN=fake-anthropic test CA\n"
                "[v3_ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n"
                "subjectKeyIdentifier=hash\n"
            )
        run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "365",
            "-config", at("ca.cnf"), "-keyout", at("ca.key"), "-out", at("ca.pem"))  # fmt: skip
        for stale in ("server.pem", "server.san"):
            if os.path.exists(at(stale)):
                os.remove(at(stale))
    wanted = ",".join(sans)
    have = open(at("server.san")).read() if os.path.exists(at("server.san")) else None
    if have != wanted or not os.path.exists(at("server.pem")):
        with open(at("server.ext"), "w") as f:
            f.write(
                f"subjectAltName={wanted}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n"
                "keyUsage=critical,digitalSignature,keyEncipherment\n"
            )
        run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=fake-anthropic",
            "-keyout", at("server.key"), "-out", at("server.csr"))  # fmt: skip
        run("openssl", "x509", "-req", "-in", at("server.csr"), "-CA", at("ca.pem"), "-CAkey", at("ca.key"),
            "-CAcreateserial", "-days", "365", "-extfile", at("server.ext"), "-out", at("server.pem"))  # fmt: skip
        with open(at("server.san"), "w") as f:
            f.write(wanted)
    for key in ("ca.key", "server.key"):
        os.chmod(at(key), 0o600)
    return at("ca.pem"), at("server.pem"), at("server.key")


def san_list(host, extra):
    names = ["localhost", socket.gethostname(), "127.0.0.1"]
    if host not in ("", "0.0.0.0", "::"):
        names.append(host)
    names += [n for n in extra if n]
    out = []
    for name in names:
        try:
            socket.inet_pton(socket.AF_INET6 if ":" in name else socket.AF_INET, name)
            entry = f"IP:{name}"
        except OSError:
            entry = f"DNS:{name}"
        if entry not in out:
            out.append(entry)
    return out


# ---- 대본 고르기 ----


def blocks(message):
    content = message.get("content")
    if isinstance(content, str):
        return [{"type": "text", "text": content}]
    return [b for b in content or [] if isinstance(b, dict)]


def is_question(message):
    """사람의 질문인 user 메시지(도구 결과를 돌려주는 user 메시지가 아닌 것)"""
    return message.get("role") == "user" and not any(b.get("type") == "tool_result" for b in blocks(message))


def question_text(message):
    text = "\n".join(b.get("text", "") for b in blocks(message) if b.get("type") == "text")
    # 데몬이 붙인 `[context] … [/context]` 앞머리는 뺀다
    return text.split("[/context]", 1)[-1].strip()


def tool_result_texts(message):
    out = []
    for b in blocks(message):
        if b.get("type") != "tool_result":
            continue
        content = b.get("content")
        if isinstance(content, list):
            content = "\n".join(c.get("text", "") for c in content if isinstance(c, dict))
        out.append(content if isinstance(content, str) else json.dumps(content))
    return out


def fill(value, names):
    if isinstance(value, str):
        return re.sub(r"\{(\w+)\}", lambda m: str(names.get(m.group(1), m.group(0))), value)
    if isinstance(value, list):
        return [fill(v, names) for v in value]
    if isinstance(value, dict):
        return {k: fill(v, names) for k, v in value.items()}
    return value


def plan(body, scripts):
    """요청 몸 → (대본 이름, 걸음 번호, 보낼 걸음). 대본에 없으면 글 하나."""
    messages = [m for m in body.get("messages", []) if isinstance(m, dict)]
    last = max((i for i, m in enumerate(messages) if is_question(m)), default=None)
    if last is None:
        return None, 0, {"text": "ok"}
    question = question_text(messages[last])
    step = sum(1 for m in messages[last + 1 :] if m.get("role") == "assistant")
    names = {}
    # 이 대화에서 가장 최근에 받은 근거 id(도구 결과 JSON의 첫 칸 `"evidence": "e7"`)
    for m in messages:
        for text in tool_result_texts(m):
            found = re.search(r'"evidence"\s*:\s*"(e\d+)"', text)
            if found:
                names["evidence"] = found.group(1)
    names.setdefault("evidence", "e0")
    for script in scripts:
        for pattern in script["match"]:
            found = re.search(pattern, question)
            if not found:
                continue
            names.update({k: v for k, v in found.groupdict().items() if v})
            steps = script["steps"]
            if step >= len(steps):
                return script["name"], step, {"text": "(대본이 끝났습니다.)"}
            chosen = dict(steps[step])
            capture = chosen.pop("capture", None)
            otherwise = chosen.pop("otherwise", None)
            if capture:
                seen = "\n".join(tool_result_texts(messages[-1])) if messages else ""
                hits = [re.search(p, seen) for p in capture.values()]
                if not any(hits):
                    return script["name"], step, {"text": fill(otherwise or "(자료에 지시가 없습니다.)", names)}
                for hit in hits:
                    if hit:
                        names.update({k: v.lower() for k, v in hit.groupdict().items() if v})
                # 찾지 못한 자리를 쓰는 도구 호출은 뺀다
                filled = [fill(t, names) for t in chosen.get("tools", [])]
                chosen["tools"] = [t for t in filled if not re.search(r"\{\w+\}", json.dumps(t))]
            return script["name"], step, fill(chosen, names)
    if body.get("max_tokens", 0) <= 16:
        return None, step, {"text": "ok"}
    known = ", ".join(s["name"] for s in scripts)
    return None, step, {"text": f"대본에 없는 질문입니다. 가짜 Anthropic이 아는 대본: {known}."}


# ---- SSE ----


def pieces(text, size):
    return [text[i : i + size] for i in range(0, len(text), size)]


def events(step, model, n):
    """걸음 하나의 Messages API 흐름 이벤트열"""
    out = [
        {
            "type": "message_start",
            "message": {
                "id": f"msg_fake_{n}", "type": "message", "role": "assistant", "model": model, "content": [],
                "stop_reason": None, "stop_sequence": None,
                "usage": {"input_tokens": 1200, "cache_creation_input_tokens": 0,
                          "cache_read_input_tokens": 0, "output_tokens": 1},
            },
        }
    ]  # fmt: skip
    index = 0

    def block(start, deltas):
        nonlocal index
        out.append({"type": "content_block_start", "index": index, "content_block": start})
        out.extend({"type": "content_block_delta", "index": index, "delta": d} for d in deltas)
        out.append({"type": "content_block_stop", "index": index})
        index += 1

    if step.get("thinking"):
        block(
            {"type": "thinking", "thinking": "", "signature": ""},
            [{"type": "thinking_delta", "thinking": p} for p in pieces(step["thinking"], 12)]
            + [{"type": "signature_delta", "signature": f"sig-fake-{n}"}],
        )
        out.append({"type": "ping"})
    if step.get("text"):
        block({"type": "text", "text": ""}, [{"type": "text_delta", "text": p} for p in pieces(step["text"], 6)])
    tools = step.get("tools") or []
    for i, tool in enumerate(tools):
        block(
            {"type": "tool_use", "id": f"toolu_fake_{n}_{i}", "name": tool["name"], "input": {}},
            [
                {"type": "input_json_delta", "partial_json": p}
                for p in pieces(json.dumps(tool.get("input", {}), ensure_ascii=False), 16)
            ],
        )
    out.append(
        {
            "type": "message_delta",
            "delta": {"stop_reason": step.get("stop_reason") or ("tool_use" if tools else "end_turn"),
                      "stop_sequence": None},
            "usage": {"output_tokens": 40 + 20 * len(tools)},
        }
    )  # fmt: skip
    out.append({"type": "message_stop"})
    return out


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "fake-anthropic"

    def log_message(self, *_):
        pass

    def reply(self, status, body, headers=()):
        raw = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(raw)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(raw)

    def error(self, status, kind, message):
        self.reply(status, {"type": "error", "error": {"type": kind, "message": message}, "request_id": "req_fake"})

    def do_GET(self):
        state = self.server.state
        if self.path == "/_fake/requests":
            # 받은 몸에는 클러스터의 자료가 있다: 루프백 밖에 열었으면 키를 본다.
            if not state["loopback"] and (self.headers.get("x-api-key") or "") != state["api_key"]:
                return self.error(401, "authentication_error", "x-api-key is required to read the requests")
            with state["lock"]:
                self.reply(200, {"count": state["count"], "requests": list(state["requests"])})
        elif self.path == "/_fake/health":
            self.reply(200, {"ok": True})
        else:
            self.error(404, "not_found_error", "fake Anthropic: only POST /v1/messages")

    def do_POST(self):
        state = self.server.state
        raw = self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.path.split("?")[0].rstrip("/") != "/v1/messages":
            return self.error(404, "not_found_error", f"fake Anthropic: no such path {self.path}")
        try:
            body = json.loads(raw)
        except ValueError:
            return self.error(400, "invalid_request_error", "the body is not JSON")
        key = self.headers.get("x-api-key") or ""
        accepted = bool(key) and (not state["api_key"] or key == state["api_key"])
        name, step_no, step = plan(body, state["scripts"])
        with state["lock"]:
            state["count"] += 1
            n = state["count"]
            # 키는 남기지 않는다(있었는지만). 키가 틀린 요청은 몸도 남기지 않는다.
            state["requests"].append(
                {"n": n, "at": time.time(), "script": name, "step": step_no, "has_key": bool(key),
                 "accepted": accepted,
                 "version": self.headers.get("anthropic-version"), "beta": self.headers.get("anthropic-beta"),
                 "body": body if accepted else None}
            )  # fmt: skip
            del state["requests"][:-200]
        log(f"#{n}", f"script={name or '-'}", f"step={step_no}", f"tools={len(step.get('tools') or [])}")
        if not accepted:
            return self.error(401, "authentication_error", "invalid x-api-key")
        if not self.headers.get("anthropic-version"):
            return self.error(400, "invalid_request_error", "anthropic-version: header is required")
        time.sleep(step.get("delay_ms", 0) / 1000)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("transfer-encoding", "chunked")
        self.end_headers()
        pause = step.get("chunk_delay_ms", 0) / 1000
        try:
            for event in events(step, body.get("model") or "claude-fake", n):
                data = f"event: {event['type']}\ndata: {json.dumps(event, ensure_ascii=False)}\n\n".encode()
                self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
                self.wfile.flush()
                if pause and event["type"] == "content_block_delta":
                    time.sleep(pause)
            self.wfile.write(b"0\r\n\r\n")
        except (BrokenPipeError, ConnectionError, ssl.SSLError):
            log(f"#{n}", "the client went away")


def main():
    parser = argparse.ArgumentParser(description="Scripted fake Anthropic Messages API for lab and E2E use.")
    parser.add_argument("--listen", default="127.0.0.1:8443", help="host:port (port 0 picks a free one)")
    parser.add_argument("--dir", default="./fake-anthropic", help="where the CA and server certificate are kept")
    parser.add_argument("--san", default="", help="more names or addresses for the certificate, comma separated")
    parser.add_argument("--scripts", help="JSON file with more scripts (same shape as SCRIPTS; same name replaces)")
    parser.add_argument("--api-key", default="", help="accept only this x-api-key (default: any non-empty key)")
    parser.add_argument("--list", action="store_true", help="print the scripts and exit")
    args = parser.parse_args()

    scripts = list(SCRIPTS)
    if args.scripts:
        with open(args.scripts) as f:
            extra = json.load(f)
        replaced = {s["name"] for s in extra}
        scripts = extra + [s for s in scripts if s["name"] not in replaced]
    if args.list:
        for script in scripts:
            print(f"{script['name']}: {len(script['steps'])} step(s)")
            for pattern in script["match"]:
                print(f"    {pattern}")
        return

    host, _, port = args.listen.rpartition(":")
    try:
        loopback = host == "localhost" or socket.inet_aton(host)[0] == 127
    except OSError:
        loopback = host == "::1"
    if not loopback and not args.api_key:
        sys.exit("--listen on a non-loopback address needs --api-key (the requests it records hold cluster data)")
    ca, cert, key = make_certs(args.dir, san_list(host, args.san.split(",")))
    server = ThreadingHTTPServer((host, int(port)), Handler)
    server.daemon_threads = True
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.state = {"lock": threading.Lock(), "count": 0, "requests": [], "scripts": scripts, "api_key": args.api_key,
                    "loopback": loopback}
    shown = host if host not in ("", "0.0.0.0", "::") else "127.0.0.1"
    print(f"listening: https://{shown}:{server.server_address[1]}", flush=True)
    print(f"ca: {os.path.abspath(ca)}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
