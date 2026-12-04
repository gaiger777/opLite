// VM 하나의 사용량 보기(계획 87-6 — 설계 §10.4)의 순수 셈: 할당 구간 → 계단, 바뀐 곳·보류 표시, 막대 단위 기본값.
import type { Period, Step, UsageDisk, UsageSegment } from "@/usage/api";

/** 계단 한 칸: [from, until) 동안 값 하나, 꺼져 있었는지 */
export interface Stair {
  from: number;
  until: number;
  value: number;
  off: boolean;
}

/**
 * 구간 → 계단(설계 §10.4 — 점 수 = 바뀜 수). 값과 전원이 같은 이웃 구간은 한 칸으로 잇는다(다른 칸이 바뀐 구간 경계는 이
 * 줄에서 보이지 않게). 지운 뒤의 구간은 그리지 않는다.
 */
export function stairs<T extends { from_ms: number; until_ms: number; power: string }>(
  items: readonly T[],
  pick: (item: T) => number,
): Stair[] {
  const out: Stair[] = [];
  for (const item of items) {
    if (item.power === "deleted" || item.until_ms <= item.from_ms) {
      continue;
    }
    const value = pick(item);
    const off = item.power !== "running";
    const last = out.at(-1);
    if (last && last.until === item.from_ms && last.value === value && last.off === off) {
      last.until = item.until_ms;
    } else {
      out.push({ from: item.from_ms, until: item.until_ms, value, off });
    }
  }
  return out;
}

export type Field = "vcpus" | "memory";

/** 바뀐 곳 하나: 그 칸의 값이 바뀐 구간의 시작 */
export interface Change {
  at: number;
  field: Field;
  from: number;
  to: number;
  segment: UsageSegment;
}

const VALUE: Record<Field, (s: UsageSegment) => number> = {
  vcpus: (s) => s.vcpus,
  memory: (s) => s.memory_mib,
};

/** 칸 하나(vCPU·메모리)의 바뀐 곳(앞 구간과 값이 다른 구간의 시작). 첫 구간은 바뀜이 아니다. */
export function changes(segments: readonly UsageSegment[], field: Field): Change[] {
  const out: Change[] = [];
  const live = segments.filter((s) => s.power !== "deleted");
  for (let i = 1; i < live.length; i += 1) {
    const before = VALUE[field](live[i - 1]!);
    const after = VALUE[field](live[i]!);
    if (before !== after) {
      out.push({ at: live[i]!.from_ms, field, from: before, to: after, segment: live[i]! });
    }
  }
  return out;
}

/** 보류 값 하나(◇ "다음 재시작 때"): 그 구간 동안 스펙이 실효와 달랐다 */
export interface Pending {
  from: number;
  until: number;
  field: Field;
  value: number;
}

/** 보류 값이 있는 구간(이웃한 같은 값은 잇는다) */
export function pendings(segments: readonly UsageSegment[], field: Field): Pending[] {
  const out: Pending[] = [];
  for (const s of segments) {
    const value = field === "vcpus" ? s.configured_vcpus : s.configured_memory_mib;
    if (value === undefined || value === null || s.power === "deleted") {
      continue;
    }
    const last = out.at(-1);
    if (last && last.until === s.from_ms && last.value === value) {
      last.until = s.until_ms;
    } else {
      out.push({ from: s.from_ms, until: s.until_ms, field, value });
    }
  }
  return out;
}

/** 디스크 볼륨마다의 크기 계단(볼륨이 처음 붙은 차례) */
export function diskLanes(
  disks: readonly UsageDisk[],
): { volume: string; name: string; stairs: Stair[] }[] {
  const order: string[] = [];
  const by = new Map<string, UsageDisk[]>();
  for (const d of [...disks].sort((a, b) => a.from_ms - b.from_ms)) {
    if (!by.has(d.volume)) {
      by.set(d.volume, []);
      order.push(d.volume);
    }
    by.get(d.volume)!.push(d);
  }
  return order.map((volume) => {
    const items = by.get(volume)!;
    return {
      volume,
      name: items.at(-1)!.name,
      stairs: stairs(items, (d) => d.size_bytes),
    };
  });
}

/** 막대 단위의 길이(ms — 달은 31일로 어림, 점 수 한도 셈에만) */
const STEP_MS: Record<Step, number> = {
  hour: 3_600_000,
  day: 86_400_000,
  week: 604_800_000,
  month: 31 * 86_400_000,
  year: 366 * 86_400_000,
};

/** 서버가 한 답에 주는 단계 점 수의 한도(넘으면 400) */
export const MAX_POINTS = 1000;

/** 그 단계로 이 창을 자르면 점이 한도 안인지 */
export function stepFits(step: Step, from: number, until: number): boolean {
  return Math.ceil((until - from) / STEP_MS[step]) <= MAX_POINTS;
}

/**
 * 막대 단위 기본값(설계 §10.4): 1시간·1일 → 시간별, 1주·1달 → 날별, 1년 → 달별. 달력 기간도 같은 길이로, 사용자 지정은 길이로
 * (2일까지 시간, 62일까지 날, 그 위 달).
 */
export function defaultStep(period: Period): Step {
  switch (period.id) {
    case "1h":
    case "1d":
    case "today":
    case "yesterday":
      return "hour";
    case "1w":
    case "1mo":
    case "this_week":
    case "prev_week":
    case "this_month":
    case "prev_month":
      return "day";
    case "1y":
    case "this_year":
    case "prev_year":
      return "month";
    case "custom": {
      const days = (period.until - period.from) / 86_400_000;
      return days <= 2 ? "hour" : days <= 62 ? "day" : "month";
    }
  }
}
