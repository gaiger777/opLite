// 첫 화면 묶음 예산(계획 84 §8.3): 도우미 조각(`src/assistant/`)은 늦게 받는다 — 첫 화면(`main.tsx`)에서 정적 import로는
// 닿지 않고 `import()`로만 닿는다. 정적 import 그래프를 따라가 본다(타입 import는 지워지므로 세지 않는다).
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, resolve } from "node:path";

const SRC = resolve(__dirname, "..");

function resolveImport(from: string, spec: string): string | null {
  const base = spec.startsWith("@/")
    ? resolve(SRC, spec.slice(2))
    : spec.startsWith(".")
      ? resolve(dirname(from), spec)
      : null;
  if (base === null) {
    return null;
  }
  for (const candidate of [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    `${base}/index.ts`,
    `${base}/index.tsx`,
  ]) {
    if (existsSync(candidate) && statSync(candidate).isFile()) {
      return candidate;
    }
  }
  return null;
}

/** 파일의 정적 import·re-export 대상(`import type`·`import()`는 뺀다) */
function staticImports(file: string): string[] {
  if (!/\.tsx?$/.test(file)) {
    return [];
  }
  const source = readFileSync(file, "utf8");
  const out: string[] = [];
  const pattern = /^\s*(?:import|export)\s+(?!type\s)(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']/gm;
  for (const match of source.matchAll(pattern)) {
    const target = resolveImport(file, match[1]!);
    if (target) {
      out.push(target);
    }
  }
  return out;
}

function reachable(entry: string): Set<string> {
  const seen = new Set<string>();
  const queue = [entry];
  while (queue.length > 0) {
    const file = queue.pop()!;
    if (seen.has(file)) {
      continue;
    }
    seen.add(file);
    queue.push(...staticImports(file));
  }
  return seen;
}

it("keeps the assistant out of the first-screen bundle (reached only through import())", () => {
  const files = reachable(resolve(SRC, "main.tsx"));
  // 그래프를 제대로 따라갔는지: 셸과 입구는 들어 있다
  expect(files.has(resolve(SRC, "layout/AppLayout.tsx"))).toBe(true);
  expect(files.has(resolve(SRC, "layout/assistantEntry.tsx"))).toBe(true);
  expect(files.size).toBeGreaterThan(100);
  const leaked = [...files].filter((f) => f.startsWith(resolve(SRC, "assistant") + "/"));
  expect(leaked).toEqual([]);
});

it("reaches the assistant only by dynamic import from the entry and the route table", () => {
  for (const file of ["layout/assistantEntry.tsx", "App.tsx"]) {
    const source = readFileSync(resolve(SRC, file), "utf8");
    expect(source).toMatch(/import\("@\/assistant\/load"\)/);
    expect(source).not.toMatch(/from "@\/assistant\//);
  }
  // 입구가 쓰는 문구(단추·메뉴 항목 이름)는 첫 화면 문구에 있다 — 도우미 문구를 기다리지 않는다
  const main = JSON.parse(readFileSync(resolve(SRC, "i18n/en.json"), "utf8")) as {
    assistantEntry: Record<string, string>;
    assistant?: unknown;
  };
  expect(Object.keys(main.assistantEntry)).toEqual(["open", "ask", "askAbout"]);
  expect(main.assistant).toBeUndefined();
});
