// 자원의 값 묶음(계획 75, 대시보드 2차 리뷰 1에서 다시 짬): 자세히 판·클러스터 정보·노드 자세히가 같은 묶음을 쓴다. 규칙은 홈
// 전체와 같다 — **고정 값은 숫자**(`facts`: "할당"·"실행 중"·"전체 용량"), **막대는 지금 쓰는 양만**(`rows`: "사용").
// "할당"은 어디서나 있는 모든 VM의 몫(꺼진 것도, 템플릿 빼고 — 서버가 알려 줄 때만 보인다)이고, 켜져 있는 VM의 몫은 "실행
// 중"이다(오버커밋 주의·위험은 이 값에만 붙는다). 문구는 늦게 읽는 `physical.*`(physical/i18n)와 공용 `meter.*`·`home.*`다.
import type { TFunction } from "i18next";

import type { MeterRow } from "@/components/UsageMeter";
import { formatBytes, formatCapacity } from "@/lib/format";
import type { LimitTotals, NodeLimits } from "@/overcommit/model";
import { type CapacityRow, LEGACY_CPU_WARN_RATIO, type Measure } from "@/physical/capacity";

/** 숫자 사실 하나. `ratio`는 값 ÷ 전체("×1.6"으로 덧붙인다): `risk`면 한도에 가까울 때 주의·위험 색과 글 */
export interface Fact {
  name: string;
  text: string;
  ratio?: { value: number; total: number; limit?: number; risk: boolean };
  /** 값 뒤 옅은 덧붙임("물리 8 × 4배") */
  sub?: string;
  /** 한도를 넘음(계획 86 — "초과" 꼬리표가 배수를 대신한다) */
  over?: boolean;
  /** 값 뒤 중립 알림("모두 켜면 넘음") */
  hint?: string;
}

/** 배수 짧은 글(화면 문구): 400 → "4", 450 → "4.5", 125 → "1.25" */
export function shortRatio(pct: number): string {
  return String(pct / 100);
}

/** CPU 할당 가능의 덧붙임: "물리 8 × 4배", 덮어쓴 노드는 "물리 8 · 이 노드 8배" */
export function cpuLimitSub(t: TFunction, l: NodeLimits): string {
  return t(l.source === "node" ? "home.oc.nodeCpu" : "home.oc.physCpu", {
    threads: l.shared_threads,
    ratio: shortRatio(l.cpu_pct),
  });
}

/**
 * 메모리 할당 가능의 덧붙임: "물리 16 GiB × 1배", 덮어쓴 노드는 "물리 16 GiB · 이 노드 1.2배". 호스트 예약(계획 147)이
 * 있으면 "물리 16 GiB − 호스트 예약 1.8 GiB × 1배"(옛 서버는 칸이 없어 예약 없이).
 */
export function memoryLimitSub(t: TFunction, l: NodeLimits): string {
  const reserve = l.host_reserve_mib ?? 0;
  const node = l.source === "node";
  const key =
    reserve > 0
      ? node
        ? "home.oc.nodeMemoryReserve"
        : "home.oc.physMemoryReserve"
      : node
        ? "home.oc.nodeMemory"
        : "home.oc.physMemory";
  return t(key, {
    memory: formatCapacity(l.normal_memory_mib),
    reserve: formatCapacity(reserve),
    ratio: shortRatio(l.memory_pct),
  });
}

/** 노드 메모리 칸의 호스트 예약(계획 147) 꼴: 예약, 출처, VM에 줄 수 있는 몫과 거기 할당한 것, 넘침 */
export interface HostReserveFacts {
  reserve: number;
  auto: boolean;
  /** VM에 줄 수 있는 보통 메모리(노드 메모리 − hugepages 풀 − 예약) */
  forVms: number;
  /** 자리 잡은 VM의 보통 메모리(hugepages VM 빼고) */
  allocated: number;
  /** 할당이 VM 몫을 넘어 예약까지 들어왔다 */
  over: boolean;
}

/** 용량의 메모리 칸으로 호스트 예약 꼴(서버가 칸을 주지 않으면 — 옛 서버 — 없음) */
export function hostReserveFacts(m: {
  total_mib: number;
  reserved_mib: number;
  allocated_mib: number;
  allocated_hugepages_mib?: number;
  host_reserve_mib?: number;
  host_reserve_source?: "auto" | "node";
}): HostReserveFacts | undefined {
  if (m.host_reserve_mib == null) {
    return undefined;
  }
  const forVms = Math.max(0, m.total_mib - m.reserved_mib - m.host_reserve_mib);
  const allocated = m.allocated_mib - (m.allocated_hugepages_mib ?? 0);
  return {
    reserve: m.host_reserve_mib,
    auto: m.host_reserve_source !== "node",
    forVms,
    allocated,
    over: allocated > forVms,
  };
}

/**
 * 한도 줄 둘(계획 86 설계 §3.3): **할당** = 켜기로 된 VM의 몫 ÷ 할당 가능(물리 × 배율 — 넘으면 "초과", 가까우면 주의·위험),
 * **만든 VM 전체** = 꺼진 것까지(중립, 할당 가능을 넘으면 "모두 켜면 넘음"). `l`은 노드의 한도나 합(합은 `sub`를 부르는 쪽이 준다).
 */
export function limitFacts(
  t: TFunction,
  resource: "cpu" | "memory",
  l: NodeLimits | LimitTotals,
  { sub, over }: { sub?: string; over: boolean },
): Fact[] {
  const cpu = resource === "cpu";
  const used = cpu ? l.vcpus_committed : l.memory_committed_mib;
  const limit = cpu ? l.vcpus_allocatable : l.memory_allocatable_mib;
  const defined = cpu ? l.vcpus_defined : l.memory_defined_mib;
  const facts: Fact[] = [
    {
      name: t("meter.allocated"),
      text: cpu
        ? t("home.cpuAllocShort", { vcpus: used, threads: limit })
        : of(formatCapacity, used, limit),
      ratio: { value: used, total: limit, limit: 1, risk: true },
      sub,
      over,
    },
  ];
  if (defined !== undefined) {
    facts.push({
      name: t("home.oc.defined"),
      text: cpu ? t("home.oc.vcpus", { count: defined }) : formatCapacity(defined),
      hint: defined > limit ? t("home.oc.allOn") : undefined,
    });
  }
  return facts;
}

export interface MeterParts {
  facts: Fact[];
  /** 지금 쓰는 양(막대) */
  rows: MeterRow[];
  note?: string;
}

const of = (format: (n: number) => string, value: number, total: number) =>
  `${format(value)} / ${format(total)}`;

/**
 * CPU: 할당(있는 모든 VM ÷ 논리 CPU 전체 — 넘쳐도 위험이 아니다), 실행 중(공유 vCPU ÷ 공유 스레드, ×4까지는 정상 — 넘침 주의는
 * 여기에만), 사용(지난 1분 노드 전체 사용률 — 막대). 전용은 덧붙임 글. 오버커밋 한도가 있으면(계획 86 `limits`) 할당·실행 중 대신
 * 한도 줄 둘(`limitFacts`)이다.
 */
export function cpuMeter(
  t: TFunction,
  row: Pick<CapacityRow, "cpu" | "cpuThreads" | "cpuUsePct" | "cpuDedicated" | "limits">,
): MeterParts {
  const facts: Fact[] = [];
  if (row.limits) {
    facts.push(
      ...limitFacts(t, "cpu", row.limits, {
        sub: cpuLimitSub(t, row.limits),
        over: row.limits.over_cpu,
      }),
    );
  } else if (row.cpu.defined !== undefined) {
    facts.push({
      name: t("meter.allocated"),
      text: t("home.cpuAllocShort", { vcpus: row.cpu.defined, threads: row.cpuThreads }),
      ratio: { value: row.cpu.defined, total: row.cpuThreads, risk: false },
    });
  }
  if (!row.limits) {
    facts.push({
      name: t("home.running"),
      text: t("physical.bar.cpu", { allocated: row.cpu.allocated ?? 0, total: row.cpu.total }),
      ratio: {
        value: row.cpu.allocated ?? 0,
        total: row.cpu.total,
        limit: LEGACY_CPU_WARN_RATIO,
        risk: true,
      },
    });
  }
  const rows: MeterRow[] = [];
  if (row.cpuUsePct !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: row.cpuUsePct,
      total: 100,
      text: t("physical.bar.nodeWide"),
    });
  }
  return {
    facts,
    rows,
    note: row.cpuDedicated ? t("physical.bar.dedicated", row.cpuDedicated) : undefined,
  };
}

/**
 * 메모리(MiB): 할당(있는 모든 VM), 실행 중(켜진 VM — 넘치면 주의), 사용(막대) — 모두 노드 전체 메모리에 대해. 오버커밋 한도가
 * 있으면(`limits`) 할당·실행 중 대신 한도 줄 둘이다(사용 막대는 늘 물리 기준).
 */
export function memoryMeter(t: TFunction, m: Measure, limits?: NodeLimits): MeterParts {
  const facts: Fact[] = [];
  if (limits) {
    facts.push(
      ...limitFacts(t, "memory", limits, {
        sub: memoryLimitSub(t, limits),
        over: limits.over_memory,
      }),
    );
  } else {
    if (m.defined !== undefined) {
      facts.push({
        name: t("meter.allocated"),
        text: of(formatCapacity, m.defined, m.total),
        ratio: { value: m.defined, total: m.total, risk: false },
      });
    }
    facts.push({
      name: t("home.running"),
      text: of(formatCapacity, m.allocated ?? 0, m.total),
      ratio: { value: m.allocated ?? 0, total: m.total, risk: true },
    });
  }
  const rows: MeterRow[] = [];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatCapacity, m.used, m.total),
    });
  }
  return { facts, rows };
}

/** 스토리지(바이트): 전체 용량, 할당(만든 디스크 크기의 합), 사용(막대). 풀이 없으면 글만 */
export function storageMeter(t: TFunction, m: Measure): MeterParts {
  if (m.total <= 0 && !m.allocated) {
    return { facts: [], rows: [], note: t("physical.bar.noStorage") };
  }
  const facts: Fact[] = [
    { name: t("home.capacityTotal"), text: formatBytes(m.total) },
    {
      name: t("meter.allocated"),
      text: formatBytes(m.allocated ?? 0),
      ratio: { value: m.allocated ?? 0, total: m.total, risk: false },
    },
  ];
  const rows: MeterRow[] = [];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatBytes, m.used, m.total),
    });
  }
  return { facts, rows };
}
