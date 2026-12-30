#!/usr/bin/env python3
"""Orbivisor 계약 목록 추출기.

소스에서 바깥으로 드러나는 계약(API 경로, 권한, 리소스 종류, 경보 조건, Task 종류, 기능 플래그, 설정 칸,
지표, CLI 명령, 웹 화면 경로, Terraform 리소스, 로컬 소켓 경로, 오류 코드)을 읽어 `openspec/contracts/*.tsv`로 쓴다.
빌드 없이 소스만 읽는다. CLI 명령만 빌드한 `orbivisorctl`의 도움말을 따라가며 읽는다(`--ctl`, 없으면 건너뜀).

    python3 openspec/tools/extract_contracts.py            # 다시 만든다
    python3 openspec/tools/extract_contracts.py --check    # 다시 만든 것이 저장된 것과 같은지만 본다(다르면 끝 상태 1)
    python3 openspec/tools/extract_contracts.py --openapi openapi.json   # OpenAPI 문서와도 맞춰 본다

항목의 식별자는 `<종류>:<이름>`이다(예: `api:POST /volumes/{key}/move`, `priv:vm.power`). capability 지도
(`openspec/capabilities.toml`)와 검사기(`check.py`)가 이 식별자를 쓴다.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "openspec" / "contracts"

API_SRC = "crates/orbivisor-api/src"
ROUTE_TABLE = "crates/orbivisor-api/src/authz_routes.rs"
AUTHZ = "crates/orbivisor-types/src/authz.rs"
RESOURCE = "crates/orbivisor-types/src/resource.rs"
MANIFEST = "crates/orbivisor-types/src/manifest.rs"
ALERT = "crates/orbivisor-types/src/alert.rs"
TASK = "crates/orbivisor-types/src/task.rs"
NODE = "crates/orbivisor-types/src/node.rs"
TASK_FAILURE = "crates/orbivisor-types/src/task_failure.rs"
SETTINGS = "crates/orbivisor-types/src/settings.rs"
PROMETHEUS = "crates/orbivisor-api/src/prometheus.rs"
WEB_APP = "web/src/App.tsx"
WEB_NAV = "web/src/layout/nav.ts"
WEB_REMOTE = "web/src/fleet/remoteRoutes.ts"
TF_KINDS = "terraform/internal/resources/kinds.go"
TF_DATA = "terraform/internal/datasources/datasources.go"
SOCKET_SRC = ["crates/orbivisord/src", "crates/orbivisorctl/src"]


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def line_of(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


# ---------------------------------------------------------------------------
# Rust 소스를 훑는 작은 도구(문자열·주석을 건너뛰며 괄호 짝을 찾는다)
# ---------------------------------------------------------------------------

PAIRS = {"(": ")", "[": "]", "{": "}"}


def skip_trivia(text: str, i: int) -> int | None:
    """i가 주석·문자열의 시작이면 그 끝 다음 위치를, 아니면 None을 돌려준다."""
    if text.startswith("//", i):
        j = text.find("\n", i)
        return len(text) if j < 0 else j
    if text.startswith("/*", i):
        j = text.find("*/", i + 2)
        return len(text) if j < 0 else j + 2
    if text[i] == '"':
        j = i + 1
        while j < len(text):
            if text[j] == "\\":
                j += 2
                continue
            if text[j] == '"':
                return j + 1
            j += 1
        return len(text)
    m = re.match(r'r(#+)"', text[i : i + 8])
    if m:
        end = '"' + m.group(1)
        j = text.find(end, i + len(m.group(0)))
        return len(text) if j < 0 else j + len(end)
    return None


def match_close(text: str, open_pos: int) -> int:
    """text[open_pos]가 여는 괄호일 때 짝이 되는 닫는 괄호의 위치."""
    depth = 0
    i = open_pos
    while i < len(text):
        j = skip_trivia(text, i)
        if j is not None:
            i = j
            continue
        c = text[i]
        if c in PAIRS:
            depth += 1
        elif c in PAIRS.values():
            depth -= 1
            if depth == 0:
                return i
        i += 1
    raise ValueError(f"괄호 짝을 찾지 못함: {open_pos}")


def kebab(name: str) -> str:
    """serde `rename_all = "kebab-case"`와 같은 규칙."""
    out = []
    for i, c in enumerate(name):
        if c.isupper() and i:
            out.append("-")
        out.append(c.lower())
    return "".join(out)


def snake(name: str) -> str:
    return kebab(name).replace("-", "_")


def doc_summary(docs: list[str]) -> str:
    """문서 주석의 첫 문장(표에 넣을 한 줄)."""
    text = " ".join(d.strip() for d in docs).strip()
    text = re.sub(r"\s+", " ", text)
    return text[:200]


def members(text: str, header: str, kind: str) -> list[dict]:
    """`pub enum X {`·`pub struct X {`·`macro! {` 블록의 최상위 항목을 차례로 읽는다.

    kind: "enum"(변형), "struct"(pub 칸), "pairs"(`Variant = "name",` — privileges! 매크로)
    돌려주는 항목: name, docs, attrs, line, value(pairs만)
    """
    m = re.search(header, text)
    if not m:
        raise ValueError(f"찾지 못함: {header}")
    open_pos = text.index("{", m.end() - 1)
    close = match_close(text, open_pos)
    i = open_pos + 1
    docs: list[str] = []
    attrs: list[str] = []
    out: list[dict] = []
    while i < close:
        c = text[i]
        if c.isspace() or c == ",":
            i += 1
            continue
        if text.startswith("///", i):
            j = text.find("\n", i)
            docs.append(text[i + 3 : j])
            i = j
            continue
        if text.startswith("//", i) or text.startswith("/*", i):
            i = skip_trivia(text, i)
            continue
        if text.startswith("#[", i):
            j = match_close(text, i + 1)
            attrs.append(text[i : j + 1])
            i = j + 1
            continue
        m2 = re.match(r"(?:pub(?:\([a-z]+\))?\s+)?([A-Za-z_][A-Za-z0-9_]*)", text[i:close])
        if not m2:
            raise ValueError(f"읽지 못한 자리: {header} @ {line_of(text, i)}")
        start = i
        name = m2.group(1)
        i += m2.end()
        # 항목의 끝(깊이 0의 쉼표)까지 간다. 제네릭의 쉼표는 꺾쇠 깊이로 건너뛴다.
        angle = 0
        value_start = i
        while i < close:
            j = skip_trivia(text, i)
            if j is not None:
                i = j
                continue
            ch = text[i]
            if ch in PAIRS:
                i = match_close(text, i) + 1
                continue
            if ch == "<":
                angle += 1
            elif ch == ">" and text[i - 1] != "-" and angle:
                angle -= 1
            elif ch == "," and angle == 0:
                break
            i += 1
        rest = text[value_start:i]
        item = {"name": name, "docs": docs, "attrs": attrs, "line": line_of(text, start), "rest": rest}
        if kind == "pairs":
            v = re.search(r'=\s*"([^"]+)"', rest)
            item["value"] = v.group(1) if v else ""
        out.append(item)
        docs, attrs = [], []
    return out


def renamed(item: dict, default: str) -> str:
    for a in item["attrs"]:
        m = re.search(r'serde\([^)]*\brename\s*=\s*"([^"]+)"', a)
        if m:
            return m.group(1)
    return default


# ---------------------------------------------------------------------------
# 종류별 추출
# ---------------------------------------------------------------------------


def privileges() -> tuple[list[dict], dict[str, str]]:
    text = read(AUTHZ)
    items = members(text, r"\nprivileges!\s*\{", "pairs")
    rows = [
        {"id": f"priv:{it['value']}", "variant": it["name"], "summary": doc_summary(it["docs"]), "source": f"{AUTHZ}::{it['name']}"}
        for it in items
    ]
    return rows, {it["name"]: it["value"] for it in items}


def api_routes(priv_names: dict[str, str]) -> tuple[list[dict], list[str]]:
    notes: list[str] = []
    documented: dict[tuple[str, str], dict] = {}
    for f in sorted((ROOT / API_SRC).rglob("*.rs")):
        text = f.read_text(encoding="utf-8")
        rel = f.relative_to(ROOT).as_posix()
        for m in re.finditer(r"#\[utoipa::path\(", text):
            close = match_close(text, m.end() - 1)
            attr = text[m.end() : close]
            method = re.match(r"\s*([a-z]+)", attr).group(1).upper()
            path = re.search(r'\bpath\s*=\s*"([^"]+)"', attr)
            if not path:
                # 매크로 안의 `path = $path`는 아래 `list_and_get!` 호출에서 읽는다.
                if not re.search(r"\bpath\s*=\s*\$", attr):
                    notes.append(f"path를 읽지 못한 주석: {rel}:{line_of(text, m.start())}")
                continue
            tag = re.search(r'\btag\s*=\s*"([^"]+)"', attr)
            statuses = re.findall(r'\bstatus\s*=\s*"?([0-9A-Z]+)"?', attr)
            fn = re.search(r"\bfn\s+([A-Za-z_0-9]+)", text[close : close + 800])
            key = (method, path.group(1))
            if key in documented:
                notes.append(f"같은 (메서드, 경로)가 두 번 문서화됨: {method} {path.group(1)} ({rel})")
            documented[key] = {
                "tag": tag.group(1) if tag else "",
                "handler": f"{rel}::{fn.group(1)}" if fn else rel,
                "statuses": " ".join(statuses),
            }
        # 종류별 목록·조회 핸들러를 만드는 매크로 호출: (목록 fn, 조회 fn, Spec, Status, "목록 경로", "조회 경로", "태그", …)
        for m in re.finditer(r"\blist_and_get!\(", text):
            call = text[m.end() : match_close(text, m.end() - 1)]
            idents = re.match(r"\s*([a-z_0-9]+)\s*,\s*([a-z_0-9]+)\s*,", call)
            lits = re.findall(r'"([^"]+)"', call)
            if not idents or len(lits) < 3:
                continue  # 매크로 정의 안의 `$list, $get, …`
            for fn_name, path in ((idents.group(1), lits[0]), (idents.group(2), lits[1])):
                documented[("GET", path)] = {"tag": lits[2], "handler": f"{rel}::{fn_name}", "statuses": "200 4XX"}

    text = read(ROUTE_TABLE)
    m = re.search(r"const ROUTES:[^=]*=\s*&\[", text)
    block = text[m.end() : match_close(text, m.end() - 1)]
    block = re.sub(r"//[^\n]*", "", block)
    table: dict[tuple[str, str], tuple[str, str, str]] = {}
    for t in re.finditer(r'\(\s*"([A-Z*]+)"\s*,\s*"([^"]+)"\s*,\s*([A-Za-z]+)(?:\(([^()]*)\))?\s*,?\s*\)', block):
        method, path, rule, args = t.group(1), t.group(2), t.group(3), (t.group(4) or "")
        parts = [a.strip() for a in args.split(",") if a.strip()]
        obj, priv = "", ""
        if rule == "Root":
            priv = priv_names.get(parts[0], parts[0])
        elif rule == "Read":
            obj = parts[0]
        elif rule == "Object":
            obj, priv = parts[0], priv_names.get(parts[1], parts[1])
        table[(method, path)] = (rule, obj, priv)

    rows = []
    for key in sorted(set(documented) | set(table), key=lambda k: (k[1], k[0])):
        doc = documented.get(key, {})
        rule, obj, priv = table.get(key, ("", "", ""))
        rows.append(
            {
                "id": f"api:{key[0]} {key[1]}",
                "tag": doc.get("tag", ""),
                "rule": rule,
                "object": obj,
                "privilege": priv,
                "statuses": doc.get("statuses", ""),
                "documented": "yes" if key in documented else "no",
                "source": doc.get("handler", ROUTE_TABLE),
            }
        )
    only_doc = sorted(k for k in documented if k not in table)
    only_table = sorted(k for k in table if k not in documented)
    notes.append(f"문서화된 경로 {len(documented)}개, 경로표 {len(table)}개")
    if only_doc:
        notes.append("문서화됐지만 경로표에 없음: " + ", ".join(f"{a} {b}" for a, b in only_doc))
    if only_table:
        notes.append(
            f"경로표에만 있음(문서화되지 않음) {len(only_table)}개: " + ", ".join(f"{a} {b}" for a, b in only_table)
        )
    return rows, notes


def kinds() -> list[dict]:
    text = read(RESOURCE)
    manifest = {it["name"] for it in members(read(MANIFEST), r"pub enum ManifestKind\s*\{", "enum")}
    rows = []
    for it in members(text, r"pub enum Kind\s*\{", "enum"):
        rows.append(
            {
                "id": f"kind:{renamed(it, kebab(it['name']))}",
                "variant": it["name"],
                "manifest": "yes" if it["name"] in manifest else "no",
                "summary": doc_summary(it["docs"]),
                "source": f"{RESOURCE}::Kind::{it['name']}",
            }
        )
    return rows


def enum_rows(rel: str, enum: str, prefix: str, case) -> list[dict]:
    rows = []
    for it in members(read(rel), rf"pub enum {enum}\s*\{{", "enum"):
        rows.append(
            {
                "id": f"{prefix}:{renamed(it, case(it['name']))}",
                "variant": it["name"],
                "summary": doc_summary(it["docs"]),
                "source": f"{rel}::{enum}::{it['name']}",
            }
        )
    return rows


def features() -> list[dict]:
    text = read(NODE)
    consts = {}
    for m in re.finditer(r'((?:[ \t]*///[^\n]*\n)*)[ \t]*pub const ([A-Z0-9_]+): &str = "([a-z0-9-]+)";', text):
        docs = [d.strip()[3:] for d in m.group(1).splitlines()]
        consts[m.group(2)] = (m.group(3), doc_summary(docs))
    by_value = {v: (name, doc) for name, (v, doc) in consts.items()}
    m = re.search(r"pub const FEATURES: &\[&str\] = &\[", text)
    block = text[m.end() : match_close(text, m.end() - 1)]
    block = re.sub(r"//[^\n]*", "", block)
    rows = []
    for tok in re.finditer(r'"([a-z0-9-]+)"|\b([A-Z][A-Z0-9_]+)\b', block):
        if tok.group(1):
            value = tok.group(1)
            name, doc = by_value.get(value, ("", ""))
        else:
            name = tok.group(2)
            value, doc = consts.get(name, (name, ""))
        rows.append({"id": f"feature:{value}", "const": name, "summary": doc, "source": f"{NODE}::FEATURES"})
    listed = {r["id"] for r in rows}
    # FEATURES에 없지만 노드가 조건에 따라 덧붙여 알리는 기능(문서 주석이 FEATURES를 말하는 상수)
    for name, (value, doc) in sorted(consts.items()):
        if f"feature:{value}" not in listed and "FEATURES" in doc:
            rows.append({"id": f"feature:{value}", "const": name, "summary": doc, "source": f"{NODE}::{name}"})
    return rows


def settings() -> list[dict]:
    rows = []
    for it in members(read(SETTINGS), r"pub struct SettingsSpec\s*\{", "struct"):
        typ = re.sub(r"\s+", " ", it["rest"].lstrip(": ").strip())
        rows.append(
            {
                "id": f"setting:{renamed(it, it['name'])}",
                "type": typ[:80],
                "summary": doc_summary(it["docs"]),
                "source": f"{SETTINGS}::SettingsSpec::{it['name']}",
            }
        )
    return rows


def metrics() -> list[dict]:
    text = read(PROMETHEUS).split("#[cfg(test)]", 1)[0]  # 시험 모듈의 단언에는 이름 조각이 있다
    names = sorted(set(re.findall(r'"(orbivisor_[a-z0-9_]+)', text)))
    return [{"id": f"metric:{n}", "source": PROMETHEUS} for n in names]


def const_array(text: str, name: str) -> str | None:
    """`export const NAME … = [ … ]`의 대괄호 안."""
    m = re.search(rf"export const {name}\b[^=]*=\s*\[", text)
    return text[m.end() - 1 : match_close(text, m.end() - 1) + 1] if m else None


def web_routes() -> tuple[list[dict], list[str]]:
    """`App.tsx` 경로표. 부모 경로를 붙인 전체 경로로 적고, 표로 만드는 경로(옛 주소 넘기기, 원격 들어가기)는 펼친다."""
    text = read(WEB_APP)
    notes: list[str] = []
    folder_paths = re.findall(r'"(/[^"]+)"', const_array(read(WEB_NAV), "LEGACY_FOLDER_PATHS") or "")
    redirects = re.findall(r'from:\s*"(/[^"]+)"\s*,\s*to:\s*"([^"]+)"', const_array(read(WEB_NAV), "LEGACY_REDIRECTS") or "")
    remote = re.findall(r'"([^"]*)"', const_array(read(WEB_REMOTE), "REMOTE_ROUTES") or "")
    found = {m.start(): m for m in re.finditer(r'\bpath:\s*(?:"([^"]+)"|`([^`]+)`)', text)}
    index_at = {m.start() for m in re.finditer(r"\bindex:\s*true", text)}
    starts = sorted(found)
    rows: list[dict] = []

    def join(parts: list[str]) -> str:
        return "/" + "/".join(s.strip("/") for s in parts if s.strip("/"))

    def add(full: str, page: str, module: str, src: str) -> None:
        if not any(r["id"] == f"web:{full}" for r in rows):
            rows.append({"id": f"web:{full}", "page": page, "module": module, "source": src})

    stack: list[str | None] = []  # 열린 객체마다 그 객체의 path(없으면 None) — 부모 경로를 붙이는 데 쓴다
    i = 0
    while i < len(text):
        if text.startswith("//", i) or text.startswith("/*", i):
            i = skip_trivia(text, i)
            continue
        src = f"{WEB_APP}:{line_of(text, i)}"
        if i in found:
            m = found[i]
            own = m.group(1) or m.group(2)
            if stack:
                stack[-1] = own
            parents = [p for p in stack[:-1] if p]
            nxt = next((s for s in starts if s > i), len(text))
            window = text[m.end() : min(nxt, m.end() + 400)]
            page = re.search(r'"(\w+)"\s*\)', window) or re.search(r"element:\s*<(\w+)", window)
            module = re.search(r'import\("([^"]+)"\)', window)
            page_name = page.group(1) if page else ""
            module_name = module.group(1) if module else ""
            if own == "${path.slice(1)}/:id" and folder_paths:
                for fp in folder_paths:  # `LEGACY_FOLDER_PATHS.map`
                    add(join([*parents, fp, ":id"]), page_name, module_name, src)
            else:
                if "${" in own:
                    notes.append(f"웹 경로: 펼치지 못한 템플릿 경로 `{own}` ({src})")
                add(join([*parents, own]), page_name, module_name, src)
            i = m.end()
            continue
        if i in index_at:  # 홈 같은 index 경로 — 부모의 경로 그대로다
            page = re.search(r"element:\s*<(\w+)", text[i : i + 200])
            add(join([p for p in stack[:-1] if p]), page.group(1) if page else "", "", src)
        if text.startswith("...LEGACY_REDIRECTS.map(", i):
            if not redirects:
                notes.append(f"웹 경로: `LEGACY_REDIRECTS`의 값을 읽지 못함 ({WEB_NAV})")
            for frm, to in redirects:
                add(join([*[p for p in stack if p], frm]), "Redirect", f"→ {to}", WEB_NAV)
        c = text[i]
        if c == "{":
            stack.append(None)
        elif c == "}" and stack:
            stack.pop()
        i += 1

    # 원격 들어가기: 표의 화면을 `/fleet/c/:remote` 아래에 한 번 더 둔다(`withRemoteScope`).
    if "withRemoteScope" in text and not remote:
        notes.append(f"웹 경로: `REMOTE_ROUTES`의 값을 읽지 못함 ({WEB_REMOTE})")
    by_id = {r["id"]: r for r in rows}
    for entry in remote:
        if not entry:
            continue  # 홈은 `/fleet/c/:remote` 자체다
        base = by_id.get(f"web:/{entry}")
        if base is None:
            notes.append(f"웹 경로: `REMOTE_ROUTES`의 `{entry}`가 경로표에 없음")
            continue
        add(f"/fleet/c/:remote/{entry}", base["page"], base["module"], WEB_REMOTE)
    if folder_paths or redirects or remote:
        notes.append(
            f"웹 경로: 표를 펼친 것 — 옛 폴더 주소 {len(folder_paths)}개, 옛 주소 넘기기 {len(redirects)}개, 원격 들어가기 {sum(1 for e in remote if e)}개"
        )
    return rows, notes


def terraform() -> list[dict]:
    rows = []
    text = read(TF_KINDS)
    for m in re.finditer(r'TypeName:\s*"([a-z_]+)"', text):
        rows.append({"id": f"tf:orbivisor_{m.group(1)}", "type": "resource", "source": TF_KINDS})
    data = read(TF_DATA)
    for name in sorted(set(re.findall(r'"(orbivisor_[a-z_]+)"', data)) | {
        "orbivisor_" + n for n in re.findall(r'TypeName\s*=\s*req\.ProviderTypeName\s*\+\s*"_([a-z_]+)"', data)
    }):
        rows.append({"id": f"tf:data.{name}", "type": "data", "source": TF_DATA})
    return rows


def socket_paths() -> list[dict]:
    found: dict[str, str] = {}
    for src in SOCKET_SRC:
        for f in sorted((ROOT / src).rglob("*.rs")):
            for p in re.findall(r'"(/v1/[a-z/_-]+)"', f.read_text(encoding="utf-8")):
                found.setdefault(p, f.relative_to(ROOT).as_posix())
    return [
        {"id": f"socket:{p}", "use": "test" if p.startswith("/v1/test/") else "operate", "source": found[p]}
        for p in sorted(found)
    ]


def error_codes() -> list[dict]:
    """오류 코드(정적 추정). 코드를 글자 그대로 넘긴 호출만 잡으므로 빠진 것이 있을 수 있다.

    잡는 꼴: `ApiError::new`·`Self::new(StatusCode::…, "코드"`, `ApiError::conflict("코드"`, `.with_code("코드"`,
    그리고 같은 파일에서 `fn 이름(code: &'static str, …)`으로 정의한 도우미를 `이름("코드"`로 부른 곳.
    """
    seen: dict[str, dict] = {}
    pats = [
        (re.compile(r'ApiError::conflict\(\s*"([a-z0-9_]+)"'), "409"),
        (re.compile(r'(?:ApiError|Self)::new\(\s*StatusCode::([A-Z_]+)\s*,\s*"([a-z0-9_]+)"'), None),
        (re.compile(r'\.with_code\(\s*"([a-z0-9_]+)"'), ""),
    ]
    helper_def = re.compile(r"fn ([a-z_]+)\(\s*code: &'static str")

    def add(code: str, status: str, rel: str) -> None:
        e = seen.setdefault(code, {"statuses": set(), "count": 0, "source": rel})
        e["count"] += 1
        if status:
            e["statuses"].add(status)

    for f in sorted((ROOT / API_SRC).rglob("*.rs")):
        text = f.read_text(encoding="utf-8")
        rel = f.relative_to(ROOT).as_posix()
        for pat, status in pats:
            for m in pat.finditer(text):
                add(m.group(m.lastindex), status if status is not None else m.group(1), rel)
        for d in helper_def.finditer(text):
            name = d.group(1)
            if name in ("new", "conflict"):
                continue
            # 도우미 본문의 첫 StatusCode가 그 도우미의 상태다(없으면 비워 둔다).
            body = text[d.end() : match_close(text, text.index("{", d.end())) + 1] if "{" in text[d.end() :] else ""
            st = re.search(r"StatusCode::([A-Z_]+)", body)
            for m in re.finditer(rf'(?<![A-Za-z0-9_]){name}\(\s*"([a-z0-9_]+)"', text):
                add(m.group(1), st.group(1) if st else "", rel)
        for d in re.finditer(r"fn code\(&self\) -> &'static str\s*\{", text):
            body = text[d.end() - 1 : match_close(text, d.end() - 1) + 1]
            for m in re.finditer(r'=>\s*"([a-z0-9_]+)"', body):
                add(m.group(1), "", rel)
    return [
        {"id": f"error:{c}", "statuses": " ".join(sorted(e["statuses"])), "uses": str(e["count"]), "source": e["source"]}
        for c, e in sorted(seen.items())
    ]


def task_failures() -> list[dict]:
    """Task 실패의 원인 코드 — `codes!` 한 곳에 한 줄에 하나씩 적혀 있다."""
    text = (ROOT / TASK_FAILURE).read_text(encoding="utf-8")
    start = text.index("codes! {", text.index("macro_rules! codes"))
    block = text[start : match_close(text, text.index("{", start)) + 1]
    rows: list[dict] = []
    doc: list[str] = []
    for line in block.splitlines():
        t = line.strip()
        if t.startswith("///"):
            doc.append(t[3:].strip())
            continue
        m = re.match(r'[A-Z0-9_]+ = "([a-z0-9_]+)", (true|false), \[(.*)\];', t)
        if m:
            params = " ".join(re.findall(r'"([^"]+)"', m.group(3)))
            rows.append(
                {"id": f"failure:{m.group(1)}", "retryable": m.group(2), "params": params, "summary": " ".join(doc), "source": TASK_FAILURE}
            )
        doc = []
    return rows


def cli_commands(ctl: Path | None) -> tuple[list[dict], list[str]]:
    if ctl is None or not ctl.exists():
        return [], ["CLI 명령: `orbivisorctl` 바이너리가 없어 건너뜀(`--ctl`로 넘기거나 `cargo build -p orbivisorctl`)"]
    rows: list[dict] = []

    def help_of(path: list[str]) -> str:
        r = subprocess.run([str(ctl), *path, "--help"], capture_output=True, text=True, timeout=20, check=True)
        return r.stdout

    def walk(path: list[str]) -> None:
        text = help_of(path)
        about = text.strip().split("\n", 1)[0].strip() if text.strip() else ""
        subs: list[str] = []
        opts: list[str] = []
        args: list[str] = []
        section = ""
        for line in text.splitlines():
            if re.match(r"^[A-Z][A-Za-z ]*:$", line):
                section = line[:-1]
                continue
            if section == "Commands":
                m = re.match(r"^  ([a-z0-9][a-z0-9-]*)\b", line)
                if m and m.group(1) != "help":
                    subs.append(m.group(1))
            # clap의 help_heading은 옵션을 별도 절에 둔다 (notify target set의 SMTP, Webhook).
            elif section and section != "Arguments":
                m = re.match(r"^\s+(?:-\w, )?--([a-z0-9][a-z0-9-]*)", line)
                if m and m.group(1) not in ("help", "version"):
                    opts.append("--" + m.group(1))
            elif section == "Arguments":
                m = re.match(r"^  ([<\[][^\s]+)", line)
                if m:
                    args.append(m.group(1))
        if path:
            rows.append(
                {
                    "id": "cli:" + " ".join(path),
                    "leaf": "no" if subs else "yes",
                    "args": " ".join(args),
                    "options": " ".join(opts),
                    "summary": about[:160],
                    "source": "crates/orbivisorctl",
                }
            )
        for s in subs:
            walk(path + [s])

    walk([])
    return rows, [f"CLI 명령 {len(rows)}개(잎 {sum(r['leaf'] == 'yes' for r in rows)}개) — 바이너리 {ctl.name} 도움말"]


# ---------------------------------------------------------------------------
# 쓰기
# ---------------------------------------------------------------------------


def tsv(rows: list[dict]) -> str:
    if not rows:
        return ""
    cols = list(rows[0])
    lines = ["\t".join(cols)]
    for r in rows:
        lines.append("\t".join(str(r.get(c, "")).replace("\t", " ").replace("\n", " ") for c in cols))
    return "\n".join(lines) + "\n"


def baseline() -> str:
    def git(*a: str) -> str:
        return subprocess.run(["git", "-C", str(ROOT), *a], capture_output=True, text=True).stdout.strip()

    head = git("rev-parse", "--short=8", "HEAD")
    date = git("log", "-1", "--format=%cd", "--date=short")
    dirty = git("status", "--porcelain", "--", "crates", "web", "terraform")
    return f"{head} ({date}){' + 고친 것 있음' if dirty else ''}"


def openapi_check(path: Path, api: list[dict]) -> list[str]:
    doc = json.loads(path.read_text(encoding="utf-8"))
    served = {
        (m.upper(), p) for p, ops in doc.get("paths", {}).items() for m in ops if m in ("get", "post", "put", "patch", "delete")
    }
    static = {tuple(r["id"][4:].split(" ", 1)) for r in api if r["documented"] == "yes"}
    notes = [f"OpenAPI 문서: 경로·메서드 {len(served)}개, 스키마 {len(doc.get('components', {}).get('schemas', {}))}개"]
    if served == static:
        notes.append("OpenAPI 문서와 정적 추출이 같음")
    else:
        if served - static:
            notes.append("OpenAPI에만 있음: " + ", ".join(f"{a} {b}" for a, b in sorted(served - static)))
        if static - served:
            notes.append("정적 추출에만 있음: " + ", ".join(f"{a} {b}" for a, b in sorted(static - served)))
    return notes


TITLES = {
    "api-routes": ("API 경로", "(메서드, 경로)마다 태그·권한 규칙·핸들러. `rule`은 경로표의 규칙(Public·Handler·List·Root·Read·Object·Scim)"),
    "privileges": ("권한", "권한 이름과 뜻"),
    "kinds": ("리소스 종류", "클러스터 저장소의 종류. `manifest`는 선언형 매니페스트로 다루는지"),
    "alert-conditions": ("경보 조건", "경보 규칙의 조건 종류"),
    "task-ops": ("Task 종류", "비동기 작업의 종류"),
    "features": ("기능 플래그", "노드가 알리는 기능(섞인 판에서 새 동작을 막는 데 쓴다)"),
    "settings": ("클러스터 설정 칸", "`SettingsSpec`의 최상위 칸"),
    "metrics": ("Prometheus 지표", "`/metrics`가 내는 지표 이름(글자 그대로 적힌 것만)"),
    "cli-commands": ("CLI 명령", "`orbivisorctl`의 명령 나무와 긴 옵션"),
    "web-routes": ("웹 화면 경로", "`App.tsx` 경로표의 전체 경로와 화면 컴포넌트. 옛 주소 넘기기와 원격 들어가기는 표를 펼쳐 넣는다"),
    "terraform": ("Terraform", "공급자의 리소스·데이터 소스"),
    "socket-paths": ("로컬 소켓 경로", "`orbivisord` 유닉스 소켓의 경로(`test`는 시험 고리)"),
    "error-codes": ("오류 코드(보조)", "정적 추정 — 빠진 것이 있을 수 있어 전수 지표의 분모로 쓰지 않는다"),
    "task-failures": ("Task 실패 코드(보조)", "`TaskStatus.failure.code`의 값. 여러 capability가 함께 쓰므로 `uses`로만 적고 분모에 넣지 않는다"),
}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--check", action="store_true", help="쓰지 않고 저장된 것과 같은지만 본다")
    ap.add_argument("--openapi", type=Path, help="OpenAPI JSON(맞춰 보기)")
    ap.add_argument("--ctl", type=Path, default=ROOT / "target" / "debug" / "orbivisorctl", help="orbivisorctl 바이너리")
    args = ap.parse_args()

    priv_rows, priv_names = privileges()
    api_rows, notes = api_routes(priv_names)
    cli_rows, cli_notes = cli_commands(args.ctl)
    notes += cli_notes
    web_rows, web_notes = web_routes()
    notes += web_notes
    files = {
        "api-routes": api_rows,
        "privileges": priv_rows,
        "kinds": kinds(),
        "alert-conditions": enum_rows(ALERT, "AlertCondition", "alert", snake),
        "task-ops": enum_rows(TASK, "TaskOp", "task", kebab),
        "features": features(),
        "settings": settings(),
        "metrics": metrics(),
        "cli-commands": cli_rows,
        "web-routes": web_rows,
        "terraform": terraform(),
        "socket-paths": socket_paths(),
        "error-codes": error_codes(),
        "task-failures": task_failures(),
    }
    console = openapi_check(args.openapi, api_rows) if args.openapi else []  # 화면에만 — README는 소스만으로 정해진다

    for name, rows in files.items():
        ids = [r["id"] for r in rows]
        dup = sorted({i for i in ids if ids.count(i) > 1})
        if dup:
            notes.append(f"{name}: 같은 식별자가 여러 번 — {', '.join(dup[:10])}")

    out: dict[str, str] = {}
    for name, rows in files.items():
        if rows or name != "cli-commands":
            out[f"{name}.tsv"] = tsv(rows)
    readme = ["# 계약 목록", "", "생성된 파일이다. 고치지 말고 `python3 openspec/tools/extract_contracts.py`로 다시 만든다.", ""]
    readme += [f"기준: `{baseline()}`", "", "| 파일 | 내용 | 개수 | 설명 |", "|---|---|---:|---|"]
    for name, rows in files.items():
        title, desc = TITLES[name]
        count = str(len(rows)) if f"{name}.tsv" in out else "—"
        readme.append(f"| `{name}.tsv` | {title} | {count} | {desc} |")
    readme += ["", "## 추출 메모", ""] + [f"- {n}" for n in notes] + [""]
    out["README.md"] = "\n".join(readme)

    if args.check:
        # CLI 목록은 바이너리가 있어야 만들 수 있으므로, 없으면 저장된 것을 그대로 믿는다.
        changed = [
            n
            for n, body in out.items()
            if n.endswith(".tsv") and (not (OUT / n).exists() or (OUT / n).read_text(encoding="utf-8") != body)
        ]
        if changed:
            print("저장된 계약 목록이 소스와 다름: " + ", ".join(changed))
            return 1
        print("계약 목록이 소스와 같음")
        return 0

    OUT.mkdir(parents=True, exist_ok=True)
    for n, body in out.items():
        (OUT / n).write_text(body, encoding="utf-8")
    for name, rows in files.items():
        print(f"{TITLES[name][0]:<16} {len(rows):>5}")
    for n in notes + console:
        print("-", n[:300])
    return 0


if __name__ == "__main__":
    sys.exit(main())
