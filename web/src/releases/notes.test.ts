// 버전마다의 릴리스 노트: 두 언어의 항목 수가 같고, 파일 이름과 버전이 맞고, 사이 버전을 고른다
import { between, mergeNotes, parseNotes, PARTS } from "@/releases/notes";

const FILES = import.meta.glob<string>("./notes/*.md", {
  query: "?raw",
  import: "default",
  eager: true,
});

it.each(Object.entries(FILES))("%s says the same in Korean and English", (path, text) => {
  const [ko, ...moreKo] = parseNotes(text, "ko");
  const [en, ...moreEn] = parseNotes(text, "en");
  expect([moreKo, moreEn]).toEqual([[], []]);
  for (const note of [ko!, en!]) {
    expect(path).toBe(`./notes/${note.version}.md`);
    expect(note.summary).not.toBe("");
  }
  expect(ko!.date).toBe(en!.date);
  const sizes = (n: typeof ko) => PARTS.map((p) => n!.parts[p].length);
  expect(sizes(ko)).toEqual(sizes(en));
  // 읽지 못한 항목이 없다.
  const items = text.split("\n").filter((l) => l.startsWith("- ")).length;
  expect(items).toBe(2 * sizes(ko).reduce((a, b) => a + b, 0));
  expect(items).toBeGreaterThan(0);
});

it("picks the versions an upgrade or a rollback goes through", () => {
  const notes = mergeNotes(
    parseNotes("# Orbivisor 0.1.10 — 2026-01-02 (English)\n\nNew", "en"),
    parseNotes(
      ["0.1.9", "0.1.10", "0.1.8"]
        .map((v) => `# Orbivisor ${v} — 2026-01-01 (English)\n\nOld`)
        .join("\n"),
      "en",
    ),
  );
  expect(notes.map((n) => `${n.version} ${n.summary}`)).toEqual([
    "0.1.10 New",
    "0.1.9 Old",
    "0.1.8 Old",
  ]);
  const versions = (a: string, b: string) => between(notes, a, b).map((n) => n.version);
  expect(versions("0.1.8", "0.1.10")).toEqual(["0.1.10", "0.1.9"]);
  expect(versions("0.1.10", "0.1.9")).toEqual(["0.1.10"]);
  expect(parseNotes("Faster moves", "en")).toEqual([]);
});
