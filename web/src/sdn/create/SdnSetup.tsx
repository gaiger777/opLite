// SDN(OVN) 세우기(만들기 개편 CX-11, 설계 §11 "SDN 설정" — 서랍 그릇): [중앙 노드](투표 멤버 셋을 미리 고름, 막힌 노드는 까닭과
// 함께)·[첫 노드 주소]·[연결할 노드](chassis — 기본 모두). "설치"를 누르면 지금과 같은 요청을 같은 차례로 낸다 — `POST /sdn
// {node, address?}` → 끝나면 나머지 중앙을 하나씩 `POST /sdn/centrals {node}`(앞 Task가 끝나야 다음) → `POST /sdn/chassis
// {all: true}`(일부만 고르면 `{nodes}`). 실패하면 멈추고 "다시"(첫 세우기는 처음 준 주소를 다시), 첫 노드가 꺼지면 상태 화면의
// 설정 옮기기로 넘긴다.
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Task } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, PickerProps } from "@/composer/types";
import { errorMessage } from "@/i18n/errors";
import { ipFamily } from "@/sdn/ips";
import {
  callWarned,
  INIT_STAGES,
  MAX_CENTRALS,
  nodeBlocker,
  nodeName,
  SDN_KEY,
  type SdnView,
  suggestCentrals,
  useVoters,
} from "@/sdn/sdn";
import { ChassisTable } from "@/sdn/SdnStatusView";
import { trackTask } from "@/tasks/tasks";

export interface SdnValues {
  /** 중앙 노드(첫째가 먼저 세움). null이면 제안(투표 멤버 셋) */
  centrals: string[] | null;
  /** 첫 노드의 중앙 주소(비우면 노드 주소) */
  address: string;
  /** 연결 프로그램(chassis)을 설치할 노드(중앙 말고). null이면 모두 */
  chassis: string[] | null;
}

export interface SdnWorld {
  /** 위트니스 뺀 노드(이름 순) */
  nodes: readonly Node[];
  voters: ReadonlySet<string> | undefined;
}

/** 세우기 계획(요청 차례): 첫 세우기 노드·주소, 나머지 중앙, chassis 본문(없으면 설치하지 않음) */
export interface SdnPlan {
  init: string;
  address?: string;
  rest: string[];
  chassis: { all: true } | { nodes: string[] } | null;
}

type P = PickerProps<SdnValues, SdnWorld>;

export const centralsOf = (v: SdnValues, w: SdnWorld) =>
  (v.centrals ?? suggestCentrals(w.nodes, w.voters)).filter((id) =>
    w.nodes.some((n) => n.id === id && nodeBlocker(n, true) === null),
  );

/** 연결할 수 있는 노드(중앙 말고) */
const chassisNodes = (v: SdnValues, w: SdnWorld) => {
  const centrals = centralsOf(v, w);
  return w.nodes.filter((n) => !centrals.includes(n.id));
};

const installable = (n: Node) => nodeBlocker(n, false) === null;

export function sdnPlan(v: SdnValues, w: SdnWorld): SdnPlan {
  const [init = "", ...rest] = centralsOf(v, w);
  // 기본은 지금처럼 `{all: true}`(서버가 꺼진 노드를 건너뛰고 알린다), 일부만 고르면 그 노드들
  const others = chassisNodes(v, w);
  const ready = others.filter(installable);
  const address = v.address.trim();
  const chosen = v.chassis === null ? null : ready.filter((n) => v.chassis!.includes(n.id));
  return {
    init,
    ...(address !== "" && { address }),
    rest,
    chassis:
      others.length === 0
        ? null
        : chosen === null || chosen.length === ready.length
          ? { all: true }
          : chosen.length > 0
            ? { nodes: chosen.map((n) => n.id) }
            : null,
  };
}

export function sdnProblems(v: SdnValues, w: SdnWorld): Problem[] {
  const out: Problem[] = [];
  const centrals = centralsOf(v, w);
  if (centrals.length === 0) {
    out.push({
      at: "centrals",
      key: "setupCreate.sdn.centralsRequired",
      level: "error",
      source: "browser",
    });
  } else if (centrals.length % 2 === 0) {
    out.push({
      at: "centrals",
      key: "sdn.warn.even",
      values: { count: centrals.length },
      level: "warn",
      source: "browser",
    });
  }
  if (v.address.trim() !== "" && ipFamily(v.address.trim()) === undefined) {
    out.push({
      at: "address",
      key: "sdn.errors.ip",
      field: "sdn-address",
      level: "error",
      source: "browser",
    });
  }
  return out;
}

// ---- 고르기 창 ----

function CentralsPicker({ v, ctx, set }: P) {
  const { t } = useTranslation();
  const picked = centralsOf(v, ctx.world);
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.sdn.centralsHint")}</p>
      <fieldset className="flex min-w-0 flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("setupCreate.sdn.centrals")}</legend>
        {ctx.world.nodes.map((n) => {
          const blocked = nodeBlocker(n, true);
          const id = `sdn-central-${n.id}`;
          const on = picked.includes(n.id);
          return (
            <div key={n.id} className="flex flex-wrap items-center gap-2 text-sm">
              <input
                id={id}
                type="checkbox"
                checked={on}
                disabled={blocked !== null || (!on && picked.length >= MAX_CENTRALS)}
                onChange={(e) =>
                  set({
                    ...v,
                    centrals: e.target.checked
                      ? [...picked, n.id]
                      : picked.filter((x) => x !== n.id),
                  })
                }
              />
              <label htmlFor={id}>{n.name}</label>
              {ctx.world.voters?.has(n.id) && (
                <span className="text-xs text-muted-foreground">{t("setupCreate.sdn.voter")}</span>
              )}
              {blocked && <span className="text-xs text-muted-foreground">{t(blocked)}</span>}
              {on && picked[0] === n.id && (
                <span className="text-xs text-muted-foreground">
                  {t("setupCreate.sdn.initNode")}
                </span>
              )}
            </div>
          );
        })}
      </fieldset>
      {picked.length > 0 && picked.length % 2 === 0 && (
        <p className="text-sm text-warning-fg">{t("sdn.warn.even", { count: picked.length })}</p>
      )}
    </div>
  );
}

function AddressPicker({ v, choose, ctx, tried }: P) {
  const { t } = useTranslation();
  const [address, setAddress] = useState(v.address);
  const [touched, setTouched] = useState(false);
  const error =
    tried || touched
      ? sdnProblems({ ...v, address }, ctx.world).find((p) => p.at === "address")?.key
      : undefined;
  return (
    <PickerForm
      onApply={() => {
        setTouched(true);
        choose({ ...v, address });
      }}
    >
      <Field
        id="sdn-address"
        label={t("setupCreate.sdn.address")}
        error={error}
        help={t("setupCreate.sdn.addressHint")}
        info="sdn.address"
      >
        {(a11y) => (
          <Input
            id="sdn-address"
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

function ChassisPicker({ v, ctx, set }: P) {
  const { t } = useTranslation();
  const others = chassisNodes(v, ctx.world);
  const chosen = v.chassis ?? others.filter(installable).map((n) => n.id);
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.sdn.chassisHint")}</p>
      {others.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("setupCreate.sdn.chassisNone")}</p>
      ) : (
        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">{t("setupCreate.sdn.chassis")}</legend>
          {others.map((n) => {
            const blocked = nodeBlocker(n, false);
            const id = `sdn-chassis-${n.id}`;
            return (
              <div key={n.id} className="flex flex-wrap items-center gap-2 text-sm">
                <input
                  id={id}
                  type="checkbox"
                  checked={blocked === null && chosen.includes(n.id)}
                  disabled={blocked !== null}
                  onChange={(e) =>
                    set({
                      ...v,
                      chassis: e.target.checked
                        ? [...chosen, n.id]
                        : chosen.filter((x) => x !== n.id),
                    })
                  }
                />
                <label htmlFor={id}>{n.name}</label>
                {blocked && <span className="text-xs text-muted-foreground">{t(blocked)}</span>}
              </div>
            );
          })}
        </fieldset>
      )}
    </div>
  );
}

// ---- 흐름 ----

export function sdnSpec(
  t: TFunction,
  onRun: (plan: SdnPlan) => void,
): ComposerSpec<SdnValues, SdnPlan, SdnWorld> {
  const names = (ids: string[], w: SdnWorld) => ids.map((id) => nodeName(w.nodes, id)).join(", ");
  return {
    id: "sdn",
    title: () => t("setupCreate.sdn.title"),
    initial: () => ({ centrals: null, address: "", chassis: null }),
    cols: 2,
    panels: [
      {
        id: "centrals",
        title: t("setupCreate.sdn.centrals"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v, ctx) => names(centralsOf(v, ctx.world), ctx.world),
        auto: (v, ctx) =>
          v.centrals === null && ctx.world.voters ? t("setupCreate.sdn.centralsWhy") : null,
        picker: (p) => <CentralsPicker {...p} />,
      },
      {
        id: "address",
        title: t("setupCreate.sdn.addressShort"),
        at: { col: 2, row: 1 },
        summary: (v) => v.address.trim() || t("setupCreate.sdn.nodeAddress"),
        picker: (p) => <AddressPicker {...p} />,
      },
      {
        id: "chassis",
        title: t("setupCreate.sdn.chassis"),
        at: { col: 1, row: 2, span: 2 },
        summary: (v, ctx) => {
          const plan = sdnPlan(v, ctx.world);
          return plan.chassis === null
            ? t("setupCreate.sdn.chassisOff")
            : "all" in plan.chassis
              ? t("setupCreate.sdn.chassisAll")
              : names(plan.chassis.nodes, ctx.world);
        },
        auto: (v) => (v.chassis === null ? t("setupCreate.sdn.chassisWhy") : null),
        picker: (p) => <ChassisPicker {...p} />,
      },
    ],
    problems: (v, ctx) => sdnProblems(v, ctx.world),
    request: (v, ctx) => sdnPlan(v, ctx.world),
    submit: async (plan) => {
      onRun(plan);
      return { name: "sdn" };
    },
    sentence: (v, ctx) => {
      const plan = sdnPlan(v, ctx.world);
      return t("setupCreate.sdn.sentence", {
        count: 1 + plan.rest.length,
        node: plan.init ? nodeName(ctx.world.nodes, plan.init) : "…",
      });
    },
  };
}

/** 빈 상태 위에 여는 세우기 서랍 */
export function SdnCompose({ onRun, onClose }: { onRun(plan: SdnPlan): void; onClose(): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const voters = useVoters();
  const list = [...(nodes.data ?? [])]
    .filter((n) => !n.spec.witness)
    .sort((a, b) => a.name.localeCompare(b.name));
  const spec = useMemo(
    () => sdnSpec(t, onRun),
    // 문구가 바뀔 때만(onRun은 화면이 쥔 setState)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  return (
    <Composer
      as="sheet"
      spec={spec}
      ctx={{ world: { nodes: list, voters }, perms, folder: "", ready: nodes.data !== undefined }}
      action={t("setupCreate.sdn.run")}
      onClose={onClose}
    />
  );
}

// ---- 실행 ----

function finished(task: Task | undefined) {
  return task?.status.state === "succeeded" || task?.status.state === "failed";
}

/**
 * 진행: 첫 세우기 Task의 단계, 끝나면 나머지 중앙을 하나씩(앞 Task가 끝나야 다음 — 서버 409 `sdn_busy`), 모두 중앙이 되면
 * chassis 설치. 실패하면 까닭과 "다시"(첫 세우기는 같은 노드·같은 주소로, 중앙 더하기는 그 노드로, chassis는 같은 본문으로).
 */
export function SdnRun({
  sdn,
  plan,
  onDone,
}: {
  sdn: SdnView;
  plan: SdnPlan;
  /** 마치기, 또는 첫 세우기 노드가 꺼져 여기서 다시 할 수 없을 때(상태 화면의 설정 옮기기로) */
  onDone(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const tasks = useList("task");
  const nodes = useList("node");
  const [initTask, setInitTask] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // 더한 중앙마다의 Task(노드 id → Task id)
  const [adds, setAdds] = useState<Record<string, string>>({});
  // chassis: 보내지 않음 → 보냄(true) / 실패 글
  const [chassis, setChassis] = useState<"todo" | "sent" | "failed">(
    plan.chassis ? "todo" : "sent",
  );
  const posting = useRef(false);
  const heading = useRef<HTMLDivElement>(null);
  useEffect(() => heading.current?.focus(), []);

  const task = tasks.data?.find((x) => x.id === initTask);
  const done = task?.status.state === "succeeded" || sdn.phase === "ready";
  const failed = task?.status.state === "failed";
  const stage = task?.status.progress?.stage;
  const current = done ? INIT_STAGES.length : Math.max(0, INIT_STAGES.indexOf(stage as never));
  const addTask = (node: string) => tasks.data?.find((x) => x.id === adds[node]);
  const isCentral = (node: string) => sdn.centrals.some((c) => c.node === node);
  const next = plan.rest.find((node) => !isCentral(node) && !finished(addTask(node)));
  const addFailed = plan.rest.find(
    (node) => !isCentral(node) && addTask(node)?.status.state === "failed",
  );
  const centralsDone = done && plan.rest.every(isCentral);
  const allDone = centralsDone && chassis === "sent";
  const initGone = nodes.isSuccess && !nodes.data.find((n) => n.id === plan.init)?.status.online;
  const stranded = initGone && !done && sdn.centrals.length === 0;
  useEffect(() => {
    if (stranded) {
      onDone();
    }
  }, [stranded, onDone]);

  async function init() {
    posting.current = true;
    try {
      // 다시 할 때도 처음 준 주소를 보낸다(서버도 주소 없는 다시 하기에 지난번 주소를 쓴다 — 리뷰 1 #1).
      const created = await call(
        api.POST("/sdn", {
          body: { node: plan.init, ...(plan.address && { address: plan.address }) },
        }),
      );
      trackTask(created, t("tasks.op.sdn-init", { node: nodeName(nodes.data, plan.init) }));
      setInitTask(created.id);
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      posting.current = false;
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  }

  async function addCentral(node: string) {
    posting.current = true;
    try {
      const { data, warning } = await callWarned(api.POST("/sdn/centrals", { body: { node } }));
      trackTask(data, t("tasks.op.sdn-central-add", { node: nodeName(nodes.data, node) }));
      setAdds((a) => ({ ...a, [node]: data.id }));
      // 짝수 경고는 마지막 중앙의 것만 보인다(셋으로 가는 길의 "2개"는 곧 틀린 말 — 리뷰 1 #8).
      const last = plan.rest.every((n) => n === node || isCentral(n));
      if (warning && last) {
        toast.warning(warning);
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      posting.current = false;
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  }

  async function installChassis() {
    posting.current = true;
    try {
      const { data, warning } = await callWarned(api.POST("/sdn/chassis", { body: plan.chassis! }));
      for (const x of data) {
        trackTask(
          x,
          t("tasks.op.sdn-chassis-install", { node: nodeName(nodes.data, x.spec.node ?? "") }),
        );
      }
      if (warning) {
        toast.warning(warning);
      }
      setChassis("sent");
    } catch (err) {
      setChassis("failed");
      setError(errorMessage(t, err));
    } finally {
      posting.current = false;
      await queryClient.invalidateQueries({ queryKey: SDN_KEY });
    }
  }

  // 지금 차례: 첫 세우기 → (끝나면) 도는 SDN Task가 없을 때 다음 중앙 → 모두 중앙이면 chassis
  const idle = sdn.tasks.length === 0 && (next === undefined || adds[next] === undefined);
  useEffect(() => {
    if (posting.current || error || failed || addFailed) {
      return;
    }
    if (initTask === null && sdn.phase !== "ready") {
      // 상태는 요청이 돌아온 뒤에 바꾼다(await 뒤).
      // eslint-disable-next-line react-hooks/set-state-in-effect
      void init();
    } else if (done && next && idle) {
      void addCentral(next);
    } else if (centralsDone && chassis === "todo") {
      void installChassis();
    }
    // 함수는 렌더마다 새로 만든다. 조건이 바뀔 때만 부른다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initTask, done, next, idle, centralsDone, chassis, error, failed, addFailed]);

  function retry() {
    setError(null);
    if (failed || initTask === null) {
      setInitTask(null);
    } else if (addFailed) {
      void addCentral(addFailed);
    } else if (chassis === "failed") {
      setChassis("todo");
    }
  }

  return (
    <Card className="max-w-3xl">
      <CardHeader>
        <CardTitle>{t("setupCreate.sdn.title")}</CardTitle>
      </CardHeader>
      <CardContent
        ref={heading}
        tabIndex={-1}
        aria-label={t("setupCreate.sdn.progress")}
        className="flex flex-col gap-4 outline-none"
      >
        <p role="status" aria-live="polite" className="sr-only">
          {failed
            ? ""
            : allDone
              ? t("setupCreate.sdn.done")
              : done
                ? t("setupCreate.sdn.installed")
                : t(`tasks.sdnStage.${INIT_STAGES[current]}`)}
        </p>
        <ol aria-label={t("setupCreate.sdn.stages")} className="flex flex-col gap-1 text-sm">
          {INIT_STAGES.map((s, i) => (
            <li
              key={s}
              aria-current={!done && !failed && i === current ? "step" : undefined}
              className={
                i < current
                  ? "text-muted-foreground line-through"
                  : i === current && !failed
                    ? "font-medium"
                    : undefined
              }
            >
              {t(`tasks.sdnStage.${s}`)}
            </li>
          ))}
        </ol>
        {plan.rest.length > 0 && (
          <ul
            aria-label={t("setupCreate.sdn.moreCentrals")}
            aria-live="polite"
            className="flex flex-col gap-1 text-sm"
          >
            {plan.rest.map((node) => {
              const state = isCentral(node)
                ? "done"
                : (addTask(node)?.status.state ?? (done ? "waiting" : "later"));
              return (
                <li key={node}>
                  {t("setupCreate.sdn.addCentral", {
                    node: nodeName(nodes.data, node),
                    state: t(`setupCreate.sdn.addState.${state}`),
                  })}
                </li>
              );
            })}
          </ul>
        )}
        {failed && (
          <p role="alert" className="text-sm text-destructive">
            {t("setupCreate.sdn.failed", { error: task.status.error ?? "" })}
          </p>
        )}
        {!failed && addFailed && (
          <p role="alert" className="text-sm text-destructive">
            {t("setupCreate.sdn.addFailed", {
              node: nodeName(nodes.data, addFailed),
              error: addTask(addFailed)?.status.error ?? "",
            })}
          </p>
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        {centralsDone && (
          <section aria-label={t("setupCreate.sdn.chassis")} className="flex flex-col gap-2">
            <p className="text-sm text-muted-foreground">{t("setupCreate.sdn.chassisAfter")}</p>
            <ChassisTable sdn={sdn} admin />
          </section>
        )}
        <div className="flex gap-2">
          {(failed || addFailed || error) && (
            <Button variant="outline" onClick={retry}>
              {t("sdn.retry")}
            </Button>
          )}
          <Button disabled={!allDone} onClick={onDone}>
            {t("setupCreate.finish")}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}
