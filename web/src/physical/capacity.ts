// 노드별 할당·사용 표(계획 75 §4.1)의 셈: 행(노드마다 CPU·RAM·스토리지의 총·할당·사용), 정렬, "문제만" 거르기. 서버
// `GET /capacity`와 `GET /topology/physical`(장애 포트)을 받는다. 그리기와 떨어진 순수 함수다.
import type { NodeLimits } from "@/overcommit/model";
import type { NodeCapacity, NodePhysical } from "@/physical/api";
import { type DiskSummary, nodeDisks } from "@/physical/disks";

/** 이만큼(%) 넘게 쓰면 문제다(설계 §4.1 "사용 > 90%") */
export const HOT_PERCENT = 90;

/**
 * 오버커밋 한도가 **없는**(옛 동작 — 계획 86 설정 전) 클러스터의 주의 선: 공유 vCPU 오버커밋이 이만큼 넘으면 문제다(리뷰 1 — KVM에서
 * 2~4배는 흔한 정상 운영이라 ×1로는 "문제만"이 쓸모없어진다). 메모리는 ×1을 넘으면 문제다. 한도가 있으면(`limits`) 서버의
 * `over_cpu`·`over_memory`가 이것을 대신한다.
 */
export const LEGACY_CPU_WARN_RATIO = 4;

/** 막대의 값: 총(막대 끝 = 100 %), 할당, 사용(줄마다 막대 하나 — `dashboard/texts.ts`). 모르면 없다. */
export interface Measure {
  total: number;
  /** 자리 잡은(켜져 있는) VM의 몫 — 화면의 "실행 중". 스토리지는 만든 디스크 크기의 합("할당") */
  allocated?: number;
  used?: number;
  /** 있는 모든 VM의 몫(꺼진 것도, 템플릿 빼고) — 화면의 "할당". 옛 서버면 없다 */
  defined?: number;
}

export interface CapacityRow {
  id: string;
  node: string;
  online: boolean;
  /**
   * 공유 스레드(예약·전용 뺀 것) 위의 공유 vCPU(사용 칸 없음 — 노드 사용률은 전용 VM·호스트 몫을 담아 공유 풀의 눈금이 아니다,
   * 리뷰 1). 노드 사용률은 `cpuUsePct`, 전용 할당은 `cpuDedicated`.
   */
  cpu: Measure;
  /** 노드의 논리 CPU 전체(예약·전용 포함) — "할당 n / 전체 vCPU"의 분모 */
  cpuThreads: number;
  cpuOvercommit?: number;
  /** 지난 1분 노드 전체(모든 스레드) CPU 사용률 % */
  cpuUsePct?: number;
  /** 잡힌 전용 CPU / 전용 CPU(전용이 없으면 없음) */
  cpuDedicated?: { used: number; total: number };
  /** MiB */
  memory: Measure;
  memoryOvercommit?: number;
  /** 로컬 풀이 놓인 디스크의 합(바이트, 디스크마다 한 번 — 옛 서버면 풀마다의 합): 할당 = 프로비전 */
  storage: Measure;
  /** 디스크 수·풀 수·VM 디스크 실제 사용·백업 같은 디스크 */
  disk: DiskSummary;
  poolErrors: number;
  faults: number;
  /** 도는 VM이 NIC를 붙였는데 이 노드에 없는 네트워크 수 */
  unreachable: number;
  /** 물리 관계를 받지 못해 링크 상태를 모름(문제 거르기에는 넣지 않는다 — 모든 노드가 걸린다) */
  linkUnknown: boolean;
  /** 오버커밋 한도(계획 86): 할당 가능·켜기로 된 VM의 몫·넘침. 한도가 없거나 옛 서버면 없다(옛 화면 그대로) */
  limits?: NodeLimits;
  problems: Problem[];
}

export type Problem = "offline" | "overcommit" | "hot" | "pool" | "link" | "unreachable";

export type SortKey = "node" | "cpu" | "memory" | "storage";

const pct = (part: number | undefined, total: number) =>
  part === undefined || total <= 0 ? undefined : (part / total) * 100;

/**
 * 행 하나. `physical`은 같은 노드의 물리 관계(없으면 장애 0), `linkKnown`이 거짓이면 물리 관계를 받지 못한 것(링크 "모름").
 */
export function capacityRow(
  n: NodeCapacity,
  physical?: NodePhysical,
  linkKnown = true,
): CapacityRow {
  const shared = Math.max(0, n.cpu.threads - n.cpu.reserved - n.cpu.dedicated_total);
  const cpu: Measure = {
    total: shared,
    allocated: n.cpu.vcpus_shared,
    defined: n.cpu.vcpus_defined,
  };
  const memory: Measure = {
    total: n.memory.total_mib,
    allocated: n.memory.allocated_mib,
    used: n.memory.used_mib,
    defined: n.memory.defined_mib,
  };
  const disk = nodeDisks(n);
  const storage: Measure = { total: disk.total, allocated: disk.provisioned, used: disk.used };
  const poolErrors = n.storage.filter((p) => !p.ready).length;
  // 본딩 구성 포트의 장애는 본딩 하나로 센다(배지·경보와 같은 수). 오프라인 노드의 마지막으로 본 장애는 세지 않는다
  // (`offline`이 이미 있다 — 리뷰 2).
  const live = n.online ? physical : undefined;
  const faults = new Set((live?.impact ?? []).map((i) => i.bond ?? i.port)).size;
  const unreachable = live?.unreachable?.length ?? 0;
  const problems: Problem[] = [];
  if (!n.online) problems.push("offline");
  // 한도가 있으면 서버의 넘침(설정 비율 기준), 없으면 옛 주의 선
  const over = n.limits
    ? n.limits.over_cpu || n.limits.over_memory
    : (n.cpu.overcommit ?? 0) > LEGACY_CPU_WARN_RATIO || (n.memory.overcommit ?? 0) > 1;
  if (over) {
    problems.push("overcommit");
  }
  const hot = [
    n.cpu.use_pct,
    pct(memory.used, memory.total),
    ...n.storage.map((p) => pct(p.used_bytes, p.total_bytes)),
  ];
  if (hot.some((v) => v !== undefined && v > HOT_PERCENT)) problems.push("hot");
  if (poolErrors > 0) problems.push("pool");
  if (faults > 0) problems.push("link");
  if (unreachable > 0) problems.push("unreachable");
  return {
    id: n.id,
    node: n.node,
    online: n.online,
    cpu,
    cpuThreads: n.cpu.threads,
    cpuOvercommit: n.cpu.overcommit,
    cpuUsePct: n.cpu.use_pct,
    cpuDedicated:
      n.cpu.dedicated_total > 0
        ? { used: n.cpu.dedicated_used, total: n.cpu.dedicated_total }
        : undefined,
    memory,
    memoryOvercommit: n.memory.overcommit,
    storage,
    disk,
    poolErrors,
    faults,
    unreachable,
    linkUnknown: !linkKnown,
    limits: n.limits,
    problems,
  };
}

/** 정렬 값: 이름, 또는 할당 ÷ 총(총이 0이면 할당이 있으면 맨 위) */
function load(m: Measure): number {
  const a = m.allocated ?? m.used ?? 0;
  if (m.total <= 0) {
    return a > 0 ? Number.POSITIVE_INFINITY : 0;
  }
  return a / m.total;
}

/** 표의 행: 거르고(문제만) 정렬한다. 수치 열이 같으면 이름 순이다. `physical`이 없으면 링크 "모름"이다. */
export function capacityRows(
  nodes: readonly NodeCapacity[],
  physical: readonly NodePhysical[] | undefined,
  {
    sort = "node",
    desc = false,
    problemsOnly = false,
  }: {
    sort?: SortKey;
    desc?: boolean;
    problemsOnly?: boolean;
  } = {},
): CapacityRow[] {
  const byId = new Map((physical ?? []).map((p) => [p.id, p]));
  const rows = nodes
    .map((n) => capacityRow(n, byId.get(n.id), physical !== undefined))
    .filter((r) => !problemsOnly || r.problems.length > 0);
  const sign = desc ? -1 : 1;
  const name = (a: CapacityRow, b: CapacityRow) => a.node.localeCompare(b.node);
  return rows.sort((a, b) =>
    sort === "node" ? sign * name(a, b) : sign * (load(a[sort]) - load(b[sort])) || name(a, b),
  );
}

/** 할당이 총을 넘는 몫(0~): 넘침 꼬리의 길이 */
export function overflow(m: Measure): number {
  return m.allocated === undefined ? 0 : Math.max(0, m.allocated - m.total);
}
