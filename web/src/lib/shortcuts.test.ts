import { createSequence, isTyping, keyLabel, keyName, SHORTCUTS } from "@/lib/shortcuts";

it("finishes a g sequence within a second", () => {
  const seq = createSequence();
  expect(seq.feed("g", 0)).toBeNull();
  expect(seq.feed("v", 500)).toBe("go.vms");
  expect(seq.feed("g", 1000)).toBeNull();
  expect(seq.feed("s", 1900)).toBe("go.admin");
  // `g c`는 클러스터 묶음이고, 홀로 누른 `c`는 그대로 만들기 메뉴다.
  expect(seq.feed("g", 3000)).toBeNull();
  expect(seq.feed("c", 3100)).toBe("go.cluster");
  expect(seq.feed("c", 3200)).toBe("create");
});

it("has a g key for every sidebar group", () => {
  const go = SHORTCUTS.filter((s) => s.id.startsWith("go."));
  expect(go.map((s) => s.id)).toEqual([
    "go.overview",
    "go.vms",
    "go.images",
    "go.storage",
    "go.network",
    "go.cluster",
    "go.backup",
    "go.records",
    "go.admin",
  ]);
  expect(new Set(go.map((s) => s.keys.join(" "))).size).toBe(go.length);
});

it("forgets the first key after the timeout", () => {
  const seq = createSequence();
  expect(seq.feed("g", 0)).toBeNull();
  expect(seq.feed("v", 1001)).toBeNull();
});

it("starts over from a key that breaks a sequence", () => {
  const seq = createSequence();
  seq.feed("g", 0);
  expect(seq.feed("x", 10)).toBeNull();
  expect(seq.feed("g", 20)).toBeNull();
  expect(seq.feed("i", 30)).toBe("go.images");
  seq.feed("g", 40);
  expect(seq.feed("?", 50)).toBe("help");
});

it("runs single keys right away", () => {
  const seq = createSequence();
  expect(seq.feed("?", 0)).toBe("help");
  expect(seq.feed("[", 0)).toBe("rail");
  expect(seq.feed("c", 0)).toBe("create");
  expect(seq.feed("v", 0)).toBeNull();
  // Shift+N(대문자)만 센터를 연다.
  expect(seq.feed("N", 0)).toBe("center");
  expect(seq.feed("n", 0)).toBeNull();
});

it("labels Shift keys", () => {
  expect(keyLabel("N")).toMatch(/^(⇧N|Shift N)$/);
  expect(keyLabel("n")).toBe("n");
});

it("lists the create form keys in help only and spells out named keys", () => {
  expect(keyLabel("mod+Enter")).toMatch(/^(⌘Enter|Ctrl Enter)$/);
  expect(keyLabel("mod+z")).toMatch(/^(⌘Z|Ctrl Z)$/);
  expect(SHORTCUTS.filter((s) => s.group === "composer").map((s) => s.keys)).toEqual([
    ["mod+Enter"],
    ["mod+z"],
    ["/"],
  ]);
  // 작성기 키는 작성기가 받는다 — 머리줄 해석기의 `/`는 목록 찾기 그대로
  expect(createSequence().feed("/", 0)).toBe("search");
});

it("labels arrow keys and lists the map's network keys in help only", () => {
  expect(keyLabel("ArrowDown")).toBe("↓");
  expect(keyLabel("ArrowUp")).toBe("↑");
  // 지도 키는 지도가 받는다 — 머리줄 해석기는 `p`를 모른다.
  expect(createSequence().feed("p", 0)).toBeNull();
  expect(SHORTCUTS.find((s) => s.id === "map.port")?.keys).toEqual(["p"]);
});

it("has a single-key shortcut for no power or delete action", () => {
  const single = SHORTCUTS.filter((s) => s.keys.length === 1).map((s) => s.id);
  expect(single).toEqual([
    "palette",
    "help",
    "search",
    "create",
    "rail",
    "favorite",
    "center",
    "assistant",
    "list.next",
    "list.prev",
    "list.select",
    "list.peek",
    "list.open",
    "map.enter",
    "map.leave",
    "map.move",
    "map.port",
    "map.rail",
    "map.railUp",
    "composer.create",
    "composer.undo",
    "composer.find",
  ]);
});

it("ignores typing targets", () => {
  const input = document.createElement("input");
  const div = document.createElement("div");
  const editable = document.createElement("div");
  editable.setAttribute("contenteditable", "true");
  document.body.append(input, div, editable);
  expect(isTyping(input)).toBe(true);
  expect(isTyping(editable)).toBe(true);
  expect(isTyping(div)).toBe(false);
  expect(isTyping(null)).toBe(false);
  input.remove();
  div.remove();
  editable.remove();
});

it("names keys", () => {
  const key = (init: KeyboardEventInit) => keyName(new KeyboardEvent("keydown", init));
  expect(key({ key: "k", metaKey: true })).toBe("mod+k");
  expect(key({ key: "K", ctrlKey: true })).toBe("mod+k");
  expect(key({ key: "g" })).toBe("g");
  expect(key({ key: "?", shiftKey: true })).toBe("?");
  expect(key({ key: "g", ctrlKey: true })).toBeNull();
  expect(key({ key: "Enter" })).toBeNull();
  // 한글 입력 상태: `e.key`가 자모여도 물리 키로 읽는다.
  expect(key({ key: "ㅎ", code: "KeyG" })).toBe("g");
  expect(key({ key: "ㅜ", code: "KeyN", shiftKey: true })).toBe("N");
  expect(key({ key: "ㅏ", code: "KeyK", metaKey: true })).toBe("mod+k");
  // 영문 자판은 `e.key` 그대로(AZERTY의 a는 KeyQ 자리)
  expect(key({ key: "a", code: "KeyQ" })).toBe("a");
});
