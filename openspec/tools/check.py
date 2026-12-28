#!/usr/bin/env python3
"""리버스 스펙 검사기.

    python3 openspec/tools/check.py            # 전부 본다(오류가 있으면 끝 상태 1)
    python3 openspec/tools/check.py --slice volume-move   # 그 capability가 가진 계약 항목을 보인다
    python3 openspec/tools/check.py --map openspec/capabilities.draft.toml   # 지도 초안을 본다

보는 것:
  1. capability 지도(capabilities.toml): 가진 항목(owns)이 계약 목록에 있는지, 두 capability가 같은 항목을 가지지 않는지,
     종류별 배정률.
  2. 스펙(specs/<id>/spec.md): 규약의 꼴(첫 줄 인용문, 요구사항 문장 끝, 시나리오, 구현 근거 표, 확인 메모),
     앵커의 파일과 심볼이 실제로 있는지, 가진 계약 항목이 본문에 나오는지, 비밀값처럼 보이는 글자.

OpenSpec 자체의 형식 검사는 `openspec validate --all --strict`가 한다(저장소 루트에서).
"""

from __future__ import annotations

import argparse
import csv
import fnmatch
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC_ROOT = ROOT / "openspec"

# 배정률을 세는 종류(전수 목록). 오류 코드는 정적 추정이라 세지 않는다.
COUNTED = ["api", "cli", "kind", "task", "alert", "feature", "setting", "priv", "metric", "web", "tf", "socket"]
# 본문에 이름이 나와야 하는 종류
MENTIONED = ["api", "cli", "task", "alert", "feature"]
GRADES = ("시험", "코드")
SECRET = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----|\bAKIA[0-9A-Z]{16}\b|\bgh[pousr]_[A-Za-z0-9]{30,}|\bsk-[A-Za-z0-9_-]{20,}"
    r"|\bobv_[A-Za-z0-9]{24,}|\beyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\."
)


def contracts() -> dict[str, dict]:
    items: dict[str, dict] = {}
    for f in sorted((SPEC_ROOT / "contracts").glob("*.tsv")):
        with f.open(encoding="utf-8", newline="") as fh:
            for row in csv.DictReader(fh, delimiter="\t", quoting=csv.QUOTE_NONE):
                items[row["id"]] = row
    return items


def capabilities(path: Path) -> list[dict]:
    with path.open("rb") as fh:
        return tomllib.load(fh).get("capability", [])


def resolve(patterns: list[str], ids: list[str]) -> tuple[set[str], list[str]]:
    """패턴 목록을 식별자 집합으로. 아무것도 못 찾은 패턴도 돌려준다."""
    found: set[str] = set()
    missed: list[str] = []
    idset = set(ids)
    for p in patterns:
        if p in idset:
            found.add(p)
            continue
        # fnmatch의 `[`는 문자 묶음이라, 식별자에 없는 글자지만 그대로 맞추게 막아 둔다.
        hit = fnmatch.filter(ids, p.replace("[", "[[]")) if any(c in p for c in "*?") else []
        if hit:
            found.update(hit)
        else:
            missed.append(p)
    return found, missed


def symbol_exists(text: str, symbol: str) -> bool:
    """마지막 이름이 정의로 있는지(fn·struct·enum·const·변형·칸) 본다. `A::b`면 `A`도 그 파일에 타입·impl·모듈로 있어야 한다
    (`validate`처럼 흔한 이름이 다른 타입의 것이어도 통과하지 않게)."""
    *owners, name = symbol.split("::")
    for owner in owners:
        if not re.search(
            rf"\b(?:struct|enum|trait|type|mod|class|interface)\s+{re.escape(owner)}\b"
            rf"|\bimpl\b[^{{;]*\b{re.escape(owner)}\b",
            text,
        ):
            return False
    if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name):
        return False
    defs = [
        rf"\bfn\s+{name}\b",
        rf"\b(?:struct|enum|trait|type|mod|const|static|macro_rules!)\s+{name}\b",
        rf"^\s*(?:pub(?:\([a-z]+\))?\s+)?{name}\s*[:({{,=]",  # 변형·칸
        rf"\b(?:function|const|class|interface|type|func)\s+{name}\b",  # TS·Go
        rf"\bfunc\s+\([^)]*\)\s+{name}\b",
    ]
    return any(re.search(d, text, re.M) for d in defs)


def anchors_in(cell: str) -> list[str]:
    return re.findall(r"`([^`]+)`", cell)


def check_spec(cap: dict, owned: set[str], errors: list[str], warns: list[str]) -> dict | None:
    path = SPEC_ROOT / "specs" / cap["id"] / "spec.md"
    if not path.exists():
        if cap.get("status", "planned") not in ("planned", "excluded"):
            errors.append(f"{cap['id']}: status가 {cap['status']}인데 spec.md가 없다")
        return None
    text = path.read_text(encoding="utf-8")
    where = f"specs/{cap['id']}/spec.md"
    lines = text.splitlines()

    if not lines or not lines[0].startswith("# "):
        errors.append(f"{where}: 첫 줄이 제목(# …)이 아니다")
    head = next((line for line in lines[1:8] if line.strip()), "")
    if not head.startswith(">") or "기준" not in head or "계보" not in head:
        errors.append(f"{where}: 제목 아래 첫 줄이 `> 기준 … · 도메인 … · 계보 … · 안내서 …` 인용문이 아니다")
    for h in ("## Purpose", "## Requirements", "## 구현 근거 (코드 앵커)", "## 확인 메모"):
        if not re.search(rf"^{re.escape(h)}\s*$", text, re.M):
            errors.append(f"{where}: `{h}` 절이 없다")

    # 요구사항과 시나리오
    reqs: list[tuple[str, str]] = []
    body = text.split("## Requirements", 1)[-1].split("## 구현 근거", 1)[0]
    parts = re.split(r"^### Requirement:\s*(.+)$", body, flags=re.M)
    for name, chunk in zip(parts[1::2], parts[2::2]):
        reqs.append((name.strip(), chunk))
    names = [n for n, _ in reqs]
    for n in sorted({n for n in names if names.count(n) > 1}):
        errors.append(f"{where}: 요구사항 이름이 겹친다 — {n}")
    scenarios = 0
    for name, chunk in reqs:
        sentence = chunk.split("#### Scenario:", 1)[0].strip()
        if not re.search(r"야\s+한다\(SHALL\)\.?\s*$", sentence):
            errors.append(f"{where}: 요구사항 본문이 `~야 한다(SHALL)`로 끝나지 않는다 — {name}")
        n = len(re.findall(r"^#### Scenario:", chunk, re.M))
        scenarios += n
        if n == 0:
            errors.append(f"{where}: 시나리오가 없다 — {name}")
        for sc in re.split(r"^#### Scenario:.*$", chunk, flags=re.M)[1:]:
            if "**WHEN**" not in sc or "**THEN**" not in sc:
                errors.append(f"{where}: 시나리오에 WHEN·THEN이 없다 — {name}")
    if not reqs:
        errors.append(f"{where}: 요구사항이 없다")
    if len(reqs) > 30:
        warns.append(f"{where}: 요구사항이 {len(reqs)}개다(30개를 넘으면 나누기를 검토)")

    # 구현 근거 표: 요구사항마다 한 줄, 앵커가 실제로 있는지
    table = text.split("## 구현 근거 (코드 앵커)", 1)[-1].split("\n## ", 1)[0]
    rows = [
        [c.strip() for c in line.strip().strip("|").split("|")]
        for line in table.splitlines()
        if line.strip().startswith("|") and not re.match(r"^\|\s*:?-{2,}", line.strip())
    ]
    rows = [r for r in rows if r and r[0] != "요구사항"]
    by_name = {r[0]: r for r in rows}
    grades = {g: 0 for g in GRADES}
    cache: dict[str, str | None] = {}
    for name in names:
        row = by_name.get(name)
        if row is None:
            errors.append(f"{where}: 구현 근거 표에 줄이 없다 — {name}")
            continue
        if len(row) < 4:
            errors.append(f"{where}: 구현 근거 표의 칸이 모자란다(요구사항·코드·시험·근거) — {name}")
            continue
        code, tests, grade = row[1], row[2], row[3]
        base = re.sub(r"\s*\(실기 미확인\)\s*$", "", grade)
        if base not in GRADES:
            errors.append(f"{where}: 근거가 `시험`·`코드`가 아니다 — {name}: {grade}")
        else:
            grades[base] += 1
        if not anchors_in(code):
            errors.append(f"{where}: 코드 앵커가 없다 — {name}")
        if base == "시험" and not anchors_in(tests):
            errors.append(f"{where}: 근거가 `시험`인데 시험 앵커가 없다 — {name}")
        for a in anchors_in(code) + anchors_in(tests):
            if re.search(r":\d+$", a):
                errors.append(f"{where}: 앵커에 줄 번호가 있다 — {a}")
                continue
            rel, _, sym = a.partition("::")
            if rel not in cache:
                f = ROOT / rel
                cache[rel] = f.read_text(encoding="utf-8") if f.is_file() else None
            if cache[rel] is None:
                errors.append(f"{where}: 앵커의 파일이 없다 — {a}")
            elif sym and not symbol_exists(cache[rel], sym):
                errors.append(f"{where}: 앵커의 심볼을 파일에서 찾지 못했다 — {a}")
    for extra in sorted(set(by_name) - set(names)):
        errors.append(f"{where}: 구현 근거 표에 요구사항에 없는 줄이 있다 — {extra}")

    # 가진 계약 항목이 본문에 나오는지
    to_mention = sorted(i for i in owned if i.split(":", 1)[0] in MENTIONED)
    quoted = set(re.findall(r"`([^`\n]+)`", text))
    missing = []
    for i in to_mention:
        kind, name = i.split(":", 1)
        forms = {name}
        if kind == "cli":
            forms |= {f"orbivisorctl {name}"}
        if not any(q == f or q.startswith(f + " ") or q.startswith(f + "?") for q in quoted for f in forms):
            missing.append(i)
    for i in missing:
        warns.append(f"{where}: 가진 계약 항목이 본문에 없다 — {i}")

    for m in SECRET.finditer(text):
        errors.append(f"{where}: 비밀값처럼 보이는 글자가 있다 — {m.group(0)[:12]}…")

    return {
        "id": cap["id"],
        "reqs": len(reqs),
        "scenarios": scenarios,
        "grades": grades,
        "mentioned": len(to_mention) - len(missing),
        "to_mention": len(to_mention),
        "real_unverified": len(re.findall(r"\(실기 미확인\)", table)),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--slice", metavar="ID", help="그 capability가 가진 계약 항목을 보이고 끝낸다")
    ap.add_argument("--unassigned", metavar="KIND", help="아직 배정되지 않은 그 종류의 항목을 보이고 끝낸다(예: api)")
    ap.add_argument("--map", type=Path, default=SPEC_ROOT / "capabilities.toml", help="다른 지도 파일로 본다(초안 검사)")
    args = ap.parse_args()

    items = contracts()
    ids = sorted(items)
    caps = capabilities(args.map)
    errors: list[str] = []
    warns: list[str] = []
    mapname = args.map.name
    plan_files = [f.name for d in ("plans", "specs") for f in (ROOT / "docs" / "superpowers" / d).glob("*.md")]
    slugs: dict[str, set[str]] = {}
    index_file = ROOT / "docs" / "index.md"
    doc_index = index_file.read_text(encoding="utf-8") if index_file.exists() else ""

    def has_heading(path: str, anchor: str) -> bool:
        """`#절`이 그 문서의 제목 가운데 있는지(GitHub식 앵커: 소문자, 글자·숫자·`-`·`_`만 남기고 빈칸은 `-`)."""
        if path not in slugs:
            heads = re.findall(r"^#+\s+(.+?)\s*$", (ROOT / path).read_text(encoding="utf-8"), re.M)
            slugs[path] = {re.sub(r"[^\w\- ]", "", h.lower()).replace(" ", "-") for h in heads}
        return anchor in slugs[path]

    seen = [c.get("id", "") for c in caps]
    for d in sorted({i for i in seen if seen.count(i) > 1}):
        errors.append(f"{mapname}: id가 겹친다 — {d}")

    owner: dict[str, str] = {}
    owned_by: dict[str, set[str]] = {}
    for c in caps:
        cid = c.get("id", "?")
        if not re.fullmatch(r"[a-z][a-z0-9-]*", cid):
            errors.append(f"{mapname}: id가 kebab-case가 아니다 — {cid}")
        for key in ("domain", "title", "status"):
            if not c.get(key):
                errors.append(f"{mapname}: {cid}에 {key}가 없다")
        if c.get("status") not in ("planned", "draft", "verified", "excluded"):
            errors.append(f"{mapname}: {cid}의 status가 planned·draft·verified·excluded가 아니다")
        found, missed = resolve(c.get("owns", []), ids)
        for p in missed:
            errors.append(f"{mapname}: {cid}의 owns `{p}`가 계약 목록에 없다")
        _, missed = resolve(c.get("uses", []), ids)
        for p in missed:
            errors.append(f"{mapname}: {cid}의 uses `{p}`가 계약 목록에 없다")
        for key in ("docs", "code", "tests"):
            for p in c.get(key, []):
                path, _, anchor = p.partition("#")
                if not (ROOT / path).exists():
                    errors.append(f"{mapname}: {cid}의 {key} `{p}` 파일이 없다")
                elif anchor and not has_heading(path, anchor):
                    warns.append(f"{mapname}: {cid}의 {key} `{p}` — 그 문서에 `#{anchor}` 절이 없다")
        for n in c.get("plans", []):
            named = any(re.search(rf"plan{n}(?!\d)", f) for f in plan_files)
            if not named and not re.search(rf"계획 {n}(?!\d)", doc_index):
                warns.append(f"{mapname}: {cid}의 plans {n} — `plan{n}` 파일도, docs/index.md의 `계획 {n}`도 없다")
        for i in sorted(found):
            if i in owner:
                errors.append(f"{mapname}: `{i}`를 {owner[i]}와 {cid}가 함께 가진다")
            owner[i] = cid
        owned_by[cid] = found

    if args.slice:
        if args.slice not in owned_by:
            print(f"모르는 capability: {args.slice}")
            return 1
        for i in sorted(owned_by[args.slice]):
            row = items[i]
            extra = " · ".join(f"{k}={v}" for k, v in row.items() if k not in ("id", "summary") and v)
            print(f"{i}\n    {extra}")
            if row.get("summary"):
                print(f"    {row['summary']}")
        return 0
    if args.unassigned:
        for i in ids:
            if i.split(":", 1)[0] == args.unassigned and i not in owner:
                print(i)
        return 0

    print("== 계약 항목 배정률")
    total_all = assigned_all = 0
    for kind in COUNTED:
        of_kind = [i for i in ids if i.split(":", 1)[0] == kind]
        assigned = sum(1 for i in of_kind if i in owner)
        total_all += len(of_kind)
        assigned_all += assigned
        if of_kind:
            print(f"  {kind:<8} {assigned:>4} / {len(of_kind):<4} {assigned * 100 // len(of_kind):>3}%")
    print(f"  {'합계':<7} {assigned_all:>4} / {total_all:<4} {assigned_all * 100 // max(total_all, 1):>3}%")

    print("== 스펙")
    stats = [s for c in caps if (s := check_spec(c, owned_by.get(c.get("id", ""), set()), errors, warns))]
    for s in stats:
        g = s["grades"]
        print(
            f"  {s['id']:<24} 요구사항 {s['reqs']:>3} · 시나리오 {s['scenarios']:>3} · 근거 시험 {g['시험']}·코드 {g['코드']}"
            f" · 실기 미확인 {s['real_unverified']} · 계약 언급 {s['mentioned']}/{s['to_mention']}"
        )
    by_status: dict[str, int] = {}
    for c in caps:
        by_status[c.get("status", "?")] = by_status.get(c.get("status", "?"), 0) + 1
    print(
        f"  capability {len(caps)}개({', '.join(f'{k} {v}' for k, v in sorted(by_status.items()))}) · "
        f"요구사항 {sum(s['reqs'] for s in stats)} · 시나리오 {sum(s['scenarios'] for s in stats)}"
    )
    on_disk = {p.parent.name for p in (SPEC_ROOT / "specs").glob("*/spec.md")}
    for extra in sorted(on_disk - set(seen)):
        errors.append(f"specs/{extra}: capabilities.toml에 없는 스펙이다")

    for w in warns:
        print("경고:", w)
    for e in errors:
        print("오류:", e)
    print(f"== 오류 {len(errors)} · 경고 {len(warns)}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
