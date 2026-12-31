import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { readYaml, YamlProblem } from "@/declarative/readYaml";
import READ from "@/declarative/__fixtures__/read.json";

// 같은 고정 파일을 CLI 시험(`crates/orbivisorctl/src/web_cross.rs`)도 읽는다.
const SECRET = readFileSync(
  resolve("src/declarative/__fixtures__/read-secret.txt"),
  "utf8",
).trimEnd();

function problem(yaml: string): YamlProblem {
  try {
    readYaml(yaml);
  } catch (err) {
    if (err instanceof YamlProblem) return err;
    throw err;
  }
  throw new Error(`not refused: ${yaml}`);
}

it.each(READ.cases)("reads like orbivisorctl apply: $name", ({ yaml, value }) => {
  const { asks } = readYaml(yaml);
  const secrets = Object.fromEntries(asks.map((a) => [a.id, SECRET]));
  expect(readYaml(yaml, secrets).documents).toEqual(value);
});

it.each(READ.refused)(
  "refuses what orbivisorctl apply refuses ($code): $yaml",
  ({ code, yaml }) => {
    expect(problem(yaml).code).toBe(code);
  },
);

it("asks for each secret with its place and source, and tells the line of a syntax error", () => {
  const vm = (name: string) =>
    `kind: Vm\nmetadata: {name: ${name}}\nspec: {cloud_init: {password: {secretFrom: {env: DB_PW}}}}\n`;
  const { asks } = readYaml(`${vm("a")}---\n${vm("b")}`);
  expect(asks).toEqual([
    {
      id: "Vm::a:spec.cloud_init.password:DB_PW",
      kind: "Vm",
      name: "a",
      path: "spec.cloud_init.password",
      from: "DB_PW",
    },
    {
      id: "Vm::b:spec.cloud_init.password:DB_PW",
      kind: "Vm",
      name: "b",
      path: "spec.cloud_init.password",
      from: "DB_PW",
    },
  ]);
  expect(problem("kind: Vm\nspec:\n  a: [1, 2\nb: 3\n").line).toBe(4);
  expect(problem("just text").code).toBe("notDocument");
  // 문서 하나를 지워도 적은 값은 제 리소스에 남는다.
  expect(readYaml(vm("b")).asks[0]!.id).toBe(asks[1]!.id);
});

it("names the document without a name", () => {
  const p = problem("kind: Vm\nmetadata: {name: a}\n---\nkind: Volume\nmetadata:\nname: data\n");
  expect([p.code, p.values]).toEqual(["noName", { n: 2, kind: "Volume" }]);
  expect(problem("kind: Vm\nmetadata: {name: on}\n").code).toBe("noName");
});

it("does not freeze on nested aliases", () => {
  const rows = ["a: &a [1,1,1,1,1,1,1,1,1,1]"];
  for (let i = 1; i < 9; i++) {
    const [now, prev] = ["abcdefghi"[i], "abcdefghi"[i - 1]];
    rows.push(`${now}: &${now} [${Array(10).fill(`*${prev}`).join(",")}]`);
  }
  expect(problem(rows.join("\n")).code).toBe("tooLarge");
});
