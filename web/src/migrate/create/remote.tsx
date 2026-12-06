// 다른 Orbivisor 클러스터 원본(새 이전 작성기 — CX-10, 옛 `RemoteFlow`의 단계 대신 — 이 원본의 것은 이 파일 하나): [원본] ·
// [연결](원격) · [VM](그 원격의 VM 여럿 — 프록시로 읽음) · [풀](여유 가장 큰 풀 자동) · [계획 이름](`<원격>-move`). 만들기는 옛
// 확인 단계 그대로 그 VM들로 복구 계획을 만든다(`POST /dr-plans?migrated_from=orbivisor`). 원격 복제와 전환은 계획 화면의 단추다.
import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node, StoragePool } from "@/api/types";
import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import { roomiestPool } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { emptyDraft, newVm, toSpec } from "@/dr/model";
import { errorMessage } from "@/i18n/errors";
import { formatMib } from "@/lib/format";
import { type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";
import { type RemoteView, remoteVms } from "@/remotes/remotes";
import { validName } from "@/vms/form";

export interface RemoteValues {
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
}

type Ctx = CreateCtx<RemoteWorld>;
type P = PickerProps<RemoteValues, RemoteWorld>;
type PlanRequest = { name: string; spec: components["schemas"]["RecoveryPlanSpec"] };

export const initialRemote = (): RemoteValues => ({ remote: "", vms: [], pool: "", name: "" });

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

export function remoteRequest(v: RemoteValues, w: RemoteWorld): PlanRequest {
  const draft = emptyDraft();
  draft.name = planName(v);
  draft.source = v.remote;
  draft.pool = poolOf(v, w);
  draft.groups[0]!.vms = v.vms.map(newVm);
  return { name: draft.name, spec: toSpec(draft) };
}

function ConnectionPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  if (ctx.world.remotes.length === 0) {
    return (
      <p className="text-sm text-muted-foreground">
        {t("migrations.remote.none")}{" "}
        <Link to="/remotes/-manage" className="underline underline-offset-4">
          {t("nav.remotes")}
        </Link>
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
  deps: { created(name: string): Promise<void> },
): ComposerSpec<RemoteValues, PlanRequest, RemoteWorld> {
  return {
    id: "migration-orbivisor",
    title: () => t("migrations.wizard.title"),
    initial: () => (host.kept as RemoteValues | undefined) ?? initialRemote(),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("orbivisor")!, host, perms),
      {
        id: "connection",
        title: t("migrations.step.connect"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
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
        at: { col: 2, row: 2 },
        visible: (v) => v.remote !== "",
        summary: (v) => v.vms.join(", "),
        picker: (p) => <VmsPicker {...p} />,
      },
      {
        id: "pool",
        title: t("migrations.remote.pool"),
        required: true,
        at: { col: 1, row: 3 },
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
        at: { col: 2, row: 3 },
        summary: (v) => planName(v),
        auto: (v) => (v.name === "" && v.remote ? t("migrateCreate.remote.why") : null),
        picker: (p) => <NamePicker {...p} />,
      },
    ],
    problems: (v, ctx) => remoteProblems(v, ctx.world),
    request: (v, ctx) => remoteRequest(v, ctx.world),
    submit: async (body) => {
      const plan = await call(
        api.POST("/dr-plans", { params: { query: { migrated_from: "orbivisor" } }, body }),
      );
      await deps.created(plan.name);
      return { name: plan.name, href: `/dr-plans/${encodeURIComponent(plan.name)}` };
    },
    sentence: (v, ctx) =>
      t("migrateCreate.remote.sentence", {
        count: v.vms.length,
        remote: v.remote || "…",
        pool: poolOf(v, ctx.world) || "…",
        name: planName(v) || "…",
      }),
  };
}
