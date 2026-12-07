// SDN(OVN) 세우기(만들기 개편 CX-11, 설계 §11 "SDN 설정" — 서랍 그릇): [중앙 노드](투표 멤버 셋을 미리 고름, 막힌 노드는 까닭과
// 함께)·[첫 노드 주소]·[연결할 노드](chassis — 기본 모두). "설치"를 누르면 지금과 같은 요청을 같은 차례로 낸다 — `POST /sdn
// {node, address?}` → 끝나면 나머지 중앙을 하나씩 `POST /sdn/centrals {node}`(앞 Task가 끝나야 다음) → `POST /sdn/chassis
// {all: true}`(일부만 고르면 `{nodes}`). 실패하면 멈추고 "다시"(첫 세우기는 처음 준 주소를 다시), 첫 노드가 꺼지면 상태 화면의
// 설정 옮기기로 넘긴다.
// 계획 92-4: 모든 노드가 `sdn-builtin`을 알면 "SDN 켜기"다 — 맨 위 [관리 방식]이 기본 "Orbivisor가 관리"(중앙 목표 수·첫 노드·
// 주소·빠질 노드, 미리 보기 `PUT /sdn/auto?dry_run=true`, "켜기" → `PUT /sdn/auto` — 진행은 상태 화면이 `GET /sdn`의 `auto`로
// 그린다)이고 "직접 고르기"를 고르면 위 패널 셋과 차례 실행이 그대로 나온다. 옛 노드가 남았으면 패널 셋만(지금 그대로).
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, type ApiClient, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Task } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ChoiceCards, ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, PickerProps } from "@/composer/types";
import { type ServerCheck, useServerCheck } from "@/composer/useServerCheck";
import { errorMessage } from "@/i18n/errors";
import { ipFamily } from "@/sdn/ips";
import {
  AUTO_CENTRALS,
  type AutoPreview,
  callWarned,
  DEFAULT_AUTO_CENTRALS,
  INIT_STAGES,
  MAX_CENTRALS,
  nodeBlocker,
  nodeName,
  SDN_KEY,
  type SdnAutoRequest,
  sdnBuiltin,
  type SdnView,
  suggestCentrals,
  useVoters,
} from "@/sdn/sdn";
import { PreviewList } from "@/sdn/AutoCard";
import { ChassisTable } from "@/sdn/SdnStatusView";
import { trackTask } from "@/tasks/tasks";

export interface SdnValues {
  /** 중앙 노드(첫째가 먼저 세움). null이면 제안(투표 멤버 셋) */
  centrals: string[] | null;
  /** 첫 노드의 중앙 주소(비우면 노드 주소) */
  address: string;
  /** 연결 프로그램(chassis)을 설치할 노드(중앙 말고). null이면 모두 */
  chassis: string[] | null;
  /** 관리 방식(계획 92): 자동 관리(기본) 또는 직접 고르기(위 셋) */
  mode: "auto" | "manual";
  /** 자동 관리의 중앙 목표 수(1·3·5) */
  target: number;
  /** 자동 관리의 첫 노드(null이면 자동 관리자가 고름) */
  first: string | null;
  /** 자동으로 chassis를 깔지 않을 노드·중앙에 넣지 않을 노드 */
  noChassis: string[];
  noCentral: string[];
}

export interface SdnWorld {
  /** 위트니스 뺀 노드(이름 순) */
  nodes: readonly Node[];
  voters: ReadonlySet<string> | undefined;
  /** 모든 노드가 `sdn-builtin`을 안다(관리 방식 패널) */
  builtin?: boolean;
  /** 자동 관리 미리 보기(`PUT /sdn/auto?dry_run=true`) */
  preview?: ServerCheck<AutoPreview>;
}

/** 작성기가 보내는 것: 자동 관리 켜기 본문, 또는 직접 고른 차례 실행 */
export type SdnRequest = { auto: SdnAutoRequest } | { manual: SdnPlan };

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
  if (v.mode === "auto") {
    return v.first !== null && v.address.trim() !== "" && ipFamily(v.address.trim()) === undefined
      ? [
          {
            at: "firstAddress",
            key: "sdn.errors.ip",
            field: "sdn-address",
            level: "error",
            source: "browser",
          },
        ]
      : [];
  }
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
      ? sdnProblems({ ...v, address }, ctx.world).find((p) => p.field === "sdn-address")?.key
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

/** 자동 관리 켜기 본문(`PUT /sdn/auto`): 목표 수, 고른 첫 노드와 주소, 빠질 노드(비면 보내지 않음) */
export function autoRequest(v: SdnValues): SdnAutoRequest {
  const address = v.address.trim();
  return {
    centrals: v.target,
    ...(v.first !== null && { node: v.first, ...(address !== "" && { address }) }),
    ...(v.noChassis.length > 0 && { no_chassis: v.noChassis }),
    ...(v.noCentral.length > 0 && { no_central: v.noCentral }),
  };
}

function ModePicker({ v, choose }: P) {
  const { t } = useTranslation();
  return (
    <ChoiceCards
      label={t("sdnAuto.mode.title")}
      choices={(["auto", "manual"] as const).map((mode) => ({
        id: mode,
        label: t(`sdnAuto.mode.${mode}`),
        description: t(`sdnAuto.mode.${mode}Hint`),
        current: v.mode === mode,
        onChoose: () => choose({ ...v, mode }),
      }))}
    />
  );
}

function TargetPicker({ v, choose }: P) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("sdnAuto.target.hint")}</p>
      <ChoiceCards
        label={t("sdnAuto.target.title")}
        choices={AUTO_CENTRALS.map((n) => ({
          id: String(n),
          label: t("sdnAuto.target.count", { count: n }),
          description: t(`sdnAuto.target.why${n}`),
          current: v.target === n,
          onChoose: () => choose({ ...v, target: n }),
        }))}
      />
    </div>
  );
}

function FirstPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("sdnAuto.first.hint")}</p>
      <ChoiceList
        label={t("sdnAuto.first.title")}
        choices={[
          {
            id: "",
            label: t("sdnAuto.first.auto"),
            detail: t("sdnAuto.first.autoHint"),
            current: v.first === null,
            onChoose: () => choose({ ...v, first: null, address: "" }),
          },
          ...ctx.world.nodes.map((n) => {
            const blocked = nodeBlocker(n, true);
            return {
              id: n.id,
              label: n.name,
              ...(ctx.world.voters?.has(n.id) && { detail: t("setupCreate.sdn.voter") }),
              ...(blocked && { reason: t(blocked) }),
              current: v.first === n.id,
              onChoose: () => choose({ ...v, first: n.id }),
            };
          }),
        ]}
      />
    </div>
  );
}

function ExcludePicker({ v, ctx, set }: P) {
  const { t } = useTranslation();
  const items = ctx.world.nodes
    .filter((n) => nodeBlocker(n, false) !== "sdn.blocked.macos")
    .map((n) => ({ id: n.id, label: n.name }));
  return (
    <div className="flex flex-col gap-4">
      <p className="text-xs text-muted-foreground">{t("sdnAuto.exclude.hint")}</p>
      <MultiPick
        label={t("sdnAuto.exclude.chassis")}
        items={items}
        value={v.noChassis}
        onChange={(noChassis) => set({ ...v, noChassis })}
      />
      <MultiPick
        label={t("sdnAuto.exclude.central")}
        items={items}
        value={v.noCentral}
        onChange={(noCentral) => set({ ...v, noCentral })}
        focus={false}
      />
    </div>
  );
}

/** 미리 보기 한 줄 요약(패널 값) */
function previewSummary(t: TFunction, w: SdnWorld): string {
  const check = w.preview;
  if (!check || check.status === "off" || check.status === "checking" || !check.check) {
    return check?.status === "failed" ||
      check?.status === "upgrading" ||
      check?.status === "forbidden"
      ? t(`sdnAuto.preview.status.${check.status}`)
      : t("sdnAuto.preview.status.checking");
  }
  const p = check.check;
  return t("sdnAuto.preview.summary", {
    chassis: p.chassis_to_install.length,
    centrals: (p.init_node ? 1 : 0) + p.centrals_to_add.length,
    skipped: p.skipped.length,
  });
}

function PreviewPicker({ ctx }: P) {
  const { t } = useTranslation();
  const check = ctx.world.preview;
  return (
    <div className="flex flex-col gap-2 text-sm">
      <p className="text-xs text-muted-foreground">{t("sdnAuto.preview.hint")}</p>
      {check?.status === "upgrading" || check?.status === "forbidden" ? (
        <p>{previewSummary(t, ctx.world)}</p>
      ) : (
        <PreviewList
          preview={check?.check ?? undefined}
          error={check?.status === "failed" ? check.error : null}
          nodes={ctx.world.nodes}
        />
      )}
    </div>
  );
}

// ---- 흐름 ----

export function sdnSpec(
  t: TFunction,
  onRun: (plan: SdnPlan) => void,
  /** 모든 노드가 `sdn-builtin`을 알면 자동 관리 켜기(`api`로 `PUT /sdn/auto`, 끝나면 `onAuto`) */
  builtin?: { api: ApiClient; onAuto(): void },
): ComposerSpec<SdnValues, SdnRequest, SdnWorld> {
  const names = (ids: string[], w: SdnWorld) => ids.map((id) => nodeName(w.nodes, id)).join(", ");
  // 관리 방식 패널이 맨 위 한 줄을 차지하면 아래 패널은 한 줄 내려간다.
  const row = (n: number) => (builtin ? n + 1 : n);
  const manual = (v: SdnValues) => v.mode === "manual";
  const auto = (v: SdnValues) => v.mode === "auto";
  return {
    id: "sdn",
    title: (v) => (auto(v) ? t("sdnAuto.title") : t("setupCreate.sdn.title")),
    initial: () => ({
      centrals: null,
      address: "",
      chassis: null,
      mode: builtin ? "auto" : "manual",
      target: DEFAULT_AUTO_CENTRALS,
      first: null,
      noChassis: [],
      noCentral: [],
    }),
    cols: 2,
    panels: [
      ...(builtin
        ? [
            {
              id: "mode",
              title: t("sdnAuto.mode.title"),
              at: { col: 1, row: 1, span: 2 },
              summary: (v: SdnValues) => t(`sdnAuto.mode.${v.mode}`),
              auto: (v: SdnValues) => (auto(v) ? t("sdnAuto.mode.why") : null),
              wide: true,
              picker: (p: P) => <ModePicker {...p} />,
            },
            {
              id: "target",
              title: t("sdnAuto.target.title"),
              at: { col: 1, row: 2 },
              visible: auto,
              summary: (v: SdnValues) => t("sdnAuto.target.count", { count: v.target }),
              auto: (v: SdnValues) =>
                v.target === DEFAULT_AUTO_CENTRALS ? t("sdnAuto.target.why3") : null,
              wide: true,
              picker: (p: P) => <TargetPicker {...p} />,
            },
            {
              id: "first",
              title: t("sdnAuto.first.title"),
              at: { col: 2, row: 2 },
              visible: auto,
              summary: (v: SdnValues, ctx: { world: SdnWorld }) =>
                v.first === null ? t("sdnAuto.first.auto") : nodeName(ctx.world.nodes, v.first),
              picker: (p: P) => <FirstPicker {...p} />,
            },
            {
              // 자동 관리에서는 첫 노드를 골랐을 때만(빠질 노드 옆)
              id: "firstAddress",
              title: t("setupCreate.sdn.addressShort"),
              at: { col: 2, row: 3 },
              visible: (v: SdnValues) => auto(v) && v.first !== null,
              summary: (v: SdnValues) => v.address.trim() || t("setupCreate.sdn.nodeAddress"),
              picker: (p: P) => <AddressPicker {...p} />,
            },
            {
              id: "exclude",
              title: t("sdnAuto.exclude.title"),
              at: { col: 1, row: 3 },
              visible: auto,
              filled: () => true,
              summary: (v: SdnValues, ctx: { world: SdnWorld }) =>
                v.noChassis.length + v.noCentral.length === 0
                  ? t("sdnAuto.exclude.none")
                  : names([...new Set([...v.noChassis, ...v.noCentral])], ctx.world),
              wide: true,
              picker: (p: P) => <ExcludePicker {...p} />,
            },
            {
              id: "preview",
              title: t("sdnAuto.preview.title"),
              at: { col: 1, row: 4, span: 2 },
              visible: auto,
              filled: () => true,
              summary: (_v: SdnValues, ctx: { world: SdnWorld }) => previewSummary(t, ctx.world),
              wide: true,
              picker: (p: P) => <PreviewPicker {...p} />,
            },
          ]
        : []),
      {
        id: "centrals",
        title: t("setupCreate.sdn.centrals"),
        required: true,
        at: { col: 1, row: row(1) },
        visible: manual,
        summary: (v, ctx) => names(centralsOf(v, ctx.world), ctx.world),
        auto: (v, ctx) =>
          v.centrals === null && ctx.world.voters ? t("setupCreate.sdn.centralsWhy") : null,
        picker: (p) => <CentralsPicker {...p} />,
      },
      {
        id: "address",
        title: t("setupCreate.sdn.addressShort"),
        at: { col: 2, row: row(1) },
        visible: manual,
        summary: (v) => v.address.trim() || t("setupCreate.sdn.nodeAddress"),
        picker: (p) => <AddressPicker {...p} />,
      },
      {
        id: "chassis",
        title: t("setupCreate.sdn.chassis"),
        at: { col: 1, row: row(2), span: 2 },
        visible: manual,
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
    request: (v, ctx) => (auto(v) ? { auto: autoRequest(v) } : { manual: sdnPlan(v, ctx.world) }),
    submit: async (req) => {
      if ("auto" in req) {
        await call(builtin!.api.PUT("/sdn/auto", { body: req.auto }));
        builtin!.onAuto();
      } else {
        onRun(req.manual);
      }
      return { name: "sdn" };
    },
    sentence: (v, ctx) => {
      if (auto(v)) {
        return v.first === null
          ? t("sdnAuto.sentenceAuto", { count: v.target })
          : t("sdnAuto.sentence", { count: v.target, node: nodeName(ctx.world.nodes, v.first) });
      }
      const plan = sdnPlan(v, ctx.world);
      return t("setupCreate.sdn.sentence", {
        count: 1 + plan.rest.length,
        node: plan.init ? nodeName(ctx.world.nodes, plan.init) : "…",
      });
    },
  };
}

/** 빈 상태 위에 여는 세우기 서랍. 자동 관리로 켜면 `onAuto`(진행은 상태 화면이 그린다). */
export function SdnCompose({
  onRun,
  onAuto,
  onClose,
}: {
  onRun(plan: SdnPlan): void;
  onAuto?(): void;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const client = useApi();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const voters = useVoters();
  const list = [...(nodes.data ?? [])]
    .filter((n) => !n.spec.witness)
    .sort((a, b) => a.name.localeCompare(b.name));
  // 위트니스도 `sdn-builtin`을 알아야 한다(서버가 모든 노드를 본다).
  const builtin = sdnBuiltin(nodes.data);
  const [values, setValues] = useState<SdnValues | null>(null);
  const mode = values?.mode ?? (builtin ? "auto" : "manual");
  const preview = useServerCheck<SdnAutoRequest, AutoPreview>({
    body: builtin && values?.mode !== "manual" ? autoRequest(values ?? defaults) : null,
    enabled: values === null || sdnProblems(values, { nodes: list, voters }).length === 0,
    run: async (body, signal) =>
      // 미리 보기의 응답은 `AutoPreview`다(켜기는 `SdnView`).
      call(client.PUT("/sdn/auto", { params: { query: { dry_run: true } }, body, signal })),
  });
  const spec = useMemo(
    () =>
      sdnSpec(
        t,
        onRun,
        builtin
          ? {
              api: client,
              onAuto: () => {
                toast.success(t("sdnAuto.started"));
                void queryClient.invalidateQueries({ queryKey: SDN_KEY });
                onAuto?.();
              },
            }
          : undefined,
      ),
    // 문구·기능이 바뀔 때만(onRun·onAuto는 화면이 쥔 setState)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, builtin, client],
  );
  // 처음 값(관리 방식)을 노드 목록으로 정하므로 목록을 읽은 뒤 그린다.
  if (nodes.data === undefined) {
    return null;
  }
  return (
    <Composer
      as="sheet"
      spec={spec}
      ctx={{
        world: { nodes: list, voters, builtin, preview },
        perms,
        folder: "",
        ready: true,
      }}
      action={mode === "auto" ? t("sdnAuto.run") : t("setupCreate.sdn.run")}
      onChange={setValues}
      onClose={onClose}
    />
  );
}

const defaults: SdnValues = {
  centrals: null,
  address: "",
  chassis: null,
  mode: "auto",
  target: DEFAULT_AUTO_CENTRALS,
  first: null,
  noChassis: [],
  noCentral: [],
};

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
