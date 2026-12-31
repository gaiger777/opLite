// 화면의 YAML 읽개("YAML 적용" — 사용자 2026-12-31: 명령 없이 화면에서). 서버는 숫자와 평문만 받으므로 CLI(`orbivisorctl apply`)가
// 보내기 전에 하는 두 가지를 여기서도 똑같이 한다: `_bytes`·`_mib` 칸의 크기 글(`40Gi`)을 숫자로, 비밀 칸의 `secretFrom`을 값으로(명령은
// 환경 변수·파일에서, 화면은 입력 칸에서 받는다). 두 쪽이 갈라지지 않게 고정 파일 `__fixtures__/read.json`을 CLI 시험
// (`crates/orbivisorctl/src/web_cross.rs`)도 읽고, 비밀 칸 표 `secretFields.json`은 그 시험이 서버의 표와 맞춰 본다.
// 읽개(js-yaml)가 커서 이 파일은 대화상자를 열 때 받는다.
import { CORE_SCHEMA, loadAll, Type, types, YAMLException } from "js-yaml";

import type { Manifest } from "@/declarative/api";
import SECRET_FIELDS from "@/declarative/secretFields.json";

/** 사용자가 고칠 것: 문구 `declarative.apply.problem.<code>`, 문법 오류면 줄 번호(1부터) */
export class YamlProblem extends Error {
  constructor(
    readonly code: "syntax" | "notDocument" | "noName" | "size" | "secretPlace" | "tooLarge",
    readonly values: Record<string, string | number> = {},
    readonly line?: number,
  ) {
    super(code);
  }
}

/** 값을 받아야 하는 비밀 칸(`secretFrom`) */
export interface SecretAsk {
  id: string;
  kind: string;
  name: string;
  path: string;
  /** 파일에 적힌 출처(`DB_PW` 또는 `pw.txt`) */
  from: string;
}

/** CLI는 `yes`·`on` 같은 YAML 1.1 참거짓도 읽는다. 칸 이름(`on:`)으로 쓰면 적은 글자 그대로다. */
class YamlBool {
  readonly [Symbol.toStringTag] = "YamlBool";
  constructor(readonly text: string) {}
  get value() {
    return /^(?:true|yes|y|on)$/i.test(this.text);
  }
  toString() {
    return this.text;
  }
}
const BOOL = new Type("tag:yaml.org,2002:bool", {
  kind: "scalar",
  resolve: (data) => data !== null && /^(?:true|yes|y|on|false|no|n|off)$/i.test(data),
  construct: (data) => new YamlBool(data),
});
const SCHEMA = CORE_SCHEMA.extend({ implicit: [types.merge, BOOL] });
/** 별칭을 펼친 뒤의 칸 수와 깊이(별칭을 겹쳐 부풀리거나 자기를 가리키는 파일이 브라우저를 멈추지 않게) */
const MAX_NODES = 500_000;
const MAX_DEPTH = 100;

const UNITS = new Map([
  ["", 1n],
  ["K", 1_000n],
  ["Ki", 1n << 10n],
  ["M", 1_000_000n],
  ["Mi", 1n << 20n],
  ["G", 1_000_000_000n],
  ["Gi", 1n << 30n],
  ["T", 1_000_000_000_000n],
  ["Ti", 1n << 40n],
]);

/** 크기 글을 바이트로(정수와 단위만 — `1.5G`는 안 됨) */
function bytesOf(text: string): bigint | undefined {
  const m = /^(\d+)\s*([A-Za-z]*)$/.exec(text.trim());
  const unit = m && UNITS.get(m[2]!);
  return unit ? BigInt(m[1]!) * unit : undefined;
}

function sizeValue(key: string, text: string, path: string): number {
  const bad = () => new YamlProblem("size", { path, value: text });
  const bytes = bytesOf(text);
  if (bytes === undefined) {
    throw bad();
  }
  // 단위가 없는 `_mib`는 이미 MiB다.
  const mib = key.endsWith("_mib") && !/^\d+$/.test(text.trim());
  if (mib && bytes % (1n << 20n) !== 0n) {
    throw bad();
  }
  const value = Number(mib ? bytes >> 20n : bytes);
  if (!Number.isSafeInteger(value)) {
    throw bad();
  }
  return value;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v) && !(v instanceof YamlBool);
}

/** `{secretFrom: {env|file}}`이면 그 출처 */
function secretSource(v: unknown): string | undefined {
  if (!isObject(v) || Object.keys(v).length !== 1 || !isObject(v.secretFrom)) {
    return undefined;
  }
  const { env, file } = v.secretFrom;
  return typeof env === "string" ? env : typeof file === "string" ? file : "";
}

/** 비밀 칸인지(그 밖의 칸은 평문으로 저장되어 보이므로 비밀 값을 넣지 않는다) */
function isSecretField(kind: string, path: string): boolean {
  if (!path.startsWith("spec.")) {
    return false;
  }
  const at = path.slice("spec.".length).split(".");
  return ((SECRET_FIELDS as Record<string, string[]>)[kind] ?? []).some((field) => {
    const want = field.split(".");
    return want.length === at.length && want.every((w, i) => w === "*" || w === at[i]);
  });
}

/**
 * YAML(또는 JSON) 글을 서버에 보낼 문서들로. `secrets`는 비밀 칸의 값(`SecretAsk.id`)이고, 아직 받지 못한 칸은 `asks`로 돌려준다
 * — `asks`에 값이 다 있을 때만 `documents`를 보낸다. 고칠 것이 있으면 `YamlProblem`을 던진다.
 */
export function readYaml(
  text: string,
  secrets: Record<string, string> = {},
): { documents: Manifest[]; asks: SecretAsk[] } {
  let raw: unknown[];
  try {
    raw = loadAll(text, null, { schema: SCHEMA });
  } catch (err) {
    if (err instanceof YAMLException) {
      const line = err.mark && err.mark.line + 1;
      throw new YamlProblem("syntax", { reason: err.reason }, line);
    }
    throw err;
  }
  const asks: SecretAsk[] = [];
  let nodes = 0;
  // 빈 문서(`---`만)는 건너뛰고, JSON 배열은 문서들로 본다.
  const documents = raw
    .flatMap((doc) => (Array.isArray(doc) ? (doc as unknown[]) : [doc]))
    .filter((doc) => doc !== null && doc !== undefined)
    .map((doc, n) => {
      if (!isObject(doc)) {
        throw new YamlProblem("notDocument", { n: n + 1 });
      }
      const kind = String(doc.kind ?? "");
      const name = String((isObject(doc.metadata) && doc.metadata.name) || `#${n + 1}`);
      const folder = String((isObject(doc.metadata) && doc.metadata.folder) || "");
      const walk = (value: unknown, path: string, key: string, depth: number): unknown => {
        if (++nodes > MAX_NODES || depth > MAX_DEPTH) {
          throw new YamlProblem("tooLarge");
        }
        const from = secretSource(value);
        if (from !== undefined) {
          if (!isSecretField(kind, path)) {
            throw new YamlProblem("secretPlace", { kind, name, path });
          }
          // 문서를 지우거나 옮겨도 적은 값이 다른 리소스로 가지 않게 자리가 아니라 이름으로 가리킨다.
          const id = [kind, folder, name, path, from].map(encodeURIComponent).join(":");
          asks.push({ id, kind, name, path, from });
          return secrets[id] ?? value;
        }
        if (Array.isArray(value)) {
          return value.map((item, i) => walk(item, `${path}.${i}`, "", depth + 1));
        }
        if (isObject(value)) {
          return Object.fromEntries(
            Object.entries(value).map(([k, v]) => [
              k,
              walk(v, path ? `${path}.${k}` : k, k, depth + 1),
            ]),
          );
        }
        if (value instanceof YamlBool) {
          return value.value;
        }
        // 레이블처럼 사용자가 이름을 짓는 칸은 크기가 아니다.
        return typeof value === "string" &&
          path.startsWith("spec.") &&
          (key.endsWith("_bytes") || key.endsWith("_mib"))
          ? sizeValue(key, value, path)
          : value;
      };
      const read = walk(doc, "", "", 0) as Manifest;
      // 이름이 없으면 서버도 거절한다. 화면은 이름으로 문서를 가리키므로 먼저 알린다.
      if (typeof (read.metadata as Manifest["metadata"] | undefined)?.name !== "string") {
        throw new YamlProblem("noName", { n: n + 1, kind });
      }
      return read;
    });
  return { documents, asks };
}
