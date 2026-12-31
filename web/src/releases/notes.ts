// 릴리스 노트(사용자 2026-12-31): 버전마다 `notes/<버전>.md` 하나에 한국어와 영어로 적는다. `scripts/update-bundle.sh`가 그 버전과 앞
// 버전들의 글을 업데이트 파일의 서명한 목록(`notes`)에 담으므로, 업그레이드하기 전에 새 버전의 노트를 볼 수 있다. 노트가 없는
// 예전 파일은 이 웹에 든 글로 보인다. 글은 HTML이 아니라 문자열로만 그린다.
import { compareVersions } from "@/lib/version";

export const PARTS = ["added", "changed", "fixed", "removed"] as const;
export type Part = (typeof PARTS)[number];

export interface ReleaseNote {
  version: string;
  date: string;
  summary: string;
  parts: Record<Part, { title: string; text: string }[]>;
}

const HEAD = /^# Orbivisor (\S+) — (\d{4}-\d{2}-\d{2})( \(English\))?$/;
const ITEM = /^- \*\*(.+?)\*\*: (.+)$/;
const NAMES: Record<string, Part> = {
  추가: "added",
  변경: "changed",
  수정: "fixed",
  제거: "removed",
  Added: "added",
  Changed: "changed",
  Fixed: "fixed",
  Removed: "removed",
};

/** 글에 든 버전들의 노트(`lang`의 것만). 꼴이 다른 글이면 비어 있다. */
export function parseNotes(text: string, lang: "ko" | "en"): ReleaseNote[] {
  const out: ReleaseNote[] = [];
  let note: ReleaseNote | null = null;
  let part: Part | null = null;
  for (const line of text.split("\n")) {
    const head = HEAD.exec(line);
    if (head) {
      part = null;
      note = null;
      if ((head[3] ? "en" : "ko") === lang) {
        note = {
          version: head[1]!,
          date: head[2]!,
          summary: "",
          parts: { added: [], changed: [], fixed: [], removed: [] },
        };
        out.push(note);
      }
    } else if (note && line.startsWith("## ")) {
      part = NAMES[line.slice(3)] ?? null;
    } else if (note && part) {
      const item = ITEM.exec(line);
      if (item) note.parts[part].push({ title: item[1]!, text: item[2]! });
    } else if (note && line) {
      note.summary = note.summary ? `${note.summary} ${line}` : line;
    }
  }
  return out;
}

/** 여러 글의 노트를 버전마다 하나로(앞의 것이 먼저), 새 버전부터 */
export function mergeNotes(...lists: ReleaseNote[][]): ReleaseNote[] {
  const all = new Map<string, ReleaseNote>();
  for (const note of lists.flat()) {
    if (!all.has(note.version)) all.set(note.version, note);
  }
  return [...all.values()].sort((a, b) => compareVersions(b.version, a.version));
}

/** `a`와 `b` 사이에 바뀐 버전들: 낮은 쪽은 빼고 높은 쪽은 넣는다. */
export function between(notes: ReleaseNote[], a: string, b: string): ReleaseNote[] {
  const [low, high] = compareVersions(a, b) < 0 ? [a, b] : [b, a];
  return notes.filter(
    (n) => compareVersions(n.version, low) > 0 && compareVersions(n.version, high) <= 0,
  );
}

const FILES = import.meta.glob<string>("./notes/*.md", { query: "?raw", import: "default" });

/** 이 웹에 든 모든 버전의 글 */
export async function builtInNotes(): Promise<string> {
  return (await Promise.all(Object.values(FILES).map((load) => load()))).join("\n");
}
