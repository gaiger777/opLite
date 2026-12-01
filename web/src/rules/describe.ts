// 조건 트리를 사람 말로(계획 82 §6.1 "문장으로"): `describeTree(root, t)`는 순수 함수다. 한국어는 이음 꼴이 동사에 붙어
// ("넘고"·"넘거나"·"넘으면") 문구마다 i18next 맥락(`_and`·`_or`·`_end`)을 두고, 영어는 한 꼴에 ", and"·", or"를 붙인다.
// 묶음은 괄호 대신 들여 쓴 줄로 보인다. 문장은 저장하지 않는다(서버 `expression`은 식 언어).
import {
  type AnyLeaf,
  type Block,
  DEFAULT_WITHIN_SECS,
  type HwLevel,
  isEventKind,
  isGroup,
  type Leaf,
  type LeafKind,
} from "@/rules/tree";

export type Tf = (key: string, vars?: Record<string, unknown>) => string;
/** 이 항 뒤에 오는 이음: 그리고·또는·끝 */
export type Ending = "and" | "or" | "end";

/** 다른 잎 종류(HA 검사 조건 — 계획 82-7)의 문장: 잎 말과 앞·뒤 줄(비면 뺀다) */
export interface DescribeOptions {
  phrase(t: Tf, leaf: AnyLeaf, e: Ending): string;
  intro: string;
  outro: string;
}

/** 문장 한 줄(`depth`만큼 들여 씀) */
export interface Line {
  depth: number;
  text: string;
}

/** 센서 조건이 비었을 때 보는 종류(서버 `HwSensor` — 전압·프로세서·섀시·그 밖) */
export const SENSOR_KINDS = ["voltage", "processor", "chassis", "other"] as const;

/** 나누어떨어지는 가장 큰 단위 하나로("5분", "90초") */
export function durText(t: Tf, secs: number): string {
  for (const [unit, size] of [
    ["d", 86_400],
    ["h", 3600],
    ["m", 60],
  ] as const) {
    if (secs % size === 0) {
      return t(`rules.dur.${unit}`, { n: secs / size });
    }
  }
  return t("rules.dur.s", { n: secs });
}

/** 조건 종류 이름(전역 `alerts.kind.*`가 없으면 빌더 문구) */
export function kindName(t: Tf, kind: LeafKind): string {
  return t(`alerts.kind.${kind}`, { defaultValue: t(`rules.kindNames.${kind}`) });
}

/** 지표 이름(전역 `alerts.metric.*`가 없으면 빌더 문구 — `temp_max`·`net_errors`) */
export function metricName(t: Tf, metric: string): string {
  return t(`alerts.metric.${metric}`, { defaultValue: t(`rules.metricNames.${metric}`) });
}

function num(v: number): string {
  return String(+v.toFixed(2));
}

/** 바이트/초를 읽기 좋게(가장 큰 1 이상 단위) */
function rate(v: number): string {
  const units = ["B/s", "KiB/s", "MiB/s", "GiB/s"];
  let i = 0;
  let x = v;
  while (Math.abs(x) >= 1024 && i < units.length - 1) {
    x /= 1024;
    i += 1;
  }
  return `${num(x)} ${units[i]}`;
}

/** 지표 값과 단위 */
function metricValue(t: Tf, subject: "node" | "vm", metric: string, v: number): string {
  if (metric === "cpu" || metric === "mem_percent" || metric === "fs_percent") {
    return `${num(v)}%`;
  }
  if (metric === "temp_max") {
    return `${num(v)}°C`;
  }
  if (metric === "net_errors") {
    return t("rules.say.perSec", { n: num(v) });
  }
  if (subject === "vm" && metric === "mem_rss") {
    return `${num(v)} MiB`;
  }
  if (metric.endsWith("_iops")) {
    return `${num(v)} IOPS`;
  }
  return rate(v);
}

function sensorKinds(t: Tf, kinds: readonly string[] | undefined): string {
  const list = kinds && kinds.length > 0 ? kinds : SENSOR_KINDS;
  return list.map((k) => t(`rules.sensorKinds.${k}`)).join(t("rules.say.listSep"));
}

/** 잎 하나의 말(이음 꼴 포함) */
function leafPhrase(t: Tf, leaf: Leaf, e: Ending): string {
  const say = (key: string, vars: Record<string, unknown> = {}) =>
    t(`rules.say.${key}`, { ...vars, context: e });
  const level = (l: HwLevel | undefined) => l ?? "critical";
  switch (leaf.kind) {
    case "node_metric":
    case "vm_metric": {
      const subject = leaf.kind === "node_metric" ? "node" : "vm";
      return say(leaf.op === "lt" ? "metric_lt" : "metric_gt", {
        what: t(`rules.sayMetric.${leaf.metric}`, { defaultValue: metricName(t, leaf.metric) }),
        value: metricValue(t, subject, leaf.metric, leaf.value),
      });
    }
    case "pool_usage":
      return say("pool_usage", { value: `${num(leaf.percent)}%` });
    case "node_link_down": {
      const base = `node_link_down_${leaf.role === "any" ? "any" : "uplink"}${leaf.speed_drop ? "_slow" : ""}`;
      return say(base, { ports: leaf.ports ? ` (${leaf.ports})` : "" });
    }
    // 단계가 있는 조건은 단계마다 문구(`hw_temperature_critical` — 한국어는 그 위에 이음 맥락)
    case "hw_temperature":
    case "hw_event":
      return say(`${leaf.kind}_${level(leaf.level)}`);
    case "hw_disk_failing":
      return say(`${leaf.kind}_${level(leaf.level)}`, { wear: leaf.wear_percent ?? 90 });
    case "hw_sensor":
      return say(`${leaf.kind}_${level(leaf.level)}`, { kinds: sensorKinds(t, leaf.kinds) });
    case "hw_memory_errors": {
      const n = leaf.corrected_per_hour ?? 10;
      return n === 0 ? say("hw_memory_uncorrected") : say(leaf.kind, { n });
    }
    case "hw_psu_redundancy_lost":
    case "hw_psu_failed":
    case "hw_fan_failed":
    case "hw_raid_degraded":
    case "hw_bmc_unreachable":
    case "node_power_off":
    case "node_offline":
    case "bond_degraded":
    case "vm_failed":
      return say(leaf.kind);
    default:
      return say(isEventKind(leaf.kind) ? "event" : "state", { name: kindName(t, leaf.kind) });
  }
}

function leafLine(t: Tf, b: Block<AnyLeaf>, e: Ending, opts?: DescribeOptions): string {
  const leaf = b.cond as Leaf;
  let text = opts ? opts.phrase(t, leaf, e) : leafPhrase(t, leaf, e);
  if (b.host) {
    text = t("rules.say.host", { text });
  }
  if (isEventKind(leaf.kind)) {
    text = t("rules.say.within", { d: durText(t, b.within ?? DEFAULT_WITHIN_SECS), text });
  } else if (b.forSecs > 0) {
    text = t("rules.say.for", { d: durText(t, b.forSecs), text });
  }
  if (b.not) {
    text = t("rules.say.not", { text });
  }
  return text + t(`rules.say.join.${e}`);
}

/**
 * 조건 트리를 줄들로: 맨 위 묶음의 항은 들여 쓰지 않고, 안의 묶음은 한 단 들여 쓴다. 아님·지속 시간이 붙은 묶음은 머리 줄
 * ("다음이 아니면:"·"5분 동안 이어서:")을 단다. 앞·뒤 줄(`rules.say.intro`·`outro`)은 비면 뺀다.
 */
export function describeTree<L extends AnyLeaf>(
  root: Block<L>,
  t: Tf,
  opts?: DescribeOptions,
): Line[] {
  const out: Line[] = [];
  const walk = (b: Block<L>, depth: number, e: Ending, top: boolean) => {
    if (!isGroup(b.cond)) {
      out.push({ depth, text: leafLine(t, b, e, opts) });
      return;
    }
    let inner = top ? depth : depth + 1;
    if (!top && (b.not || b.forSecs > 0)) {
      const head = [
        b.not ? t("rules.say.notGroup") : null,
        b.forSecs > 0 ? t("rules.say.forGroup", { d: durText(t, b.forSecs) }) : null,
      ]
        .filter(Boolean)
        .join(" ");
      out.push({ depth: depth + 1, text: head });
      inner = depth + 2;
    }
    const of = b.cond.of;
    const join: Ending = b.cond.kind === "all" ? "and" : "or";
    of.forEach((c, i) => walk(c, inner, i < of.length - 1 ? join : e, false));
  };
  const intro = opts ? opts.intro : t("rules.say.intro");
  const outro = opts ? opts.outro : t("rules.say.outro");
  if (intro) {
    out.push({ depth: 0, text: intro });
  }
  const shift = intro ? 1 : 0;
  const before = out.length;
  walk(root, 0, "end", true);
  for (const line of out.slice(before)) {
    line.depth += shift;
  }
  if (outro) {
    out.push({ depth: 0, text: outro });
  }
  return out;
}

/** 하드웨어 조건 하나를 짧게(규칙 목록의 조건 열): "온도 위험 단계", "디스크 고장 징후(주의 이상 · 마모 90%)" */
export function hwConditionText(t: Tf, leaf: Leaf): string | null {
  const name = kindName(t, leaf.kind);
  const lv = (l: HwLevel | undefined) => t(`rules.levelShort.${l ?? "critical"}`);
  switch (leaf.kind) {
    case "hw_temperature":
    case "hw_event":
      return `${name} (${lv(leaf.level)})`;
    case "hw_disk_failing":
      return `${name} (${lv(leaf.level)} · ${t("rules.wearShort", { n: leaf.wear_percent ?? 90 })})`;
    case "hw_memory_errors": {
      const n = leaf.corrected_per_hour ?? 10;
      return `${name} (${n === 0 ? t("rules.uncorrectedOnly") : t("rules.correctedShort", { n })})`;
    }
    case "hw_sensor":
      return `${name} (${sensorKinds(t, leaf.kinds)} · ${lv(leaf.level)})`;
    case "hw_psu_redundancy_lost":
    case "hw_psu_failed":
    case "hw_fan_failed":
    case "hw_raid_degraded":
    case "hw_bmc_unreachable":
    case "node_power_off":
      return name;
    default:
      return null;
  }
}
