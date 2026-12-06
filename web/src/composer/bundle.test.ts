// 첫 화면 묶음 예산(만들기 개편 계획 "첫 화면 묶음 예산"): 작성기 조각(`src/composer/`)은 늦게 받는다 — 첫 화면(`main.tsx`)에서
// 정적 import로는 닿지 않고 머리줄 "+"의 `import()`로만 닿는다. 정적 import 그래프를 따라가 본다(`assistant/bundle.test.ts`와 같은 방법).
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

it("keeps the composer out of the first-screen bundle (reached only through import())", () => {
  const files = reachable(resolve(SRC, "main.tsx"));
  // 그래프를 제대로 따라갔는지: 셸과 "+" 단추는 들어 있다
  expect(files.has(resolve(SRC, "layout/AppLayout.tsx"))).toBe(true);
  expect(files.has(resolve(SRC, "layout/HeaderTools.tsx"))).toBe(true);
  expect(files.size).toBeGreaterThan(100);
  const leaked = [...files].filter((f) => f.startsWith(resolve(SRC, "composer") + "/"));
  expect(leaked).toEqual([]);
});

it("reaches the launcher only by dynamic import from the + button", () => {
  const source = readFileSync(resolve(SRC, "layout/HeaderTools.tsx"), "utf8");
  expect(source).toMatch(/import\("@\/composer\/load"\)/);
  expect(source).not.toMatch(/from "@\/composer\//);
  // 작성기 문구는 첫 화면 문구에 없다(늦은 묶음 `composer/i18n`)
  for (const lang of ["en", "ko"]) {
    const main = JSON.parse(readFileSync(resolve(SRC, `i18n/${lang}.json`), "utf8")) as {
      composer?: unknown;
    };
    expect(main.composer).toBeUndefined();
  }
});
