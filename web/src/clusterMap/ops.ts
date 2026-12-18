// 지도의 실시간 작업(계획 133): HA 복구·HA 검사·최적 배치 실행을 이미 오는 노드·VM·Task 목록과 `/placement`의 적용한 옮기기로
// 묶는다(서버 변경 없음). 순수 함수 — 그림을 그린 뒤 늦게 받는 조각(지도 칸 예산)이다.
import type { Node, PlacementMove, Task, Vm } from "@/api/types";
import { type ClusterModel, isHa, type MapMove } from "@/clusterMap/model";
import { migrationPercent } from "@/tasks/tasks";

/** 다 끝난 실행을 마지막 일 뒤로 더 보이는 시간 */
export const LINGER_MS = 5 * 60_000;
/** 기록 Task(HA 복구·검사 대응)를 실행으로 보는 창 */
export const RECENT_MS = 30 * 60_000;

/**
 * 옮기기 하나의 단계: 기다림(받을 노드 없음·차례 기다림 `queued`) → 끄는 중(검사의 끄기 요청) → 잡음(받을 노드 정함) →
 * 옮기는 중(라이브) → 시작 → 완료·실패
 */
export type OpStage =
  "waiting" | "queued" | "stopping" | "assigned" | "running" | "starting" | "done" | "failed";

export interface OpStep {
  vm: string;
  vmName: string;
  from: string;
  /** 받을 노드(아직 모르면 `null`) */
  to: string | null;
  stage: OpStage;
  /** 옮기는 중 디스크 복사 %(모르면 `null`) */
  progress: number | null;
  task: string | null;
}

export interface OpRun {
  /** `ha:<노드>` · `check:<노드>:<검사>` · `placement` */
  key: string;
  kind: "ha" | "check" | "placement";
  /** HA: 죽은 노드, 검사: 그 노드, 배치: 없음 */
  node: string | null;
  check?: string;
  /** 검사 대응(`warn`·`migrate`·`restart_elsewhere`·`fence`) — 대응 기록이 있을 때 */
  action?: string;
  /** 관찰 모드(대응하지 않고 적기만) */
  observe?: boolean;
  /** 검사가 지금 실패 중 */
  failing?: boolean;
  /** 대응 기록 Task가 실패(대응하지 못함) */
  failed?: boolean;
  steps: OpStep[];
  /** 대응한 VM 중 볼 수 없는 수(이름을 보이지 않는다) */
  hidden: number;
  done: number;
  active: boolean;
  /** 마지막 일의 때(유닉스 ms) */
  at: number;
}

/** 노드 꼬리표: HA 복구 중(N/M) 또는 검사 실패 */
export interface NodeOp {
  kind: "recovery" | "check";
  done: number;
  total: number;
}

export interface LiveOps {
  runs: OpRun[];
  /** 지도 화살표(라이브 마이그레이션 중인 VM은 빼고 — 그 화살표가 이미 있다) */
  moves: MapMove[];
  nodes: Map<string, NodeOp>;
}

export interface OpsInput {
  nodes: readonly Node[];
  vms: readonly Vm[];
  tasks: readonly Task[];
  /** 화면이 본 적용한 배치 옮기기(`task`가 있는 것) */
  placed: readonly PlacementMove[];
  standby?: ReadonlySet<string>;
  now: number;
}

const FINAL: ReadonlySet<OpStage> = new Set(["done", "failed"]);

/** UUIDv7의 만든 때(ms) — Task는 만든 때를 따로 적지 않는다 */
function uuidTime(id: string): number {
  return parseInt(id.replace(/-/g, "").slice(0, 12), 16) || 0;
}

function taskAt(t: Task): number {
  return t.status.finished_at ?? t.status.started_at ?? uuidTime(t.id);
}

/** 받을 노드 `to`로 놓인 VM의 단계(다른 곳으로 또 옮겼으면 `null`) */
function placedStage(vm: Vm, to: string): OpStage | null {
  if (vm.spec.node !== to) {
    return null;
  }
  switch (vm.status.phase) {
    case "running":
      return "done";
    case "failed":
      return "failed";
    case "stopped":
      return vm.spec.power === "stopped" ? "done" : "assigned";
    default:
      return "starting";
  }
}

function migratingStep(vm: Vm, from: string, tasks: ReadonlyMap<string, Task>): OpStep | null {
  const m = vm.status.migration;
  if (!m) {
    return null;
  }
  return {
    vm: vm.id,
    vmName: vm.name,
    from,
    to: m.node,
    stage: "running",
    progress: migrationPercent(tasks.get(m.task)?.status.progress),
    task: m.task,
  };
}

function finish(run: Omit<OpRun, "done" | "active">, live = false): OpRun {
  const done = run.steps.filter((s) => s.stage === "done").length;
  return { ...run, done, active: live || run.steps.some((s) => !FINAL.has(s.stage)) };
}

const shown = (run: OpRun, now: number) => run.active || now - run.at < LINGER_MS;

export function liveOps(input: OpsInput): LiveOps {
  const { now } = input;
  const vmById = new Map(input.vms.map((v) => [v.id, v]));
  const vmByName = new Map(input.vms.map((v) => [v.name, v]));
  const taskById = new Map(input.tasks.map((t) => [t.id, t]));
  const recent = input.tasks.filter((t) => now - taskAt(t) < RECENT_MS);
  const runs: OpRun[] = [];

  for (const n of input.nodes) {
    // HA 복구: 꺼진 노드(전원 관리의 대기·얼린 종료는 아님 — HA가 옮기지 않는다)에 남은 켜 둘 HA VM, 그리고 그 노드에서
    // 옮긴 기록
    const down =
      !n.status.online && !input.standby?.has(n.id) && n.status.shutdown?.action !== "freeze";
    const steps: OpStep[] = [];
    let at = 0;
    if (down) {
      for (const vm of input.vms) {
        if (!vm.spec.template && vm.spec.node === n.id && vm.spec.power === "running" && isHa(vm)) {
          steps.push({
            vm: vm.id,
            vmName: vm.name,
            from: n.id,
            to: null,
            stage: "waiting",
            progress: null,
            task: null,
          });
        }
      }
    }
    for (const t of recent) {
      const op = t.spec.op;
      const vm = vmById.get(t.spec.target);
      if (
        op.kind !== "vm-ha-recover" ||
        op.from !== n.id ||
        !vm ||
        steps.some((s) => s.vm === vm.id)
      ) {
        continue;
      }
      const stage = placedStage(vm, t.spec.node);
      if (stage) {
        at = Math.max(at, taskAt(t));
        steps.push({
          vm: vm.id,
          vmName: vm.name,
          from: n.id,
          to: t.spec.node,
          stage,
          progress: null,
          task: t.id,
        });
      }
    }
    if (steps.length > 0) {
      runs.push(finish({ key: `ha:${n.id}`, kind: "ha", node: n.id, steps, hidden: 0, at }));
    }

    // HA 검사: 지금 실패 중인 검사, 대응 기록(가장 새 것), 끄기 요청 중인 VM
    const checks = new Map<string, Omit<OpRun, "done" | "active"> & { live: boolean }>();
    const runOf = (name: string) => {
      let r = checks.get(name);
      if (!r) {
        r = {
          key: `check:${n.id}:${name}`,
          kind: "check",
          node: n.id,
          check: name,
          steps: [],
          hidden: 0,
          at: 0,
          live: false,
        };
        checks.set(name, r);
      }
      return r;
    };
    for (const c of n.status.checks ?? []) {
      if (c.state === "failing") {
        const r = runOf(c.name);
        r.live = true;
        r.failing = true;
        r.at = Math.max(r.at, (c.since ?? 0) * 1000);
      }
    }
    const records = recent
      .filter(
        (t) =>
          t.spec.node === n.id &&
          (t.spec.op.kind === "ha-check" || t.spec.op.kind === "ha-check-observe"),
      )
      .sort((a, b) => taskAt(a) - taskAt(b));
    for (const t of records) {
      const op = t.spec.op;
      if (op.kind !== "ha-check" && op.kind !== "ha-check-observe") {
        continue;
      }
      const r = runOf(op.check);
      r.at = Math.max(r.at, taskAt(t));
      r.observe = op.kind === "ha-check-observe";
      r.action = op.kind === "ha-check" ? op.action : op.would;
      r.failed = t.status.state === "failed";
      r.steps = [];
      r.hidden = 0;
      for (const name of op.kind === "ha-check" ? (op.vms ?? []) : []) {
        const vm = vmByName.get(name);
        if (!vm) {
          r.hidden += 1;
          continue;
        }
        const live = migratingStep(vm, n.id, taskById);
        const evict = vm.status.ha?.evict?.from === n.id;
        const stage: OpStage | null = live
          ? null
          : evict
            ? "stopping"
            : vm.spec.node === n.id
              ? "waiting"
              : vm.spec.node
                ? placedStage(vm, vm.spec.node)
                : null;
        if (live) {
          r.steps.push(live);
        } else if (stage) {
          r.steps.push({
            vm: vm.id,
            vmName: vm.name,
            from: n.id,
            to: evict ? null : (vm.spec.node ?? null),
            stage,
            progress: null,
            task: null,
          });
        }
      }
    }
    for (const vm of input.vms) {
      const e = vm.status.ha?.evict;
      if (e?.from === n.id) {
        const r = runOf(e.check);
        r.live = true;
        r.action ??= "restart_elsewhere";
        if (!r.steps.some((s) => s.vm === vm.id)) {
          r.steps.push({
            vm: vm.id,
            vmName: vm.name,
            from: n.id,
            to: null,
            stage: "stopping",
            progress: null,
            task: null,
          });
        }
      }
    }
    for (const { live, ...r } of checks.values()) {
      runs.push(finish(r, live));
    }
  }

  // 최적 배치: 적용한(auto면 한) 옮기기의 마이그레이션 Task
  const steps: OpStep[] = [];
  let at = 0;
  for (const m of input.placed) {
    const t = m.task ? taskById.get(m.task) : undefined;
    const vm = vmById.get(m.vm);
    if (!t || !vm) {
      continue;
    }
    const state = t.status.state;
    if (state === "succeeded" || state === "failed") {
      at = Math.max(at, taskAt(t));
    }
    steps.push({
      vm: m.vm,
      vmName: vm.name,
      from: m.from,
      to: m.to,
      stage:
        state === "succeeded"
          ? "done"
          : state === "failed"
            ? "failed"
            : state === "running"
              ? "running"
              : "queued",
      progress: state === "running" ? migrationPercent(t.status.progress) : null,
      task: t.id,
    });
  }
  if (steps.length > 0) {
    steps.sort((a, b) => a.vmName.localeCompare(b.vmName));
    runs.push(finish({ key: "placement", kind: "placement", node: null, steps, hidden: 0, at }));
  }

  const out = runs.filter((r) => shown(r, now));
  const moves: MapMove[] = [];
  const nodes = new Map<string, NodeOp>();
  for (const r of out) {
    for (const s of r.steps) {
      // 라이브 옮기기 중이면 마이그레이션 화살표가 이미 있다
      if (s.to && s.to !== s.from && !vmById.get(s.vm)?.status.migration) {
        moves.push({
          key: `op:${r.key}:${s.vm}`,
          kind: "op",
          vm: s.vm,
          vmName: s.vmName,
          from: s.from,
          to: s.to,
          progress: s.progress,
          stage: s.stage,
          task: s.task,
          recommendation: null,
        });
      }
    }
    if (r.node && r.active && (r.kind === "ha" || (r.failing && !nodes.has(r.node)))) {
      nodes.set(r.node, {
        kind: r.kind === "ha" ? "recovery" : "check",
        done: r.done,
        total: r.steps.length,
      });
    }
  }
  return { runs: out, moves, nodes };
}

/** 모델에 얹기: `op` 화살표를 더하고 같은 VM의 추천은 뺀다, 노드에 꼬리표 자료 */
export function withOps(model: ClusterModel, ops: LiveOps): ClusterModel {
  if (ops.moves.length === 0 && ops.nodes.size === 0) {
    return model;
  }
  const busy = new Set(ops.moves.map((m) => m.vm));
  return {
    ...model,
    moves: [
      ...model.moves.filter((m) => m.kind !== "recommendation" || !busy.has(m.vm)),
      ...ops.moves,
    ],
    nodes: model.nodes.map((n) => (ops.nodes.has(n.id) ? { ...n, op: ops.nodes.get(n.id) } : n)),
  };
}
