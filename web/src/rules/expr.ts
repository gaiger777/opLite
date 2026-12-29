// 경보 조건 식 언어(계획 82 §5.3)의 웹 쪽 출력기·파서: 서버(`orbivisor-types` `alert/expr.rs`)를 그대로 옮겼다. 같은 시험 표
// (`crates/orbivisor-types/tests/fixtures/rule-expr.json`)로 같은 글을 내는지 묶는다(`expr.test.ts`). 형식 검증(한도·대상 …)은
// 서버가 한다 — 여기서는 문법과 지표 이름·단위만 본다.
import type { Condition, LeafKind, Term } from "@/rules/tree";
import { LEAF_KINDS } from "@/rules/tree";

const NODE_METRICS = [
  "cpu",
  "mem_percent",
  "fs_percent",
  "disk_read",
  "disk_write",
  "net_rx",
  "net_tx",
  // 계획 82-6: CPU·보드 최고 온도 °C, 물리 포트 오류/초(단위 없음)
  "temp_max",
  "net_errors",
  // 계획 93: 노드 전력 W(`W`·`kW`)
  "power_w",
];
const VM_METRICS = [
  "cpu",
  "mem_rss",
  "disk_read",
  "disk_write",
  "disk_read_iops",
  "disk_write_iops",
  "net_rx",
  "net_tx",
  // 계획 188: 되찾은 메모리를 되읽는 양
  "mem_refault",
];

/** 하드웨어 조건 칸의 서버 기본값(`orbivisor-types` `alert.rs` serde default) */
const HW_DEFAULTS: Record<string, Record<string, Json>> = {
  hw_temperature: { level: "critical" },
  hw_disk_failing: { level: "critical", wear_percent: 90 },
  hw_memory_errors: { corrected_per_hour: 10 },
  hw_sensor: { level: "critical" },
  hw_event: { level: "critical" },
};

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
type T = { [k: string]: Json } & {
  kind: string;
  of?: T[];
  for_secs?: number;
  on?: string;
  within_secs?: number;
};

/** 식 오류: 글자 자리(1부터)와 이유(서버와 같은 영어) */
export class ExprError extends Error {
  constructor(
    readonly column: number,
    message: string,
  ) {
    super(message);
    this.name = "ExprError";
  }
}

// ---- 출력기 ----

/** 규칙의 조건과 `for_secs`(맨 위 항의 지속 시간)를 식 한 줄로 */
export function printRule(condition: Condition, forSecs: number): string {
  const t = { ...(condition as unknown as T) };
  delete t.for_secs;
  if (forSecs > 0) {
    t.for_secs = forSecs;
  }
  return printTerm(t, false);
}

/** 항 하나(맨 위) */
export function print(term: Term): string {
  return printTerm(term as unknown as T, false);
}

function printTerm(t: T, nested: boolean): string {
  const forSecs = t.for_secs ?? 0;
  let s: string;
  if (t.kind === "all" || t.kind === "any") {
    const inner = (t.of ?? [])
      .map((c) => printTerm(c, true))
      .join(t.kind === "all" ? " and " : " or ");
    s = nested || forSecs > 0 ? `(${inner})` : inner;
  } else if (t.kind === "not") {
    const inner = (t.of ?? []).map((c) => printTerm(c, true)).join(", ");
    s = forSecs > 0 ? `(not ${inner})` : `not ${inner}`;
  } else {
    s = printLeaf(t);
  }
  if (forSecs > 0) {
    s += ` for ${duration(forSecs)}`;
  }
  if (t.within_secs !== undefined) {
    s += ` within ${duration(t.within_secs)}`;
  }
  return s;
}

function printLeaf(t: T): string {
  const host = t.on === "host";
  const cmp = (subject: string, metric: string, op: Json, v: Json) =>
    `${subject}.${metric} ${op === "lt" ? "<" : ">"} ${number(v as number)}`;
  if (t.kind === "node_metric") {
    return cmp(host ? "host" : "node", t.metric as string, t.op!, t.value!);
  }
  if (t.kind === "vm_metric") {
    return cmp("vm", t.metric as string, t.op!, t.value!);
  }
  if (t.kind === "pool_usage") {
    return cmp("pool", "usage", "gt", t.percent!);
  }
  // 하드웨어 조건은 `hw.` 꼴(`hw_psu_failed` → `hw.psu_failed`, 호스트 잎 `host.hw.psu_failed`)
  const name = t.kind.startsWith("hw_") ? `hw.${t.kind.slice(3)}` : t.kind;
  let s = host ? `host.${name}` : name;
  // 칸은 이름 순(서버 JSON 맵과 같다), 덧붙임 칸은 뺀다.
  const keys = Object.keys(t)
    .filter(
      (k) => !["kind", "for_secs", "on", "within_secs", "of"].includes(k) && t[k] !== undefined,
    )
    .sort();
  if (keys.length > 0) {
    s += `(${keys.map((k) => `${k}=${value(t[k]!)}`).join(", ")})`;
  }
  return s;
}

/** 가장 짧은 수 표기(`90`, `95.5`) — 서버(Rust `{}`)처럼 지수 표기를 쓰지 않는다 */
function number(v: number): string {
  const s = String(v);
  return /e/i.test(s)
    ? v.toLocaleString("en-US", { useGrouping: false, maximumFractionDigits: 20 })
    : s;
}

function value(v: Json): string {
  if (v === null) {
    return "null";
  }
  if (typeof v === "boolean") {
    return String(v);
  }
  if (typeof v === "number") {
    return number(v);
  }
  if (typeof v === "string") {
    return isWord(v) ? v : quote(v);
  }
  if (Array.isArray(v)) {
    return `[${v.map(value).join(", ")}]`;
  }
  return quote(JSON.stringify(v));
}

const KEYWORDS = ["and", "or", "not", "for", "within", "true", "false", "null"];

function isWord(s: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_-]*$/.test(s) && !KEYWORDS.includes(s);
}

function quote(s: string): string {
  return `"${s.replace(/["\\]/g, (c) => `\\${c}`)}"`;
}

/** 나누어떨어지는 가장 큰 단위 하나로(`90s`, `5m`, `2h`, `1d`) */
export function duration(secs: number): string {
  if (secs === 0) {
    return "0s";
  }
  if (secs % 86_400 === 0) {
    return `${secs / 86_400}d`;
  }
  if (secs % 3600 === 0) {
    return `${secs / 3600}h`;
  }
  if (secs % 60 === 0) {
    return `${secs / 60}m`;
  }
  return `${secs}s`;
}

// ---- 파서 ----

type Tok =
  | { k: "word"; v: string }
  | { k: "num"; v: string; unit: string }
  | { k: "str"; v: string }
  | { k: "sym"; v: string }
  | { k: "eof" };

interface Token {
  tok: Tok;
  column: number;
}

function lex(src: string): Token[] {
  const chars = [...src];
  const out: Token[] = [];
  let i = 0;
  const alpha = (c: string | undefined) => !!c && /[A-Za-z]/.test(c);
  const digit = (c: string | undefined) => !!c && /[0-9]/.test(c);
  while (i < chars.length) {
    const c = chars[i]!;
    const column = i + 1;
    if (/\s/.test(c)) {
      i += 1;
      continue;
    }
    let tok: Tok;
    if (alpha(c) || c === "_") {
      const start = i;
      while (i < chars.length && /[A-Za-z0-9_-]/.test(chars[i]!)) {
        i += 1;
      }
      tok = { k: "word", v: chars.slice(start, i).join("") };
    } else if (digit(c) || (c === "-" && digit(chars[i + 1]))) {
      const start = i;
      i += 1;
      while (i < chars.length && /[0-9.]/.test(chars[i]!)) {
        i += 1;
      }
      const num = chars.slice(start, i).join("");
      const ustart = i;
      while (i < chars.length && (alpha(chars[i]) || chars[i] === "%" || chars[i] === "/")) {
        i += 1;
      }
      tok = { k: "num", v: num, unit: chars.slice(ustart, i).join("") };
    } else if (c === '"') {
      let s = "";
      i += 1;
      for (;;) {
        const ch = chars[i];
        if (ch === undefined) {
          throw new ExprError(column, "the string is not closed");
        }
        if (ch === '"') {
          break;
        }
        if (ch === "\\") {
          const e = chars[i + 1];
          if (e === undefined) {
            throw new ExprError(column, "the string is not closed");
          }
          s += e;
          i += 2;
        } else {
          s += ch;
          i += 1;
        }
      }
      i += 1;
      tok = { k: "str", v: s };
    } else if ("()[],.=><".includes(c)) {
      i += 1;
      tok = { k: "sym", v: c };
    } else {
      throw new ExprError(column, `unexpected ${JSON.stringify(c)}`);
    }
    out.push({ tok, column });
  }
  out.push({ tok: { k: "eof" }, column: chars.length + 1 });
  return out;
}

/** 단위 종류: `%`, 바이트/초, MiB, 없음, °C(없음 또는 `C`), 와트(없음, `W`·`kW`) */
type Unit = "percent" | "rate" | "mib" | "plain" | "celsius" | "watts";

function applyUnit(kind: Unit, unit: string, v: number): number | null {
  if (unit === "") {
    return v;
  }
  const table: Record<Unit, Record<string, number>> = {
    percent: { "%": 1 },
    rate: { "B/s": 1, "KiB/s": 1024, "MiB/s": 1024 ** 2, "GiB/s": 1024 ** 3 },
    mib: { MiB: 1, GiB: 1024, TiB: 1024 ** 2 },
    plain: {},
    celsius: { C: 1 },
    watts: { W: 1, kW: 1000 },
  };
  const mult = table[kind][unit];
  return mult === undefined ? null : v * mult;
}

class Parser {
  pos = 0;
  constructor(readonly tokens: Token[]) {}

  peek(): Tok {
    return this.tokens[this.pos]!.tok;
  }

  column(): number {
    return this.tokens[this.pos]!.column;
  }

  next(): Tok {
    const t = this.tokens[this.pos]!.tok;
    if (this.pos + 1 < this.tokens.length) {
      this.pos += 1;
    }
    return t;
  }

  error(message: string): ExprError {
    const t = this.peek();
    const found =
      t.k === "word"
        ? JSON.stringify(t.v)
        : t.k === "num"
          ? JSON.stringify(t.v + t.unit)
          : t.k === "str"
            ? `"${t.v}"`
            : t.k === "sym"
              ? JSON.stringify(t.v)
              : "the end";
    return new ExprError(this.column(), `${message}, found ${found}`);
  }

  isWord(w: string): boolean {
    const t = this.peek();
    return t.k === "word" && t.v === w;
  }

  isSym(c: string): boolean {
    const t = this.peek();
    return t.k === "sym" && t.v === c;
  }

  expect(c: string) {
    if (!this.isSym(c)) {
      throw this.error(`expected ${JSON.stringify(c)}`);
    }
    this.next();
  }

  or(): T {
    return this.group("or", () => this.and(), "any");
  }

  and(): T {
    return this.group("and", () => this.unary(), "all");
  }

  /** `a op b op c`를 묶음 하나로. 괄호로 감싼 같은 종류 묶음(지속 시간 없음)은 편다. */
  group(word: string, item: () => T, kind: "all" | "any"): T {
    const first = item();
    if (!this.isWord(word)) {
      return first;
    }
    const items = [first];
    while (this.isWord(word)) {
      this.next();
      items.push(item());
    }
    const of: T[] = [];
    for (const t of items) {
      if (t.kind === kind && !t.for_secs && t.on === undefined && t.within_secs === undefined) {
        of.push(...(t.of ?? []));
      } else {
        of.push(t);
      }
    }
    return { kind, of };
  }

  unary(): T {
    if (this.isWord("not")) {
      this.next();
      const inner = this.unary();
      return { kind: "not", of: [inner] };
    }
    if (this.isSym("(")) {
      this.next();
      const t = this.or();
      this.expect(")");
      if (this.isWord("for")) {
        const column = this.column();
        this.next();
        const secs = this.duration();
        if (t.for_secs) {
          throw new ExprError(column, "for is given twice");
        }
        if (secs > 0) {
          t.for_secs = secs;
        }
      }
      return t;
    }
    const t = this.leaf();
    if (this.isWord("for")) {
      this.next();
      const secs = this.duration();
      if (secs > 0) {
        t.for_secs = secs;
      }
    }
    if (this.isWord("within")) {
      this.next();
      t.within_secs = this.duration();
    }
    return t;
  }

  duration(): number {
    let total = 0;
    let any = false;
    for (;;) {
      const t = this.peek();
      if (t.k !== "num") {
        break;
      }
      const mult = { s: 1, m: 60, h: 3600, d: 86_400 }[t.unit];
      if (mult === undefined) {
        if (any) {
          break;
        }
        throw this.error(
          t.unit === ""
            ? "give a unit: 90s, 5m, 1h or 1d"
            : "use a duration like 90s, 5m, 1h or 1d",
        );
      }
      if (!/^\d+$/.test(t.v)) {
        throw this.error("use a whole number in a duration");
      }
      total += Number(t.v) * mult;
      any = true;
      this.next();
    }
    if (!any) {
      throw this.error("expected a duration like 5m");
    }
    if (total > 0xffff_ffff) {
      throw this.error("the duration is too long");
    }
    return total;
  }

  word(what: string): [string, number] {
    const column = this.column();
    const t = this.peek();
    if (t.k === "word" && !KEYWORDS.includes(t.v)) {
      this.next();
      return [t.v, column];
    }
    throw this.error(`expected ${what}`);
  }

  leaf(): T {
    const [name, column] = this.word("a condition");
    if (!this.isSym(".")) {
      return this.generic(name, column, false);
    }
    this.next();
    const [sub, subColumn] = this.word("a metric or condition name");
    // 하드웨어 조건: `hw.psu_failed`, 호스트 잎 `host.hw.psu_failed`(밑줄 꼴 `hw_psu_failed`도 읽는다)
    if (name === "hw") {
      return this.generic(`hw_${sub}`, column, false);
    }
    if (name === "host" && sub === "hw" && this.isSym(".")) {
      this.next();
      const [hw] = this.word("a hardware condition name");
      return this.generic(`hw_${hw}`, subColumn, true);
    }
    const opTok = this.peek();
    const op =
      opTok.k === "sym" && opTok.v === ">"
        ? "gt"
        : opTok.k === "sym" && opTok.v === "<"
          ? "lt"
          : null;
    if (!op) {
      if (name === "host") {
        return this.generic(sub, subColumn, true);
      }
      throw this.error("expected > or <");
    }
    this.next();
    const numColumn = this.column();
    const n = this.next();
    if (n.k !== "num") {
      throw new ExprError(numColumn, "expected a number");
    }
    const v = Number(n.v);
    if (!Number.isFinite(v) || !/^-?\d+(\.\d+)?$/.test(n.v)) {
      throw new ExprError(numColumn, `invalid number ${JSON.stringify(n.v)}`);
    }
    const unitErr = (kind: string) =>
      new ExprError(numColumn, `unit ${JSON.stringify(n.unit)} does not fit ${kind}`);
    const bad = (message: string) => new ExprError(subColumn, message);
    if (name === "node" || name === "host") {
      if (!NODE_METRICS.includes(sub)) {
        throw bad(
          `unknown node metric ${JSON.stringify(sub)}: use cpu, mem_percent, fs_percent, disk_read, disk_write, net_rx, net_tx, temp_max, net_errors or power_w`,
        );
      }
      const unit: Unit = ["cpu", "mem_percent", "fs_percent"].includes(sub)
        ? "percent"
        : sub === "temp_max"
          ? "celsius"
          : sub === "net_errors"
            ? "plain"
            : sub === "power_w"
              ? "watts"
              : "rate";
      const value = applyUnit(unit, n.unit, v);
      if (value === null) {
        throw unitErr(sub);
      }
      return {
        kind: "node_metric",
        metric: sub,
        op,
        value,
        ...(name === "host" && { on: "host" }),
      };
    }
    if (name === "vm") {
      if (!VM_METRICS.includes(sub)) {
        throw bad(
          `unknown vm metric ${JSON.stringify(sub)}: use cpu, mem_rss, disk_read, disk_write, disk_read_iops, disk_write_iops, net_rx, net_tx or mem_refault`,
        );
      }
      const unit: Unit =
        sub === "cpu"
          ? "percent"
          : sub === "mem_rss"
            ? "mib"
            : sub.endsWith("_iops")
              ? "plain"
              : "rate";
      const value = applyUnit(unit, n.unit, v);
      if (value === null) {
        throw unitErr(sub);
      }
      return { kind: "vm_metric", metric: sub, op, value };
    }
    if (name === "pool") {
      if (sub !== "usage") {
        throw bad(`unknown pool metric ${JSON.stringify(sub)}: use usage`);
      }
      if (op !== "gt") {
        throw bad("pool.usage only takes >");
      }
      const percent = applyUnit("percent", n.unit, v);
      if (percent === null) {
        throw unitErr("usage");
      }
      return { kind: "pool_usage", percent };
    }
    throw new ExprError(
      column,
      `unknown subject ${JSON.stringify(name)}: use node, vm, host, pool or hw`,
    );
  }

  /** `kind` 또는 `kind(key=value, …)` */
  generic(name: string, column: number, host: boolean): T {
    if (name === "all" || name === "any") {
      throw new ExprError(column, `${name} is not a condition: use and, or and not`);
    }
    if (!LEAF_KINDS.includes(name as LeafKind)) {
      const shown = name.startsWith("hw_") ? `hw.${name.slice(3)}` : name;
      throw new ExprError(column, `unknown condition ${JSON.stringify(shown)}`);
    }
    const fields: T = { kind: name };
    if (this.isSym("(")) {
      this.next();
      if (!this.isSym(")")) {
        for (;;) {
          const [key, keyColumn] = this.word("a field name");
          this.expect("=");
          const v = this.value();
          if (key === "kind" || key in fields) {
            throw new ExprError(keyColumn, `${key} is given twice`);
          }
          fields[key] = v;
          if (this.isSym(",")) {
            this.next();
            continue;
          }
          break;
        }
      }
      this.expect(")");
    }
    if (host) {
      fields.on = "host";
    }
    // `speed_drop=false`는 기본값이라 서버가 찍지 않는다.
    if (name === "node_link_down" && fields.speed_drop === false) {
      delete fields.speed_drop;
    }
    // 하드웨어 조건의 빠진 칸은 서버(serde 기본값)처럼 채운다 — 찍으면 서버와 같은 글이 된다.
    if (name.startsWith("hw_")) {
      for (const [k, v] of Object.entries(HW_DEFAULTS[name] ?? {})) {
        if (!(k in fields)) {
          fields[k] = v;
        }
      }
    }
    return fields;
  }

  value(): Json {
    const column = this.column();
    const t = this.next();
    if (t.k === "num" && t.unit === "") {
      const n = Number(t.v);
      if (!Number.isFinite(n) || !/^-?\d+(\.\d+)?$/.test(t.v)) {
        throw new ExprError(column, `invalid number ${JSON.stringify(t.v)}`);
      }
      return n;
    }
    if (t.k === "str") {
      return t.v;
    }
    if (t.k === "word") {
      return t.v === "true" ? true : t.v === "false" ? false : t.v === "null" ? null : t.v;
    }
    if (t.k === "sym" && t.v === "[") {
      const items: Json[] = [];
      if (!this.isSym("]")) {
        for (;;) {
          items.push(this.value());
          if (this.isSym(",")) {
            this.next();
            continue;
          }
          break;
        }
      }
      this.expect("]");
      return items;
    }
    this.pos = Math.max(0, this.pos - 1);
    throw this.error("expected a value");
  }
}

/** 식을 항 하나로(맨 위의 `for`는 항의 `for_secs`). 틀리면 `ExprError`를 던진다. */
export function parse(src: string): Term {
  const p = new Parser(lex(src));
  const t = p.or();
  if (p.peek().k !== "eof") {
    throw p.error("expected and, or or the end");
  }
  return t as unknown as Term;
}

/** 식을 규칙의 조건과 `for_secs`로. 맨 위의 `host.`·`within`은 규칙에서 뜻이 없어 거절한다. */
export function parseRule(src: string): { condition: Condition; forSecs: number } {
  const t = parse(src) as unknown as T;
  if (t.on === "host" || t.within_secs !== undefined) {
    throw new ExprError(1, "host. and within need an and/or group around them");
  }
  const forSecs = t.for_secs ?? 0;
  delete t.for_secs;
  return { condition: t as unknown as Condition, forSecs };
}
