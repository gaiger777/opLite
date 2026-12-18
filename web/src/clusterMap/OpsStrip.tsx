// 지도 위 "진행 중 작업" 띠(계획 133): HA 복구·HA 검사·최적 배치 실행을 한 줄씩. Task 목록·시계·화면이 본 적용한 배치
// 옮기기로 `liveOps`를 셈해 쪽에 알리고(화살표·노드 꼬리표) 띠를 그린다. 그림을 그린 뒤 늦게 받는 조각이다.
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Node, PlacementMove, PlacementStatus, Task, Vm } from "@/api/types";
import { type LiveOps, liveOps, type OpRun, type OpStep } from "@/clusterMap/ops";

export { withOps } from "@/clusterMap/ops";

/** 시계(남김 창·"n초째"를 다시 셈) */
const TICK_MS = 5000;
/** 실행 하나에 보이는 옮기기 줄 수 */
const MAX_STEPS = 6;

export interface OpsStripProps {
  nodes: readonly Node[];
  vms: readonly Vm[];
  placement: PlacementStatus | null | undefined;
  standby?: ReadonlySet<string>;
  /** 그림이 쓸 것(화살표·꼬리표)이 바뀔 때만 */
  onOps(ops: LiveOps | null): void;
  /** 실행 줄: 그 노드로 맞추고 서랍(배치는 첫 옮기기) */
  onRun(run: OpRun, owner: HTMLElement): void;
  onStep(step: OpStep, owner: HTMLElement): void;
  nodeName(id: string): string;
}

export function OpsStrip(props: OpsStripProps) {
  const { t } = useTranslation();
  const tasks = useList("task");
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(id);
  }, []);
  // 적용한 배치 옮기기는 회차마다 게시판에서 사라지므로 이 탭이 본 것을 Task id로 기억한다(메모리에만)
  const [placed, setPlaced] = useState<ReadonlyMap<string, PlacementMove>>(() => new Map());
  const taskList = tasks.data;
  const nextPlaced = remember(placed, props.placement?.recommendations, taskList);
  if (nextPlaced !== placed) {
    setPlaced(nextPlaced);
  }
  const ops = useMemo(
    () =>
      liveOps({
        nodes: props.nodes,
        vms: props.vms,
        tasks: taskList ?? [],
        placed: [...placed.values()],
        standby: props.standby,
        now,
      }),
    [props.nodes, props.vms, taskList, placed, props.standby, now],
  );

  // 그림이 쓰는 것만 견주어 바뀔 때만 알린다 — 시계마다 지도를 다시 배치하지 않게
  const sig = JSON.stringify([ops.moves, [...ops.nodes]]);
  const { onOps } = props;
  useEffect(() => {
    onOps(sig === "[[],[]]" ? null : ops);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sig, onOps]);
  useEffect(() => () => onOps(null), [onOps]);

  if (ops.runs.length === 0) {
    return null;
  }
  return (
    <section
      aria-labelledby="cluster-map-ops"
      className="flex flex-col gap-2 rounded-md border bg-card px-3 py-2"
    >
      <h2 id="cluster-map-ops" className="text-sm font-medium">
        {t("clusterMap.ops.title")}
      </h2>
      <ul className="flex flex-col gap-2">
        {ops.runs.map((run) => (
          <li key={run.key} className="flex flex-col gap-1">
            <button
              type="button"
              className="w-fit text-left text-sm font-medium hover:underline"
              onClick={(e) => props.onRun(run, e.currentTarget)}
            >
              <span className="break-keep">{runTitle(t, run, props.nodeName, now)}</span>
            </button>
            {run.steps.length > 0 && (
              <ul className="flex flex-wrap gap-1.5">
                {run.steps.slice(0, MAX_STEPS).map((s) => (
                  <li key={s.vm}>
                    <button
                      type="button"
                      data-stage={s.stage}
                      className="rounded-full border px-2 py-0.5 text-xs whitespace-nowrap hover:bg-accent"
                      onClick={(e) => props.onStep(s, e.currentTarget)}
                    >
                      {t("clusterMap.ops.step", {
                        vm: s.vmName,
                        to: s.to ? props.nodeName(s.to) : "—",
                        stage:
                          s.progress !== null
                            ? `${s.progress}%`
                            : t(`clusterMap.ops.stage.${s.stage}`),
                      })}
                    </button>
                  </li>
                ))}
                {run.steps.length > MAX_STEPS && (
                  <li className="px-1 text-xs text-muted-foreground">
                    {t("clusterMap.ops.more", { count: run.steps.length - MAX_STEPS })}
                  </li>
                )}
              </ul>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

/**
 * 기억한 배치 옮기기: 게시판의 Task가 적힌 옮기기를 더하고, Task 목록을 알면 거기 없는 것(지운 Task)을 뺀다. 같으면 `prev`.
 */
export function remember(
  prev: ReadonlyMap<string, PlacementMove>,
  recs: readonly PlacementMove[] | undefined,
  tasks: readonly Task[] | undefined,
): ReadonlyMap<string, PlacementMove> {
  const next = new Map(prev);
  for (const m of recs ?? []) {
    if (m.task) {
      next.set(m.task, m);
    }
  }
  if (tasks) {
    const known = new Set(tasks.map((x) => x.id));
    for (const id of next.keys()) {
      if (!known.has(id)) {
        next.delete(id);
      }
    }
  }
  const same = next.size === prev.size && [...next].every(([id, m]) => prev.get(id) === m);
  return same ? prev : next;
}

type Translate = (key: string, o?: Record<string, unknown>) => string;

/** 실행 줄 글: "HA 복구 · n2 · 2/3 완료", "HA 검사 실패 · n2 · bond · 2분째", "최적 배치 실행 · 1/3 완료" */
export function runTitle(t: Translate, run: OpRun, nodeName: (id: string) => string, now: number) {
  const parts = [t(`clusterMap.ops.kind.${run.kind}`)];
  if (run.node) {
    parts.push(nodeName(run.node));
  }
  if (run.check) {
    parts.push(run.check);
  }
  if (run.action) {
    parts.push(t(`clusterMap.ops.action.${run.observe ? "observe" : run.action}`));
  } else if (run.failing && run.at > 0) {
    parts.push(
      t("clusterMap.ops.since", { min: Math.max(0, Math.floor((now - run.at) / 60_000)) }),
    );
  }
  if (run.steps.length > 0) {
    parts.push(t("clusterMap.ops.progress", { done: run.done, total: run.steps.length }));
  }
  if (run.hidden > 0) {
    parts.push(t("clusterMap.ops.hidden", { count: run.hidden }));
  }
  if (run.failed) {
    parts.push(t("clusterMap.ops.failed"));
  } else if (!run.active) {
    parts.push(t("clusterMap.ops.ended"));
  }
  return parts.join(" · ");
}
