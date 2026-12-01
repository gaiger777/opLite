// 노드 하드웨어(계획 82 §7.2·§7.6)의 웹 모델: 노드 상태 요약(`status.hardware`)·지금 값(`GET /nodes/{key}/hardware`)을
// 화면이 쓰는 모양으로 읽고, 부품 묶음·PSU 이중화·원천 줄·"이 부품 경보 만들기" 주소를 셈한다. 대시보드·지도·노드 탭이 같이 쓰므로
// 가볍게(React 없음) 둔다.
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";

type S = components["schemas"];

/** 건강 단계(서버 `hardware::Health`). 나쁜 정도 순: ok < unknown < warning < critical */
export type HwHealth = "ok" | "unknown" | "warning" | "critical";
// OpenAPI에서 이 단계의 이름이 헬스 체크 응답(`Health`)과 겹쳐 schema의 `health` 칸 타입이 틀리다 — 여기서 바로잡아 읽는다.
export type HwComponent = Omit<S["Component"], "health"> & { health: HwHealth };
export type HwEvent = Omit<S["HardwareEvent"], "level"> & { level: HwHealth };
export type HwStatus = Omit<S["HardwareStatus"], "overall" | "components" | "last_event"> & {
  overall: HwHealth;
  components?: HwComponent[];
  last_event?: HwEvent;
};
export type HwReading = Omit<S["Reading"], "health"> & { health: HwHealth };
export type HwLive = Omit<S["HardwareLive"], "readings" | "events"> & {
  readings: HwReading[];
  events?: HwEvent[];
};
export type HwInfo = Omit<S["NodeHardwareInfo"], "hardware" | "live"> & {
  hardware?: HwStatus;
  live?: HwLive;
};
export type HwBmcTest = Omit<S["BmcTestResult"], "health"> & { health?: HwHealth };
export type ComponentKind = S["ComponentKind"];
export type SourceKind = S["SourceKind"];

/** 모든 노드가 알아야 하드웨어 감시 설정·규칙을 쓰는 클러스터 기능(서버 `node::HARDWARE_HEALTH`) */
export const HARDWARE_FEATURE = "hardware-health";
/** 지금 값을 다시 묻는 간격(노드 hwmon 캐시가 10초) */
export const HARDWARE_POLL_MS = 10_000;
/** 무시 목록 상한(서버와 같음) */
export const MAX_IGNORE = 32;

export const RANK: Record<HwHealth, number> = { ok: 0, unknown: 1, warning: 2, critical: 3 };
export type HwTone = "success" | "warning" | "danger" | "neutral";
export const TONE: Record<HwHealth, HwTone> = {
  ok: "success",
  unknown: "neutral",
  warning: "warning",
  critical: "danger",
};

/** 노드 상태의 하드웨어 요약(옛 노드·위트니스·macOS·읽기 전이면 없음) */
export function hardwareOf(node: Pick<Node, "status">): HwStatus | undefined {
  return (node.status as { hardware?: unknown }).hardware as HwStatus | undefined;
}

/** 기능 `hardware-health`를 알리지 않은 노드 이름(이름 순) */
export function hardwareOldNodes(nodes: readonly Node[] | undefined): string[] {
  return (nodes ?? [])
    .filter((n) => !(n.status.features ?? []).includes(HARDWARE_FEATURE))
    .map((n) => n.name)
    .sort();
}

/** 무시 목록에 든 부품(단계 `ok`, 이유 `ignored`) */
export const isIgnored = (c: { reason?: string }) => c.reason === "ignored";

/** 주의 이상인 부품(무시한 것 빼고) — 나쁜 것 먼저 */
export function badComponents(hw: HwStatus | undefined): HwComponent[] {
  return (hw?.components ?? [])
    .filter((c) => !isIgnored(c) && RANK[c.health] >= RANK.warning)
    .sort((a, b) => RANK[b.health] - RANK[a.health] || a.id.localeCompare(b.id));
}

/** 하드웨어가 주의 이상인 노드(대시보드 칩·KPI) */
export function isHardwareBad(hw: HwStatus | undefined): boolean {
  return !!hw && RANK[hw.overall] >= RANK.warning;
}

/** 부품 묶음(화면 차례). processor·bmc·chassis·other는 "그 밖" */
export const GROUPS = [
  "psu",
  "fan",
  "temperature",
  "voltage",
  "memory",
  "disk",
  "raid",
  "other",
] as const;
export type Group = (typeof GROUPS)[number];

export function groupOf(kind: ComponentKind): Group {
  return (GROUPS as readonly string[]).includes(kind) ? (kind as Group) : "other";
}

/** 부품 줄: 상태의 부품에 지금 값(있으면)을 붙인 것 */
export type HwRow = HwReading;

/**
 * 화면의 부품 줄. 지금 값(`live.readings` — 무시한 것까지 모든 부품)이 있으면 그것, 없으면 노드 상태의 부품(값 없음)이다.
 * 묶음마다 나쁜 것 먼저, 같은 단계는 id 순.
 */
export function groupRows(info: Pick<HwInfo, "hardware" | "live">): [Group, HwRow[]][] {
  const rows: HwRow[] = info.live
    ? info.live.readings
    : (info.hardware?.components ?? []).map((c) => ({
        kind: c.kind,
        id: c.id,
        health: c.health,
        reason: c.reason,
        source: c.source,
      }));
  const by = new Map<Group, HwRow[]>();
  for (const row of rows) {
    const g = groupOf(row.kind);
    by.set(g, [...(by.get(g) ?? []), row]);
  }
  const rank = (r: HwRow) => (isIgnored(r) ? -1 : RANK[r.health]);
  return GROUPS.flatMap((g) => {
    const list = by.get(g);
    return list
      ? [[g, [...list].sort((a, b) => rank(b) - rank(a) || a.id.localeCompare(b.id))] as const]
      : [];
  }) as [Group, HwRow[]][];
}

/** PSU 띠: 무시한 것을 뺀 PSU 수, 정상 수, 이중화 상실(서버 `hw_psu_redundancy_lost`와 같은 판단) */
export function psuState(
  rows: readonly HwRow[],
  redundancy: HwStatus["psu_redundancy"],
): { total: number; ok: number; lost: boolean } {
  const psus = rows.filter((r) => r.kind === "psu" && !isIgnored(r));
  const ok = psus.filter((r) => r.health === "ok").length;
  return { total: psus.length, ok, lost: redundancy === "lost" || (psus.length >= 2 && ok <= 1) };
}

/** 부품 종류 → 경보 식(계획 82-6 약속 문서) */
export function alertExpr(kind: ComponentKind): string {
  switch (kind) {
    case "psu":
      return "hw.psu_failed";
    case "fan":
      return "hw.fan_failed";
    case "temperature":
      return "hw.temperature(level=critical)";
    case "disk":
      return "hw.disk_failing(level=warning, wear_percent=90)";
    case "memory":
      return "hw.memory_errors(corrected_per_hour=10)";
    case "raid":
      return "hw.raid_degraded";
    case "bmc":
      return "hw.bmc_unreachable";
    default:
      return `hw.sensor(kinds=[${kind}], level=critical)`;
  }
}

/** 제안 규칙 이름 `hw-<노드>-<부품>`: 리소스 이름 규칙(1~63자 소문자·숫자·`-`, `-`로 시작·끝 안 함)에 맞춘다. */
export function ruleName(node: string, id: string): string {
  const clean = (s: string) =>
    s
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, "-")
      .replace(/-+/g, "-")
      .replace(/^-|-$/g, "");
  return `hw-${clean(node)}-${clean(id)}`.slice(0, 63).replace(/-+$/, "");
}

/** "이 부품 경보 만들기" — 규칙 편집기가 `when`을 식 파서로 풀어 채운다(약속 문서). */
export function ruleLink(node: string, row: { kind: ComponentKind; id: string }): string {
  const e = encodeURIComponent;
  return `/alerts/rules/-new?when=${e(alertExpr(row.kind))}&nodes=${e(node)}&name=${e(ruleName(node, row.id))}`;
}

const UNIT: Record<S["Unit"], string> = {
  celsius: "°C",
  rpm: "RPM",
  volts: "V",
  watts: "W",
  amps: "A",
  percent: "%",
};
const DIGITS: Record<S["Unit"], number> = {
  celsius: 0,
  rpm: 0,
  volts: 2,
  watts: 0,
  amps: 1,
  percent: 0,
};

/** 센서 값 글("47 °C", "12.05 V", "5400 RPM"). 값이 없으면 빈 글 */
export function readingText(row: Pick<HwRow, "value" | "unit">): string {
  if (row.value === undefined || row.value === null) return "";
  if (!row.unit) return String(Math.round(row.value * 100) / 100);
  const n = row.value.toFixed(DIGITS[row.unit]);
  return `${n} ${UNIT[row.unit]}`;
}

/** 원천 줄 차례(서버 종류 순) */
export const SOURCE_ORDER: SourceKind[] = ["hwmon", "edac", "smart", "mdraid", "ipmi", "redfish"];

/** 몇 초 전(언어의 상대 시각 — "12초 전", "12 seconds ago") */
export function agoText(at: number, now: number, language: string): string {
  const secs = Math.max(0, Math.round(now / 1000 - at));
  const fmt = new Intl.RelativeTimeFormat(language, { numeric: "always", style: "short" });
  if (secs < 60) return fmt.format(-secs, "second");
  if (secs < 3600) return fmt.format(-Math.floor(secs / 60), "minute");
  if (secs < 86400) return fmt.format(-Math.floor(secs / 3600), "hour");
  return fmt.format(-Math.floor(secs / 86400), "day");
}

/** 탭이 보이고 문서가 보일 때만 다시 묻는다(react-query `refetchInterval`). */
export function pollInterval(): number | false {
  return typeof document !== "undefined" && document.hidden ? false : HARDWARE_POLL_MS;
}
