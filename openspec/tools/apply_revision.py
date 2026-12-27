#!/usr/bin/env python3
"""반영 결과 파일의 기계가 읽는 줄을 차이 대장(README 6절)과 capability 지도에 넣는다.

    python3 openspec/tools/apply_revision.py --id <capability> <반영 결과 파일> [--dry-run] [--status verified]

읽는 줄(반영 지침 `briefs/revise.md`의 꼴): `D | …`, `Q | …`, `U | …`, `USES | …`, `CODE | …`, `TESTS | …`.
차이 대장의 번호는 이어서 매기고(다시 쓰지 않는다), 이미 있는 줄은 다시 넣지 않는다. 지도에는 계약 목록에 있는 식별자와
실제로 있는 경로만 더한다.
"""
from __future__ import annotations

import argparse
import csv
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC_ROOT = ROOT / "openspec"
HEADS = {"D": "### D — 문서와 코드가 다름", "Q": "### Q — 결함 의심과 의문", "U": "### U — 실제 장비로 확인되지 않음"}
WIDTH = {"D": 4, "Q": 5, "U": 2}


def machine_lines(text: str) -> dict[str, list[list[str]]]:
    out: dict[str, list[list[str]]] = {k: [] for k in ("D", "Q", "U", "USES", "CODE", "TESTS")}
    for line in text.splitlines():
        m = re.match(r"^[-*\s]*(USES|CODE|TESTS|D|Q|U)\s*\|\s*(.+?)\s*$", line)
        if m:
            out[m.group(1)].append([c.strip().strip("`") if m.group(1) in ("USES", "CODE", "TESTS") else c.strip() for c in re.split(r"\s+\|\s+", m.group(2))])
    return out


def ledger(readme: str, cap: str, found: dict[str, list[list[str]]]) -> tuple[str, dict[str, int]]:
    added = {}
    for kind, head in HEADS.items():
        lines = readme.splitlines()
        at = lines.index(head)
        end = at + 1
        while end < len(lines) and (not lines[end].strip() or lines[end].startswith("|")):
            if lines[end].startswith("|"):
                last = end
            end += 1
        number = max([int(n) for n in re.findall(rf"^\| {kind}-(\d+) ", readme, re.M)] or [0])
        new = []
        for cells in found[kind]:
            w = WIDTH[kind]
            cells = [c.replace("|", "\\|") for c in cells]
            cells = (cells + ["—"] * w)[:w] if len(cells) <= w else cells[: w - 1] + [" · ".join(cells[w - 1 :])]
            body = f"`{cap}` | " + " | ".join(cells) + " |"
            if body in readme:
                continue
            number += 1
            new.append(f"| {kind}-{number} | {body}")
        lines[last + 1 : last + 1] = new
        readme = "\n".join(lines) + "\n"
        added[kind] = len(new)
    return readme, added


def patch_map(text: str, cap: str, found: dict[str, list[list[str]]], status: str | None) -> tuple[str, dict[str, int], list[str]]:
    m = re.search(rf'(?ms)^\[\[capability\]\]\nid = "{re.escape(cap)}"\n.*?(?=^\[\[capability\]\]|\Z)', text)
    if not m:
        raise SystemExit(f"지도에 없는 capability: {cap}")
    block = m.group(0)
    ids = set()
    for f in (SPEC_ROOT / "contracts").glob("*.tsv"):
        with f.open(encoding="utf-8") as fh:
            ids |= {r[0] for r in csv.reader(fh, delimiter="\t") if r}
    added, skipped = {}, []
    for key, kind in (("uses", "USES"), ("code", "CODE"), ("tests", "TESTS")):
        want = []
        for cells in found[kind]:
            v = cells[0]
            ok = v in ids if key == "uses" else (ROOT / v).exists()
            (want if ok else skipped).append(v if ok else f"{key}: {v}")
        k = re.search(rf"(?ms)^{key} = \[(.*?)\]\n", block)
        have = re.findall(r'"([^"]+)"', k.group(1)) if k else []
        owns = re.findall(r'"([^"]+)"', re.search(r"(?ms)^owns = \[(.*?)\]\n", block).group(1))
        new = [v for v in dict.fromkeys(want) if v not in have and not (key == "uses" and v in owns)]
        added[key] = len(new)
        if not new:
            continue
        body = f"{key} = [\n" + "".join(f'  "{v}",\n' for v in have + new) + "]\n"
        if k:
            block = block[: k.start()] + body + block[k.end() :]
        else:  # uses가 없는 항목: owns 바로 뒤에 둔다
            o = re.search(r"(?ms)^owns = \[.*?\]\n", block)
            block = block[: o.end()] + body + block[o.end() :]
    if status:
        block = re.sub(r'(?m)^status = "[a-z]+"', f'status = "{status}"', block, count=1)
    return text[: m.start()] + block + text[m.end() :], added, skipped


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("file", type=Path)
    ap.add_argument("--id", required=True)
    ap.add_argument("--status", help="지도의 status도 바꾼다(예: verified)")
    ap.add_argument("--dry-run", action="store_true")
    a = ap.parse_args()
    found = machine_lines(a.file.read_text(encoding="utf-8"))
    readme_path, map_path = SPEC_ROOT / "README.md", SPEC_ROOT / "capabilities.toml"
    readme, rows = ledger(readme_path.read_text(encoding="utf-8"), a.id, found)
    mapped, added, skipped = patch_map(map_path.read_text(encoding="utf-8"), a.id, found, a.status)
    print(f"{a.id}: 대장 D +{rows['D']} · Q +{rows['Q']} · U +{rows['U']} / 지도 uses +{added['uses']} · code +{added['code']} · tests +{added['tests']}")
    for s in skipped:
        print(f"  건너뜀(목록·저장소에 없음) {s}")
    if not a.dry_run:
        readme_path.write_text(readme, encoding="utf-8")
        map_path.write_text(mapped, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
