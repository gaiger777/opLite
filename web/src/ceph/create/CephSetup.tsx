// Ceph 세우기(만들기 개편 CX-11): 작성기 화면(`setup.tsx`)에서 고르고, "세우기"를 누르면 같은 화면이 진행 지도가 된다 — 요청을
// 지금 차례 그대로 하나씩 내고(`POST /ceph` → 모니터 하나씩 → OSD → 풀 → 클라이언트) 앞 단계의 Task가 끝나야 다음을 낸다(OSD·
// 클라이언트는 한꺼번에). 실패하면 거기서 멈추고 까닭과 "다시"(첫 세우기는 옛 마법사처럼 노드만 보냄). 이미 된 단계(지금 상태 —
// Ceph 준비됨·그 노드의 모니터·같은 이름의 풀)는 건너뛴다.
import { useQueryClient } from "@tanstack/react-query";
import { Check, Circle, Loader2, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { CephView, Node, Task } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { CEPH_KEY, INIT_STAGES } from "@/ceph/ceph";
import { cephSpec, type CephStep, type CephWorld, initialCeph } from "@/ceph/create/setup";
import { Button } from "@/components/ui/button";
import { Composer } from "@/composer/Composer";
import { errorMessage } from "@/i18n/errors";
import { cn } from "@/lib/utils";
import { settled } from "@/networks/create/common";
import { trackTask } from "@/tasks/tasks";

type StepState = "done" | "running" | "failed" | "todo";

/** 함께 내도 되는 요청(앞 것을 기다리지 않음) */
const BATCH = new Set(["/ceph/osds", "/ceph/clients"]);

function stepLabel(
  t: ReturnType<typeof useTranslation>["t"],
  s: CephStep,
  name: (id: string) => string,
) {
  switch (s.path) {
    case "/ceph":
      return t("tasks.op.ceph-init", { node: name(s.node) });
    case "/ceph/mons":
      return t("tasks.op.ceph-mon-add", { node: name(s.node) });
    case "/ceph/osds":
      return t("tasks.op.ceph-osd-add", { node: name(s.node), device: s.disk });
    case "/ceph/pools":
      return t("tasks.op.ceph-pool-create", {
        name: s.body.name,
        pool: s.body.pool ?? s.body.name,
        size: s.body.size,
      });
    case "/ceph/clients":
      return t("tasks.op.ceph-client-install", { node: name(s.node) });
  }
}

const ICON: Record<StepState, typeof Check> = {
  done: Check,
  running: Loader2,
  failed: X,
  todo: Circle,
};

/** 진행 지도: 노드 카드마다 그 노드의 단계, 끝에 풀 */
export function CephRun({
  steps,
  ceph,
  nodes,
  onDone,
}: {
  steps: CephStep[];
  ceph: CephView | null;
  nodes: readonly Node[];
  onDone(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const tasks = useList("task");
  const pools = useList("storage-pool");
  // 단계 id → 보낸 Task id, 단계 id → 요청 오류
  const [sent, setSent] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 첫 세우기를 다시 하면 노드만 보낸다(서버가 지난번 망으로 이어서 한다 — 옛 마법사와 같음)
  const [again, setAgain] = useState(false);
  const posting = useRef(false);
  const name = (id: string) => nodes.find((n) => n.id === id)?.name ?? id;
  const taskOf = (s: CephStep): Task | undefined => tasks.data?.find((x) => x.id === sent[s.id]);
  const already = (s: CephStep) =>
    s.path === "/ceph"
      ? ceph?.phase === "ready"
      : s.path === "/ceph/mons"
        ? (ceph?.mons.some((m) => m.node === s.node) ?? false)
        : s.path === "/ceph/pools"
          ? (pools.data?.some((p) => p.name === s.body.name) ?? false)
          : false;
  const stateOf = (s: CephStep): StepState => {
    if (already(s)) {
      return "done";
    }
    if (errors[s.id]) {
      return "failed";
    }
    if (sent[s.id] === undefined) {
      return "todo";
    }
    const state = taskOf(s)?.status.state;
    return state === "failed" ? "failed" : state === "succeeded" ? "done" : "running";
  };
  const states = steps.map(stateOf);
  const at = states.findIndex((x) => x !== "done");
  const failed = steps.filter((_, i) => states[i] === "failed");
  const finished = at === -1;

  async function post(from: number) {
    posting.current = true;
    const first = steps[from]!;
    const group = [first];
    if (BATCH.has(first.path)) {
      for (let i = from + 1; i < steps.length && steps[i]!.path === first.path; i++) {
        if (states[i] === "todo") {
          group.push(steps[i]!);
        }
      }
    }
    try {
      for (const s of group) {
        try {
          const body = s.path === "/ceph" && again ? { node: s.node } : s.body;
          const task = await call(api.POST(s.path, { body } as never));
          trackTask(task as Task, stepLabel(t, s, name));
          setSent((x) => ({ ...x, [s.id]: (task as Task).id }));
        } catch (err) {
          setErrors((x) => ({ ...x, [s.id]: errorMessage(t, err) }));
          break;
        }
      }
    } finally {
      posting.current = false;
      await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
    }
  }

  const current = at === -1 ? "" : `${steps[at]!.id}:${states[at]}`;
  useEffect(() => {
    if (at !== -1 && states[at] === "todo" && failed.length === 0 && !posting.current) {
      void post(at);
    }
    // 지금 단계와 그 상태가 바뀔 때만
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current, failed.length]);

  function retry() {
    const ids = new Set(failed.map((s) => s.id));
    if (ids.has("init")) {
      setAgain(true);
    }
    setSent((x) => Object.fromEntries(Object.entries(x).filter(([k]) => !ids.has(k))));
    setErrors((x) => Object.fromEntries(Object.entries(x).filter(([k]) => !ids.has(k))));
  }

  const init = steps[0]!;
  const initTask = taskOf(init);
  const stage = initTask?.status.progress?.stage;
  const initDone = states[0] === "done" || initTask?.status.state === "succeeded";
  const stageAt = initDone ? INIT_STAGES.length : Math.max(0, INIT_STAGES.indexOf(stage as never));
  const failure = failed[0];
  const failText = failure
    ? failure.path === "/ceph"
      ? t("setupCreate.ceph.failed", {
          error: errors[failure.id] ?? taskOf(failure)?.status.error ?? "",
        })
      : t("setupCreate.ceph.stepFailed", {
          step: stepLabel(t, failure, name),
          error: errors[failure.id] ?? taskOf(failure)?.status.error ?? "",
        })
    : null;
  const byNode = nodes
    .map((n) => ({
      node: n,
      list: steps.map((s, i) => ({ s, i })).filter(({ s }) => "node" in s && s.node === n.id),
    }))
    .filter((x) => x.list.length > 0);
  const rest = steps.map((s, i) => ({ s, i })).filter(({ s }) => !("node" in s));
  const row = ({ s, i }: { s: CephStep; i: number }) => {
    const Icon = ICON[states[i]!];
    return (
      <li
        key={s.id}
        data-state={states[i]}
        aria-current={i === at ? "step" : undefined}
        className={cn(
          "flex items-start gap-2 text-sm",
          states[i] === "failed" && "text-destructive",
          states[i] === "todo" && "text-muted-foreground",
        )}
      >
        <Icon
          aria-hidden
          className={cn(
            "mt-0.5 size-4 shrink-0",
            states[i] === "running" && "motion-safe:animate-spin",
          )}
        />
        <span className="min-w-0 [overflow-wrap:anywhere]">
          {stepLabel(t, s, name)}
          <span className="sr-only"> — {t(`setupCreate.state.${states[i]}`)}</span>
        </span>
      </li>
    );
  };

  return (
    <section aria-labelledby="ceph-run-title" className="flex flex-col gap-4">
      <h2 id="ceph-run-title" className="text-lg font-semibold">
        {t("setupCreate.ceph.running")}
      </h2>
      <p role="status" aria-live="polite" className="sr-only">
        {finished
          ? t("setupCreate.ceph.done")
          : !failure && at !== -1
            ? stepLabel(t, steps[at]!, name)
            : ""}
      </p>
      {at === 0 && (
        <ol aria-label={t("setupCreate.ceph.stages")} className="flex flex-col gap-1 text-sm">
          {INIT_STAGES.map((s, i) => (
            <li
              key={s}
              aria-current={!initDone && !failure && i === stageAt ? "step" : undefined}
              className={
                i < stageAt
                  ? "text-muted-foreground line-through"
                  : i === stageAt && !failure
                    ? "font-medium"
                    : undefined
              }
            >
              {t(`tasks.cephStage.${s}`)}
            </li>
          ))}
        </ol>
      )}
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
        {byNode.map(({ node, list }) => (
          <div
            key={node.id}
            role="group"
            aria-label={node.name}
            className="rounded-xl border bg-card p-3"
          >
            <p className="mb-2 font-medium">{node.name}</p>
            <ul className="flex flex-col gap-1.5">{list.map(row)}</ul>
          </div>
        ))}
        {rest.length > 0 && (
          <div
            role="group"
            aria-label={t("setupCreate.ceph.pool")}
            className="rounded-xl border bg-card p-3"
          >
            <p className="mb-2 font-medium">{t("setupCreate.ceph.pool")}</p>
            <ul className="flex flex-col gap-1.5">{rest.map(row)}</ul>
          </div>
        )}
      </div>
      {failText && (
        <p role="alert" className="text-sm text-destructive">
          {failText}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {failure && (
          <Button variant="outline" onClick={retry}>
            {t("ceph.retry")}
          </Button>
        )}
        {(finished || failure) && (
          <Button variant={finished ? "default" : "ghost"} onClick={onDone}>
            {t(finished ? "setupCreate.finish" : "setupCreate.stop")}
          </Button>
        )}
      </div>
    </section>
  );
}

/** Ceph가 없을 때 관리자에게: 작성기 → 진행 지도 */
export function CephSetup({
  ceph,
  onStarted,
  onDone,
}: {
  ceph: CephView | null;
  onStarted(): void;
  onDone(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const [steps, setSteps] = useState<CephStep[] | null>(null);
  const ready = settled(nodes) && settled(pools);
  const list = [...(nodes.data ?? [])]
    .filter((n) => !n.spec.witness)
    .sort((a, b) => a.name.localeCompare(b.name));
  const world: CephWorld = { nodes: list, pools: pools.data ?? [] };
  const key = list.map((n) => n.id).join(" ");
  const spec = useMemo(
    () =>
      cephSpec(
        t,
        list,
        (c) => initialCeph(c.world),
        (s) => {
          setSteps(s);
          onStarted();
        },
      ),
    // 노드 지도·문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, key],
  );
  if (steps) {
    return <CephRun steps={steps} ceph={ceph} nodes={list} onDone={onDone} />;
  }
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={{ world, perms, folder: "", ready }}
      action={t("setupCreate.ceph.run")}
    />
  );
}
