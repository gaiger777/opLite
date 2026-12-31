// 다른 Orbivisor 클러스터 원본(새 이전 작성기 — CX-10, 옛 `RemoteFlow`의 단계 대신 — 이 원본의 것은 이 파일 하나): [원본] ·
// [옮기는 방법](계획 90-9 — 같은 id로 옮길 수 있을 때만) · [연결](원격) · [VM](그 원격의 VM 여럿 — 프록시로 읽음) · [풀](여유
// 가장 큰 풀 자동) · [계획 이름](`<원격>-move`). DR 계획은 옛 확인 단계 그대로 그 VM들로 복구 계획을 만든다
// (`POST /dr-plans?migrated_from=orbivisor`). 라이브·꺼서(같은 id)는 이 클러스터의 VM 하나를 골라 VM 옮기기 대화상자의 "다른
// 클러스터" 쪽을 연다(옮기기는 그 대화상자가 한다).
import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node, StoragePool, Vm } from "@/api/types";
import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceCards, ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import { roomiestPool } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { emptyDraft, newVm, toSpec } from "@/dr/model";
import { errorMessage } from "@/i18n/errors";
import { useCanOpen } from "@/layout/useCanOpen";
import { formatMib } from "@/lib/format";
import { type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";
import { type RemoteView, remoteVms } from "@/remotes/remotes";
import { validName } from "@/vms/form";

/** 옮기는 방법(설계 §7.6 — 계획 90-9): 라이브·꺼서는 같은 id(이 클러스터의 VM을 그 원격으로), DR 계획은 원격의 VM을 이쪽으로 */
export type How = "live" | "cold" | "dr";
const HOWS: readonly How[] = ["live", "cold", "dr"];

export interface RemoteValues {
  how: How;
  /** 같은 id로 옮길 이 클러스터의 VM */
  send: string;
  remote: string;
  vms: string[];
  /** 빈 글이면 자동(여유 가장 큰 풀) */
  pool: string;
  /** 빈 글이면 자동(`<원격>-move`) */
  name: string;
}

export interface RemoteWorld {
  remotes: readonly RemoteView[];
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  /** 같은 id로 옮길 수 있다(`vm.fleet_move`와 모든 노드의 `fleet-migrate`) */
  fleet: boolean;
  /** 이 클러스터의 VM */
  local: readonly Vm[];
}

type Ctx = CreateCtx<RemoteWorld>;
type P = PickerProps<RemoteValues, RemoteWorld>;
type PlanRequest = { name: string; spec: components["schemas"]["RecoveryPlanSpec"] };
/** 같은 id로 옮기기(보내지 않음 — 옮기기 대화상자를 연다) */
type MoveRequest = { move: { vm: string; remote: string; mode: "live" | "cold" } };

export const initialRemote = (): RemoteValues => ({
  how: "dr",
  send: "",
  remote: "",
  vms: [],
  pool: "",
  name: "",
});

/** 같은 id로 옮기는가 */
const same = (v: RemoteValues, w: Pick<RemoteWorld, "fleet">) => w.fleet && v.how !== "dr";

/** 같은 id로 보낼 수 있는 이 클러스터의 VM: 라이브는 실행 중인 것만, 템플릿은 빼고 */
function sendable(v: RemoteValues, w: RemoteWorld): Vm[] {
  return w.local
    .filter((x) => x.spec.template !== true)
    .filter((x) => v.how !== "live" || x.status.phase === "running")
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 계획 이름(비우면 `<원격>-move`) */
const planName = (v: RemoteValues) => v.name || (v.remote ? `${v.remote}-move`.slice(0, 63) : "");
/** 풀(비우면 여유 가장 큰 풀) */
function poolOf(v: RemoteValues, w: RemoteWorld) {
  return v.pool || (roomiestPool(w.pools, w.nodes)?.value.name ?? "");
}

export function remoteProblems(v: RemoteValues, w: RemoteWorld): Problem[] {
  const out: Problem[] = [];
  const at = (where: string, key: string, field?: string) =>
    out.push({ at: where, key, level: "error", source: "browser", field });
  if (!v.remote) {
    at("connection", "migrations.remote.errors.remote");
  }
  if (same(v, w)) {
    if (!sendable(v, w).some((x) => x.name === v.send)) {
      at("vms", "migrations.remote.errors.vm");
    }
    return out;
  }
  if (v.vms.length === 0) {
    at("vms", "migrations.remote.errors.vms");
  }
  if (!poolOf(v, w)) {
    at("pool", "migrations.remote.errors.pool");
  }
  if (!validName(planName(v))) {
    at("name", "forms.name", "remote-plan-name");
  }
  return out;
}

export function remoteRequest(v: RemoteValues, w: RemoteWorld): PlanRequest | MoveRequest {
  if (same(v, w)) {
    return { move: { vm: v.send, remote: v.remote, mode: v.how === "live" ? "live" : "cold" } };
  }
  const draft = emptyDraft();
  draft.name = planName(v);
  draft.source = v.remote;
  draft.pool = poolOf(v, w);
  draft.groups[0]!.vms = v.vms.map(newVm);
  return { name: draft.name, spec: toSpec(draft) };
}

function ConnectionPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const canOpen = useCanOpen();
  if (ctx.world.remotes.length === 0) {
    return (
      <p className="text-sm text-muted-foreground">
        {t("migrations.remote.none")}{" "}
        {canOpen("/fleet/connections") && (
          <Link to="/fleet/connections" className="underline underline-offset-4">
            {t("nav.remotes")}
          </Link>
        )}
      </p>
    );
  }
  return (
    <ChoiceList
      label={t("migrations.remote.pick")}
      choices={ctx.world.remotes.map((r) => ({
        id: r.name,
        label: r.name,
        detail: r.url,
        warn: r.status.error ?? undefined,
        current: v.remote === r.name,
        // 다른 원격이면 고른 VM은 버린다
        onChoose: () => choose({ ...v, remote: r.name, vms: r.name === v.remote ? v.vms : [] }),
      }))}
    />
  );
}

function HowPicker({ v, choose }: P) {
  const { t } = useTranslation();
  return (
    <ChoiceCards
      label={t("migrations.remote.how.label")}
      choices={HOWS.map((h) => ({
        id: h,
        label: t(`migrations.remote.how.${h}`),
        description: t(`migrations.remote.how.${h}Hint`),
        current: v.how === h,
        onChoose: () => choose({ ...v, how: h, send: "", vms: h === v.how ? v.vms : [] }),
      }))}
    />
  );
}

function SendPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const canOpen = useCanOpen();
  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs text-muted-foreground">
        {t("migrations.remote.how.direction", { remote: v.remote })}{" "}
        {canOpen("/fleet/moves") && (
          <Link to="/fleet/moves" className="underline underline-offset-4">
            {t("migrations.remote.how.moves")}
          </Link>
        )}
      </p>
      <ChoiceList
        label={t("migrations.remote.how.pick", { remote: v.remote })}
        empty={t("migrations.remote.how.noVms")}
        choices={sendable(v, ctx.world).map((x) => ({
          id: x.name,
          label: x.name,
          detail: t(`vms.phase.${x.status.phase}`, { defaultValue: x.status.phase }),
          current: v.send === x.name,
          onChoose: () => choose({ ...v, send: x.name }),
        }))}
      />
    </div>
  );
}

function VmsPicker({ v, set }: P) {
  const { t } = useTranslation();
  const vms = useQuery({
    queryKey: ["remote-vms", v.remote],
    queryFn: ({ signal }) => remoteVms(v.remote, signal),
    enabled: v.remote !== "",
  });
  if (vms.isError) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, vms.error)}
      </p>
    );
  }
  if (!vms.data) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("migrations.remote.loading")}
      </p>
    );
  }
  return (
    <MultiPick
      label={t("migrations.remote.vmsOf", { remote: v.remote })}
      items={[...vms.data]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((vm) => ({
          id: vm.name,
          label: vm.name,
          detail: `${(vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores} vCPU · ${formatMib(vm.spec.memory_mib)}`,
        }))}
      value={v.vms}
      onChange={(next) => set({ ...v, vms: next })}
    />
  );
}

function PoolPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const auto = roomiestPool(ctx.world.pools, ctx.world.nodes)?.value.name;
  return (
    <ChoiceList
      label={t("migrations.remote.pool")}
      choices={ctx.world.pools.map((pool) => ({
        id: pool.name,
        label: pool.name,
        detail: pool.name === auto ? t("composer.why.roomiestPool") : pool.spec.backend.kind,
        current: poolOf(v, ctx.world) === pool.name,
        onChoose: () => choose({ ...v, pool: pool.name === auto ? "" : pool.name }),
      }))}
    />
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(planName(p.v));
  return (
    <PickerForm
      onApply={() =>
        p.choose({ ...p.v, name: name === `${p.v.remote}-move`.slice(0, 63) ? "" : name })
      }
    >
      <Field
        id="remote-plan-name"
        label={t("migrations.remote.planName")}
        error={name !== "" && !validName(name) ? "forms.name" : undefined}
        help={t("migrations.remote.planNameHint")}
      >
        {(a11y) => (
          <Input
            id="remote-plan-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

export function remoteSpec(
  t: TFunction,
  host: FlowHost,
  perms: Pick<Permissions, "has" | "reads">,
  deps: {
    created(name: string): Promise<void>;
    /** 같은 id로 옮기기: 옮기기 대화상자를 열고 닫힐 때까지 */
    move(req: MoveRequest["move"]): Promise<void>;
  },
): ComposerSpec<RemoteValues, PlanRequest | MoveRequest, RemoteWorld> {
  return {
    id: "migration-orbivisor",
    opens: true,
    title: () => t("migrations.wizard.title"),
    initial: () => ({ ...initialRemote(), ...(host.kept as Partial<RemoteValues> | undefined) }),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("orbivisor")!, host, perms),
      {
        id: "how",
        title: t("migrations.remote.how.label"),
        wide: true,
        at: { col: 1, row: 2, span: 2 },
        visible: (_v, ctx) => ctx.world.fleet,
        summary: (v) => t(`migrations.remote.how.${v.how}`),
        filled: () => true,
        picker: (p) => <HowPicker {...p} />,
      },
      {
        id: "connection",
        title: t("migrations.step.connect"),
        required: true,
        wide: true,
        at: { col: 1, row: 3 },
        summary: (v, ctx) => {
          const r = ctx.world.remotes.find((x) => x.name === v.remote);
          return r ? `${r.name} · ${r.url}` : "";
        },
        picker: (p) => <ConnectionPicker {...p} />,
      },
      {
        id: "vms",
        title: t("migrations.step.vms"),
        required: true,
        wide: true,
        at: { col: 2, row: 3 },
        visible: (v) => v.remote !== "",
        summary: (v, ctx) => (same(v, ctx.world) ? v.send : v.vms.join(", ")),
        picker: (p) => (same(p.v, p.ctx.world) ? <SendPicker {...p} /> : <VmsPicker {...p} />),
      },
      {
        id: "pool",
        title: t("migrations.remote.pool"),
        required: true,
        at: { col: 1, row: 4 },
        visible: (v, ctx) => !same(v, ctx.world),
        summary: (v, ctx) => poolOf(v, ctx.world),
        auto: (v, ctx: Ctx) =>
          v.pool === "" && poolOf(v, ctx.world)
            ? t(`composer.why.${roomiestPool(ctx.world.pools, ctx.world.nodes)!.why}`)
            : null,
        picker: (p) => <PoolPicker {...p} />,
      },
      {
        id: "name",
        title: t("migrations.remote.planName"),
        required: true,
        at: { col: 2, row: 4 },
        visible: (v, ctx) => !same(v, ctx.world),
        summary: (v) => planName(v),
        auto: (v) => (v.name === "" && v.remote ? t("migrateCreate.remote.why") : null),
        picker: (p) => <NamePicker {...p} />,
      },
    ],
    problems: (v, ctx) => remoteProblems(v, ctx.world),
    request: (v, ctx) => remoteRequest(v, ctx.world),
    submit: async (body) => {
      if ("move" in body) {
        await deps.move(body.move);
        // 이동 목록은 관리자만 연다. 다른 역할은 그 VM에서 진행을 본다.
        const list = perms.has("cluster.admin");
        return {
          name: body.move.vm,
          href: list ? "/fleet/moves" : `/vms/${encodeURIComponent(body.move.vm)}`,
        };
      }
      const plan = await call(
        api.POST("/dr-plans", { params: { query: { migrated_from: "orbivisor" } }, body }),
      );
      await deps.created(plan.name);
      return { name: plan.name, href: `/dr-plans/${encodeURIComponent(plan.name)}` };
    },
    sentence: (v, ctx) =>
      same(v, ctx.world)
        ? t("migrateCreate.remote.moveSentence", {
            vm: v.send || "…",
            remote: v.remote || "…",
            how: t(`migrations.remote.how.${v.how}`),
          })
        : t("migrateCreate.remote.sentence", {
            count: v.vms.length,
            remote: v.remote || "…",
            pool: poolOf(v, ctx.world) || "…",
            name: planName(v) || "…",
          }),
  };
}
