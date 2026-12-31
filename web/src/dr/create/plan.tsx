// 복구 계획 작성기(만들기 개편 CX-11, 설계 §11 "DR 계획" — 화면 그릇 `/dr-plans/-new`): 위 [이름]·[원천]·[복구 풀]·[폴더]·
// [운영 쪽 백업 풀]·[RPO·실패하면], 아래 [그룹 1] → [그룹 2] → …(차례 선, [차례] 창에서 끌어 바꾸기), 옆 [맵: 네트워크·보안 그룹·
// 시험망]. 그룹 창 안에서 VM을 더하고(원천 VM·이 클러스터의 사본 — 창 안 목록, 겹친 창 없음) VM마다 풀·노드·IP 규칙을 고친다.
// 값 꼴·검사·요청은 지금 편집 그대로(`dr/model.ts`의 `Draft`·`validate`·`toSpec` — 바이트 같음).
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { ArrowDown, ArrowUp, GripVertical } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Network, Node, StoragePool, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import { roomiestPool, uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { drErrorText, type RecoveryPlan, type RecoveryPlanSpec, useRemoteVms } from "@/dr/api";
import {
  candidates,
  type Draft,
  emptyDraft,
  MAX_GROUPS,
  moveGroup,
  newGroup,
  newVm,
  ON_TIMEOUT,
  type Pair,
  testNetworkIssues,
  toDraft,
  toSpec,
  validate,
  WAITS,
} from "@/dr/model";
import { GroupCard, MapTable } from "@/dr/PlanEditor";
import { ReplicationFields } from "@/dr/ReplicationFields";
import { warnAlerts } from "@/dr/parts";
import { formatTime } from "@/lib/format";
import type { RemoteView } from "@/remotes/remotes";

const QuickRemote = lazy(() => import("@/remotes/create/load").then((m) => m.loadQuickRemote()));

export interface PlanValues extends Draft {
  /** 이름이 원천에서 셈한 것이다(원천을 바꾸면 따라감) */
  nameAuto: boolean;
  /** 원천이 하나뿐이라 골랐다 */
  sourceAuto: boolean;
  /** 복구 풀이 여유 가장 큰 풀이다 */
  poolAuto: boolean;
  /** 지우고 그 디스크에 복제를 받을, 이 클러스터에 남은 같은 이름의 VM(되돌리기, 계획 196) */
  overwrite: string[];
}

export interface PlanWorld {
  remotes: readonly RemoteView[];
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  networks: readonly Network[];
  securityGroups: readonly string[];
  /** 라우터 인터페이스가 있는 네트워크 */
  routed: ReadonlySet<string>;
  /** VM 폴더 경로 */
  folders: readonly string[];
  /** 있는 계획 */
  plans: readonly RecoveryPlan[];
  /** DR 계획을 모르는 노드(옛 판) */
  old: readonly string[];
  /** 이 클러스터의 VM */
  vms: readonly Vm[];
}

type Ctx = CreateCtx<PlanWorld>;
type P = PickerProps<PlanValues, PlanWorld>;
/** `overwrite_vms`는 본문이 아니라 질의로 보낸다. */
export type PlanRequest = { name: string; spec: RecoveryPlanSpec; overwrite_vms?: string };

/** 계획이 복제하는 VM 가운데 같은 이름의 VM이 이 클러스터에 있는 것 */
export function sameNamed(v: PlanValues, w: PlanWorld): Vm[] {
  if (!v.replication.on) {
    return [];
  }
  const names = new Set(v.groups.flatMap((g) => g.vms.filter((x) => x.replicate).map((x) => x.vm)));
  return w.vms.filter((vm) => names.has(vm.name));
}

/** 원천에서 이름: `<원천>-dr`(겹치지 않게), 원천이 없으면 `dr-plan` */
export function planName(source: string, plans: readonly string[]): string {
  return uniqueName(source ? `${source}-dr` : "dr-plan", plans);
}

/** 새 계획: 원천이 하나뿐이면 그것, 여유 가장 큰 풀, 이름은 원천에서, 그룹 하나 */
export function initialPlan(w: PlanWorld): PlanValues {
  const source = w.remotes.length === 1 ? w.remotes[0]!.name : "";
  const pool = roomiestPool(w.pools, w.nodes)?.value.name ?? "";
  return {
    ...emptyDraft(),
    name: planName(
      source,
      w.plans.map((p) => p.name),
    ),
    source,
    pool,
    nameAuto: true,
    sourceAuto: source !== "",
    poolAuto: pool !== "",
    overwrite: [],
  };
}

/**
 * 비슷하게: 원천·풀·폴더·RPO·맵·그룹 꼴(이름·기다림·시간)을 베끼고 VM은 비운다 — VM은 한 계획에만 들 수 있다(서버 409
 * `dr_vm_in_other_plan`). 이름은 겹치지 않게.
 */
export function planFrom(plan: RecoveryPlan, w: PlanWorld): PlanValues {
  const d = toDraft(plan.name, plan.spec);
  return {
    ...d,
    name: uniqueName(
      plan.name,
      w.plans.map((p) => p.name),
    ),
    groups: d.groups.map((g) => ({ ...g, vms: [] })),
    nameAuto: false,
    sourceAuto: false,
    poolAuto: false,
    overwrite: [],
  };
}

/** 검사 칸 → 패널(`g{i}.…` → 그룹 `g{i}`, 맵 줄 → 그 맵) */
export function panelOf(key: string): string {
  const group = /^g(\d+)/.exec(key);
  if (group) {
    return `g${group[1]}`;
  }
  if (key === "groups" || key === "vms") {
    return "g0";
  }
  if (key.startsWith("rep.")) {
    return "replication";
  }
  if (/^net\d/.test(key)) {
    return "networks";
  }
  if (/^sg\d/.test(key)) {
    return "sgs";
  }
  if (/^tnet\d/.test(key)) {
    return "tests";
  }
  return { rpo: "recovery", sourceBackupPool: "backup" }[key] ?? key;
}

const FIELD: Record<string, string> = {
  name: "drc-name",
  rpo: "drc-rpo",
  sourceBackupPool: "drc-sbpool",
};

export function planProblems(v: PlanValues, w: PlanWorld): Problem[] {
  const out: Problem[] = Object.entries(validate(v, true)).map(([key, message]) => ({
    at: panelOf(key),
    field: FIELD[key],
    key: message,
    level: "error" as const,
    source: "browser" as const,
  }));
  for (const [i, issue] of Object.entries(testNetworkIssues(v, w.networks, w.routed))) {
    out.push({
      at: "tests",
      key: `dr.edit.notIsolated.${issue}`,
      values: { n: Number(i) + 1 },
      level: "warn",
      source: "browser",
    });
  }
  const blocked = sameNamed(v, w).filter((vm) => !v.overwrite.includes(vm.name));
  if (blocked.length > 0) {
    out.push({
      at: "reuse",
      key: "dr.create.sameName",
      values: { vms: blocked.map((vm) => vm.name).join(", ") },
      level: "warn",
      source: "browser",
    });
  }
  if (w.old.length > 0) {
    out.push({
      at: "source",
      key: "dr.create.old",
      values: { nodes: w.old.join(", ") },
      level: "error",
      source: "browser",
    });
  }
  return out;
}

const filledPairs = (pairs: Pair[]) => pairs.filter((p) => p.from.trim() || p.to.trim());

function mapSummary(t: TFunction, pairs: Pair[]) {
  const rows = filledPairs(pairs);
  return rows.length === 0
    ? t("dr.edit.noMappings")
    : rows.map((p) => `${p.from || "…"} → ${p.to || "…"}`).join(", ");
}

const vmCount = (v: Draft) => v.groups.reduce((n, g) => n + g.vms.length, 0);

// ---- 고르기 창 ----

function NamePicker({ v, ctx, choose, tried }: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.name);
  const error = tried || name !== v.name ? validate({ ...v, name }, true).name : undefined;
  return (
    <PickerForm onApply={() => choose({ ...v, name, nameAuto: v.nameAuto && name === v.name })}>
      <Field id="drc-name" label={t("common.name")} error={error} help={t("dr.help.name")}>
        {(a11y) => (
          <Input
            id="drc-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {ctx.world.plans.some((p) => p.name === name) && (
        <p className="text-xs text-warning-fg">{t("dr.create.nameTaken")}</p>
      )}
    </PickerForm>
  );
}

function SourcePicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const remotes = ctx.world.remotes;
  const pick = (source: string) => ({
    ...v,
    source,
    sourceAuto: false,
    ...(v.nameAuto && {
      name: planName(
        source,
        ctx.world.plans.map((p) => p.name),
      ),
    }),
  });
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("dr.edit.sourceHint")}</p>
      {remotes.length > 0 ? (
        <ChoiceList
          label={t("dr.plan.source")}
          choices={remotes.map((r) => ({
            id: r.name,
            label: r.name,
            detail: r.url,
            current: v.source === r.name,
            onChoose: () => choose(pick(r.name)),
          }))}
        />
      ) : (
        <>
          <p role="status" className="text-sm text-muted-foreground">
            {t("dr.create.noRemotes")}
          </p>
          {perms.can("write", "remote") && (
            <Suspense fallback={null}>
              <QuickRemote
                open
                onOpenChange={() => {}}
                taken={[]}
                onDone={() => queryClient.invalidateQueries({ queryKey: ["remotes"] })}
              />
            </Suspense>
          )}
        </>
      )}
    </div>
  );
}

function PoolPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const best = roomiestPool(ctx.world.pools, ctx.world.nodes)?.value.name;
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("dr.help.pool")}</p>
      <ChoiceList
        label={t("dr.edit.pool")}
        choices={[...ctx.world.pools]
          .sort((a, b) => a.name.localeCompare(b.name))
          .map((p) => ({
            id: p.name,
            label: p.name,
            detail: p.name === best ? t("composer.why.roomiestPool") : undefined,
            current: v.pool === p.name,
            onChoose: () => choose({ ...v, pool: p.name, poolAuto: false }),
          }))}
      />
    </div>
  );
}

function FolderPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const paths = [...new Set([...ctx.world.folders, v.folder].filter(Boolean))];
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("dr.edit.folderHint")}</p>
      <ChoiceList
        label={t("dr.edit.folder")}
        choices={[
          {
            id: "",
            label: t("dr.create.folderSame"),
            current: v.folder === "",
            onChoose: () => choose({ ...v, folder: "" }),
          },
          ...paths.map((path) => ({
            id: path,
            label: path,
            current: v.folder === path,
            onChoose: () => choose({ ...v, folder: path }),
          })),
        ]}
      />
    </div>
  );
}

function BackupPoolPicker({ v, choose, tried }: P) {
  const { t } = useTranslation();
  const [pool, setPool] = useState(v.sourceBackupPool);
  const error =
    tried || pool !== v.sourceBackupPool
      ? validate({ ...v, sourceBackupPool: pool }, true).sourceBackupPool
      : undefined;
  return (
    <PickerForm onApply={() => choose({ ...v, sourceBackupPool: pool })}>
      <Field
        id="drc-sbpool"
        label={t("dr.edit.sourceBackupPool")}
        error={error}
        help={t("dr.edit.sourceBackupPoolHint")}
      >
        {(a11y) => (
          <Input
            id="drc-sbpool"
            autoComplete="off"
            placeholder={t("dr.create.sourceBackupPoolNone")}
            value={pool}
            onChange={(e) => setPool(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

/** RPO 시간 고르기(칩) */
const RPO_CHOICES = ["1", "4", "24", "0"] as const;

function RecoveryPicker({ v, choose, tried }: P) {
  const { t } = useTranslation();
  const [d, setD] = useState({ rpoHours: v.rpoHours, onTimeout: v.onTimeout });
  const error = tried || d.rpoHours !== v.rpoHours ? validate({ ...v, ...d }, true).rpo : undefined;
  return (
    <PickerForm onApply={() => choose({ ...v, ...d })}>
      <div className="flex flex-wrap gap-1.5" role="group" aria-label={t("dr.create.rpoChoices")}>
        {RPO_CHOICES.map((h) => (
          <Button
            key={h}
            type="button"
            size="sm"
            variant={Number(d.rpoHours) === Number(h) ? "default" : "outline"}
            aria-pressed={Number(d.rpoHours) === Number(h)}
            onClick={() => setD({ ...d, rpoHours: h })}
          >
            {h === "0" ? t("dr.create.rpoOff") : t("dr.create.rpoHours", { h })}
          </Button>
        ))}
      </div>
      <Field id="drc-rpo" label={t("dr.edit.rpo")} error={error} help={t("dr.edit.rpoHint")}>
        {(a11y) => (
          <Input
            id="drc-rpo"
            inputMode="decimal"
            value={d.rpoHours}
            onChange={(e) => setD({ ...d, rpoHours: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field id="drc-timeout" label={t("dr.edit.onTimeout")} help={t("dr.help.onTimeout")}>
        {(a11y) => (
          <NativeSelect
            id="drc-timeout"
            className="w-full"
            value={d.onTimeout}
            onChange={(e) => setD({ ...d, onTimeout: e.target.value as Draft["onTimeout"] })}
            {...a11y}
          >
            {ON_TIMEOUT.map((x) => (
              <NativeSelectOption key={x} value={x}>
                {t(`dr.onTimeout.${x}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
    </PickerForm>
  );
}

function ReplicationPicker({ v, choose, tried }: P) {
  const [replication, setReplication] = useState(v.replication);
  const { t } = useTranslation();
  const errors =
    tried || replication !== v.replication ? validate({ ...v, replication }, true) : {};
  return (
    <PickerForm onApply={() => choose({ ...v, replication })}>
      <ReplicationFields
        value={replication}
        errors={Object.fromEntries(Object.entries(errors).map(([k, x]) => [k, t(x)]))}
        onChange={setReplication}
      />
    </PickerForm>
  );
}

/** 되돌리기: 이 클러스터에 남은 옛 VM을 지우고 그 디스크에 이어 받는다. 켜진 VM은 고를 수 없다. */
function ReusePicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const [chosen, setChosen] = useState(v.overwrite);
  const list = sameNamed(v, ctx.world);
  const stopped = list.filter((vm) => vm.status.phase === "stopped");
  const running = list.filter((vm) => vm.status.phase !== "stopped");
  return (
    <PickerForm
      applyLabel={chosen.length > 0 ? t("dr.create.reuseApply") : undefined}
      onApply={() => choose({ ...v, overwrite: chosen })}
    >
      <p className="text-sm">{t("dr.create.reuseHint", { source: v.source })}</p>
      {stopped.length > 0 && (
        <MultiPick
          label={t("dr.create.reuse")}
          items={stopped.map((vm) => ({ id: vm.name, label: vm.name }))}
          value={chosen}
          onChange={setChosen}
        />
      )}
      {running.length > 0 && (
        <p className="text-xs text-warning-fg">
          {t("dr.create.reuseRunning", { vms: running.map((vm) => vm.name).join(", ") })}
        </p>
      )}
      {chosen.length > 0 && (
        <p
          role="alert"
          className="rounded-md border border-danger bg-danger-soft px-3 py-2 text-sm text-danger-fg"
        >
          {t("dr.create.reuseWarning", { vms: chosen.join(", ") })}
        </p>
      )}
    </PickerForm>
  );
}

/** 그룹 차례(설계 §4.3 꼴 5): 끌어 놓기·위아래 단추 — 위가 먼저 켜진다 */
function OrderPicker({ v, set }: P) {
  const { t } = useTranslation();
  const [dragging, setDragging] = useState<number | null>(null);
  const move = (from: number, to: number) => {
    if (to < 0 || to >= v.groups.length || from === to) {
      return;
    }
    const next = [...v.groups];
    const [g] = next.splice(from, 1);
    next.splice(to, 0, g!);
    set({ ...v, groups: next });
  };
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("dr.create.orderHint")}</p>
      <ol aria-label={t("dr.create.order")} className="flex flex-col gap-1">
        {v.groups.map((g, i) => {
          const name = g.name || t("dr.edit.groupN", { n: i + 1 });
          return (
            <li
              key={g.key}
              draggable
              data-dragging={dragging === i ? "" : undefined}
              className="flex items-center gap-2 rounded-lg border bg-background px-2 py-1.5 data-[dragging]:opacity-50"
              onDragStart={(e) => {
                setDragging(i);
                e.dataTransfer.effectAllowed = "move";
                e.dataTransfer.setData("text/plain", g.key);
              }}
              onDragEnd={() => setDragging(null)}
              onDragOver={(e) => {
                if (dragging !== null) {
                  e.preventDefault();
                }
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (dragging !== null) {
                  move(dragging, i);
                }
                setDragging(null);
              }}
            >
              <GripVertical
                aria-hidden
                className="size-4 shrink-0 cursor-grab text-muted-foreground"
              />
              <span className="w-5 text-right text-xs text-muted-foreground tabular-nums">
                {i + 1}
              </span>
              <span className="min-w-0 flex-1 truncate text-sm font-medium">{name}</span>
              <span className="text-xs text-muted-foreground tabular-nums">
                {t("dr.create.vms", { count: g.vms.length })}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("dr.edit.moveUp", { name })}
                disabled={i === 0}
                onClick={() => set({ ...v, groups: moveGroup(v.groups, i, -1) })}
              >
                <ArrowUp />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("dr.edit.moveDown", { name })}
                disabled={i === v.groups.length - 1}
                onClick={() => set({ ...v, groups: moveGroup(v.groups, i, 1) })}
              >
                <ArrowDown />
              </Button>
            </li>
          );
        })}
      </ol>
    </div>
  );
}

/** 그룹에 VM 더하기(창 안 목록 — 원천 VM과 이 클러스터의 사본, 이미 계획에 있는 VM은 뺌) */
function VmAdder({
  v,
  ctx,
  group,
  onAdd,
}: {
  v: PlanValues;
  ctx: Ctx;
  group: string;
  onAdd(names: string[]): void;
}) {
  const { t, i18n } = useTranslation();
  const source = ctx.world.remotes.find((r) => r.name === v.source);
  const remoteVms = useRemoteVms(source?.name);
  const backups = useList("backup");
  const [chosen, setChosen] = useState<string[]>([]);
  const taken = new Set(v.groups.flatMap((g) => g.vms.map((x) => x.vm)));
  const list = candidates(remoteVms.data, backups.data, source?.ca_fingerprint).filter(
    (c) => !taken.has(c.vm),
  );
  return (
    <section
      aria-label={t("dr.pick.title", { group })}
      className="flex flex-col gap-2 rounded-lg border p-3"
    >
      <p className="text-xs text-muted-foreground">
        {source ? t("dr.pick.description", { source: source.name }) : t("dr.pick.noSource")}
      </p>
      {remoteVms.error && (
        <p role="status" className="text-xs text-warning-fg">
          {t("dr.pick.remoteFailed", { error: drErrorText(t, remoteVms.error) })}
        </p>
      )}
      {list.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {remoteVms.isLoading ? t("common.loading") : t("dr.pick.none")}
        </p>
      ) : (
        <MultiPick
          label={t("dr.pick.list")}
          focus={false}
          items={list.map((c) => ({
            id: c.vm,
            label: c.vm,
            detail: [
              c.remote ? t("dr.pick.onSource") : t("dr.pick.notOnSource"),
              c.copyAt !== undefined
                ? t("dr.pick.copyAt", {
                    time: formatTime(new Date(c.copyAt * 1000), i18n.language),
                  })
                : t("dr.pick.noCopy"),
            ].join(" · "),
          }))}
          value={chosen}
          onChange={setChosen}
        />
      )}
      <Button
        type="button"
        size="sm"
        className="self-end"
        disabled={chosen.length === 0}
        onClick={() => {
          onAdd(chosen);
          setChosen([]);
        }}
      >
        {t("dr.pick.add", { count: chosen.length })}
      </Button>
    </section>
  );
}

/** 그룹 창: 이름·기다림·시간 초과·지연, VM(풀·노드·IP 규칙), VM 더하기 — 옮기기·빼기는 창을 닫고 그림에서 빛남 */
function GroupPicker({ i, p }: { i: number; p: P }) {
  const { v, ctx, set, choose } = p;
  const { t } = useTranslation();
  const g = v.groups[i];
  const [adding, setAdding] = useState(g?.vms.length === 0);
  if (!g) {
    return null;
  }
  const errors = validate(v, true);
  const setGroup = (patch: Partial<typeof g>) =>
    set({ ...v, groups: v.groups.map((x, j) => (j === i ? { ...x, ...patch } : x)) });
  return (
    <div className="flex flex-col gap-3">
      <ol className="list-none">
        <GroupCard
          group={g}
          index={i}
          count={v.groups.length}
          readOnly={false}
          errors={errors}
          pools={ctx.world.pools.map((x) => x.name).sort()}
          replication={v.replication.on}
          onChange={setGroup}
          onMove={(by) => choose({ ...v, groups: moveGroup(v.groups, i, by) })}
          onRemove={() => choose({ ...v, groups: v.groups.filter((_, j) => j !== i) })}
          onPick={() => setAdding((a) => !a)}
        />
      </ol>
      {adding && (
        <VmAdder
          v={v}
          ctx={ctx}
          group={g.name || t("dr.edit.groupN", { n: i + 1 })}
          onAdd={(names) => {
            setGroup({ vms: [...g.vms, ...names.map(newVm)] });
            setAdding(false);
          }}
        />
      )}
    </div>
  );
}

/** 그룹 더하기: 이름·기다림 */
function AddGroupPicker({ v, choose }: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(() =>
    uniqueName(
      `group-${v.groups.length + 1}`,
      v.groups.map((g) => g.name),
    ),
  );
  const [wait, setWait] = useState<Draft["groups"][number]["wait"]>("running");
  return (
    <PickerForm
      applyLabel={t("dr.edit.addGroup")}
      onApply={() => choose({ ...v, groups: [...v.groups, { ...newGroup(name), wait }] })}
    >
      <Field id="drc-group-name" label={t("dr.edit.groupName")} help={t("dr.help.groupName")}>
        {(a11y) => (
          <Input
            id="drc-group-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <Field id="drc-group-wait" label={t("dr.edit.wait")} help={t("dr.help.wait")}>
        {(a11y) => (
          <NativeSelect
            id="drc-group-wait"
            className="w-full"
            value={wait}
            onChange={(e) => setWait(e.target.value as typeof wait)}
            {...a11y}
          >
            {WAITS.map((w) => (
              <NativeSelectOption key={w} value={w}>
                {t(`dr.wait.${w}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
    </PickerForm>
  );
}

/** 이름 → DR 이름 맵 창(지금 편집의 맵 표 그대로) */
function MapPicker({ p, which }: { p: P; which: "networks" | "securityGroups" | "testNetworks" }) {
  const { t } = useTranslation();
  const { v, ctx, set } = p;
  const at = { networks: "net", securityGroups: "sg", testNetworks: "tnet" }[which];
  const errors = Object.fromEntries(
    Object.entries(validate(v, true)).flatMap(([k, msg]) => {
      const m = new RegExp(`^${at}(\\d+)$`).exec(k);
      return m ? [[Number(m[1]), t(msg)]] : [];
    }),
  );
  const warnings =
    which === "testNetworks"
      ? Object.fromEntries(
          Object.entries(testNetworkIssues(v, ctx.world.networks, ctx.world.routed)).map(
            ([i, issue]) => [Number(i), t(`dr.edit.notIsolated.${issue}`)],
          ),
        )
      : {};
  const names =
    which === "securityGroups"
      ? [...ctx.world.securityGroups]
      : ctx.world.networks.map((n) => n.name).sort();
  return (
    <MapTable
      title={t(`dr.edit.${which}`)}
      help={t(`dr.edit.${which}Hint`)}
      pairs={v[which]}
      targets={names}
      errors={errors}
      warnings={warnings}
      readOnly={false}
      onChange={(pairs) => set({ ...v, [which]: pairs })}
    />
  );
}

// ---- 흐름 ----

export function planSpecOf(
  t: TFunction,
  start: (ctx: Ctx) => PlanValues,
  onCreated: (plan: RecoveryPlan) => Promise<void>,
): ComposerSpec<PlanValues, PlanRequest, PlanWorld> {
  const groupPanels: PanelSpec<PlanValues, PlanWorld>[] = Array.from(
    { length: MAX_GROUPS },
    (_, i) => ({
      id: `g${i}`,
      title: t("dr.edit.groupN", { n: i + 1 }),
      required: true,
      wide: "xl" as const,
      at: { col: 1, row: 3 + i, span: 2 },
      visible: (v) => i < v.groups.length,
      filled: (v) => (v.groups[i]?.vms.length ?? 0) > 0,
      summary: (v) => {
        const g = v.groups[i];
        if (!g) {
          return "";
        }
        const vms = g.vms.map((x) => x.vm).join(", ");
        return vms ? `${g.name} · ${t(`dr.wait.${g.wait}`)} · ${vms}` : "";
      },
      picker: (p) => <GroupPicker key={`g${i}`} i={i} p={p} />,
    }),
  );
  const addPanels: PanelSpec<PlanValues, PlanWorld>[] = Array.from(
    { length: MAX_GROUPS },
    (_, i) => ({
      id: `add${i}`,
      title: t("dr.edit.addGroup"),
      add: true,
      at: { col: 1, row: 3 + i, span: 2 },
      visible: (v) => v.groups.length === i,
      summary: () => t("dr.create.addGroupHint"),
      picker: (p) => <AddGroupPicker {...p} />,
    }),
  );
  return {
    id: "dr-plan",
    opens: true,
    title: () => t("dr.plans.newTitle"),
    initial: start,
    cols: 3,
    panels: [
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v) => v.name,
        auto: (v) => (v.nameAuto ? t("dr.create.nameWhy") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "source",
        title: t("dr.plan.source"),
        required: true,
        at: { col: 2, row: 1 },
        summary: (v) => v.source,
        auto: (v) => (v.sourceAuto ? t("composer.why.onlyOne") : null),
        picker: (p) => <SourcePicker {...p} />,
      },
      {
        id: "pool",
        title: t("dr.edit.pool"),
        required: true,
        at: { col: 3, row: 1 },
        summary: (v) => v.pool,
        auto: (v) => (v.poolAuto ? t("composer.why.roomiestPool") : null),
        picker: (p) => <PoolPicker {...p} />,
      },
      {
        id: "folder",
        title: t("dr.edit.folder"),
        at: { col: 1, row: 2 },
        summary: (v) => v.folder || t("dr.create.folderSame"),
        picker: (p) => <FolderPicker {...p} />,
      },
      {
        id: "backup",
        title: t("dr.edit.sourceBackupPool"),
        at: { col: 2, row: 2 },
        summary: (v) => v.sourceBackupPool || t("dr.create.sourceBackupPoolNone"),
        picker: (p) => <BackupPoolPicker {...p} />,
      },
      {
        id: "recovery",
        title: t("dr.create.recovery"),
        at: { col: 3, row: 2 },
        summary: (v) =>
          `${
            Number(v.rpoHours) === 0
              ? t("dr.create.rpoOff")
              : t("dr.create.rpoHours", { h: v.rpoHours })
          } · ${t(`dr.onTimeout.${v.onTimeout}`)}`,
        picker: (p) => <RecoveryPicker {...p} />,
      },
      {
        id: "replication",
        title: t("dr.replication.title"),
        wide: true,
        at: { col: 3, row: 3 },
        summary: (v) =>
          v.replication.on
            ? t("dr.replication.every", { minutes: v.replication.minutes })
            : t("dr.replication.off"),
        picker: (p) => <ReplicationPicker {...p} />,
      },
      {
        id: "reuse",
        title: t("dr.create.reuse"),
        wide: true,
        at: { col: 3, row: 8 },
        visible: (v, ctx) => sameNamed(v, ctx.world).length > 0,
        summary: (v) => v.overwrite.join(", ") || t("dr.create.reuseNone"),
        picker: (p) => <ReusePicker {...p} />,
      },
      {
        id: "order",
        title: t("dr.create.order"),
        wide: true,
        at: { col: 3, row: 7 },
        visible: (v) => v.groups.length > 1,
        summary: (v) =>
          v.groups.map((g, i) => g.name || t("dr.edit.groupN", { n: i + 1 })).join(" › "),
        picker: (p) => <OrderPicker {...p} />,
      },
      {
        id: "networks",
        title: t("dr.edit.networks"),
        wide: true,
        at: { col: 3, row: 4 },
        summary: (v) => mapSummary(t, v.networks),
        picker: (p) => <MapPicker p={p} which="networks" />,
      },
      {
        id: "sgs",
        title: t("dr.edit.securityGroups"),
        wide: true,
        at: { col: 3, row: 5 },
        summary: (v) => mapSummary(t, v.securityGroups),
        picker: (p) => <MapPicker p={p} which="securityGroups" />,
      },
      {
        id: "tests",
        title: t("dr.edit.testNetworks"),
        wide: true,
        at: { col: 3, row: 6 },
        summary: (v) => mapSummary(t, v.testNetworks),
        picker: (p) => <MapPicker p={p} which="testNetworks" />,
      },
      ...groupPanels,
      ...addPanels,
    ],
    links: Array.from({ length: MAX_GROUPS - 1 }, (_, i) => ({ from: `g${i}`, to: `g${i + 1}` })),
    problems: (v, ctx) => planProblems(v, ctx.world),
    request: (v, ctx) => {
      // 고른 뒤에 계획에서 뺀 VM은 보내지 않는다.
      const names = sameNamed(v, ctx.world).map((vm) => vm.name);
      const overwrite = v.overwrite.filter((name) => names.includes(name));
      return {
        name: v.name,
        spec: toSpec(v),
        ...(overwrite.length > 0 && { overwrite_vms: overwrite.join(",") }),
      };
    },
    mask: ({ name, spec }) => ({ name, spec }),
    submit: async ({ overwrite_vms, ...body }) => {
      try {
        const plan = await call(
          api.POST("/dr-plans", {
            body,
            params: { query: overwrite_vms ? { overwrite_vms } : {} },
          }),
        );
        toast.success(t("dr.edit.created", { name: plan.name }));
        warnAlerts(t, plan.warnings);
        await onCreated(plan);
        return { name: plan.name, href: `/dr-plans/${encodeURIComponent(plan.name)}` };
      } catch (err) {
        // DR 오류 글(다른 계획에 든 VM·옛 노드 등)
        throw new Error(drErrorText(t, err), { cause: err });
      }
    },
    sentence: (v) =>
      t("dr.create.sentence", {
        source: v.source || "…",
        pool: v.pool || "…",
        groups: v.groups.length,
        count: vmCount(v),
      }),
  };
}
