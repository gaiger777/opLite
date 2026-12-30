import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, Circle, X } from "lucide-react";
import { useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatDuration } from "@/dr/model";
import i18n from "@/i18n";
import { Pill, SettingsCard } from "@/settings/parts";
import { RollbackDialog } from "@/settings/RollbackDialog";
import {
  BundleList,
  type Bundle,
  UploadBundleButton,
  useUpdateBundles,
} from "@/settings/UpdateBundles";
import { stateHint } from "@/stateHints/stateHint";

type Schemas = components["schemas"];
export type ClusterUpgrade = Schemas["Resource_ClusterUpgradeSpec_ClusterUpgradeStatus"];
export type UpgradePlan = Schemas["UpgradePlan"];
type UpgradeOptions = Schemas["UpgradeOptions"];
type UpgradeState = Schemas["UpgradeState"];
type UpgradeStep = Schemas["UpgradeStep"];
type VmAction = Schemas["VmAction"];
type NodeStatus = Schemas["UpgradeNodeStatus"];

export const UPGRADES_KEY = ["cluster-upgrades"] as const;

/** 노드 단계 막대의 차례(`done`은 막대 끝) */
export const STEPS: readonly UpgradeStep[] = [
  "maintenance",
  "evacuate",
  "packages",
  "restart",
  "health",
  "exit_maintenance",
  "move_back",
];

export const STATE_TONE: Record<UpgradeState, StatusTone> = {
  scheduled: "info",
  running: "info",
  paused: "warning",
  blocked: "danger",
  aborting: "warning",
  succeeded: "success",
  aborted: "neutral",
};

/** 멈춘 상태의 까닭과 할 일 */
const upgradeHint = (state: UpgradeState) =>
  state === "scheduled"
    ? stateHint("settings.upgradeScheduled")
    : state === "paused"
      ? stateHint("settings.upgradePaused")
      : state === "blocked"
        ? stateHint("settings.upgradeBlocked")
        : state === "aborted" && stateHint("settings.upgradeAborted");

/** 아직 끝나지 않은 업그레이드(서버 `is_finished`의 반대) */
export function unfinished(state: UpgradeState): boolean {
  return state !== "succeeded" && state !== "aborted";
}

/** 노드 상태에서 단계 막대의 칸마다 끝남·지금·아직 */
export function stepMarks(n: Pick<NodeStatus, "state" | "step">): ("done" | "now" | "todo")[] {
  if (n.state === "done" || n.step === "done") return STEPS.map(() => "done");
  if (n.state === "pending" || n.state === "skipped") return STEPS.map(() => "todo");
  const at = STEPS.indexOf(n.step);
  return STEPS.map((_, i) => (i < at ? "done" : i === at ? "now" : "todo"));
}

export function useUpgrades() {
  const api = useApi();
  return useQuery({
    queryKey: UPGRADES_KEY,
    queryFn: () => call(api.GET("/cluster-upgrades")),
    // 사건(`cluster-upgrade`)이 오면 다시 읽는다. 진행 시간은 화면이 셈한다.
    staleTime: Infinity,
    select: (list) => list.items,
  });
}

/**
 * 클러스터 업그레이드 카드(계획 118, 설정 › 업데이트): 도는 업그레이드가 있으면 노드마다 단계 막대·판·옮긴 VM과 일시정지·이어 가기·
 * 중단(멈추면 다시 시도·건너뛰기)을, 없으면 고를 것(꾸러미·다시 켜기·되돌리기)과 "계획 보기" — 사전 점검, 노드 차례(위트니스
 * 처음·리더 마지막), 노드마다 VM이 갈 곳·예상 시간·VM별 처리 — 와 "시작"을 보인다. 읽기는 누구나(클러스터 읽기), 바꾸기는 admin.
 */
export function ClusterUpgradeSection({ write }: { write: boolean }) {
  const { t } = useTranslation();
  const upgrades = useUpgrades();
  const list = upgrades.data ?? [];
  const active = list.find((u) => unfinished(u.status.state));
  const past = list.filter((u) => !unfinished(u.status.state));
  const bundles = useUpdateBundles().data?.items ?? [];
  // 되돌릴 묶음. 도는 업그레이드를 중단하고 되돌리는 것이면 중단이 끝난 뒤에 연다.
  const [target, setTarget] = useState<Bundle | null>(null);
  // 멈춘 업그레이드가 떠나온 판의 묶음
  const back =
    active?.status.state === "blocked" && !active.spec.rollback
      ? bundles.find((b) => b.version === active.spec.from_version)
      : undefined;
  return (
    <SettingsCard
      id="cluster-upgrade"
      title={t("settingsUi.upgrade.title")}
      sub={t("settingsUi.upgrade.sub")}
      actions={write && <UploadBundleButton />}
    >
      <BundleList write={write} onRollback={active ? undefined : setTarget} />
      {active ? (
        <Progress upgrade={active} write={write} onGoBack={back && (() => setTarget(back))} />
      ) : (
        <Planner write={write} />
      )}
      {past.length > 0 && <History upgrades={past} />}
      {target && !active && <RollbackDialog bundle={target} onClose={() => setTarget(null)} />}
    </SettingsCard>
  );
}

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** 업그레이드를 고르고 계획을 본 뒤 시작한다. */
function Planner({ write }: { write: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const [chosen, setOptions] = useState<UpgradeOptions>({
    packages: "apt",
    restart: "auto",
    move_back: false,
    allow_no_quorum_margin: false,
  });
  const bundles = useUpdateBundles().data?.items ?? [];
  // 고른 묶음이 그 사이 지워졌으면 기본(apt)으로 돌아간다.
  const options: UpgradeOptions =
    chosen.bundle && !bundles.some((b) => b.id === chosen.bundle)
      ? { ...chosen, packages: "apt", bundle: undefined }
      : chosen;
  const [vmActions, setVmActions] = useState<Record<string, VmAction>>({});
  const [plan, setPlan] = useState<UpgradePlan | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const body = (): UpgradeOptions => ({ ...options, vm_actions: vmActions });

  async function preview(next: UpgradeOptions = body()) {
    setLoading(true);
    setError(null);
    try {
      setPlan(await call(api.POST("/cluster-upgrades/preview", { body: next })));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setLoading(false);
    }
  }
  const change = (patch: Partial<UpgradeOptions>) => {
    const next = { ...options, ...patch };
    setOptions(next);
    if (plan) void preview({ ...next, vm_actions: vmActions });
  };
  const choose = (vm: string, action: VmAction) => {
    const next = { ...vmActions, [vm]: action };
    setVmActions(next);
    void preview({ ...options, vm_actions: next });
  };

  return (
    <div className="flex flex-col gap-4 px-4 py-3.5 sm:px-[18px]">
      <p className="text-[12.5px] text-muted-foreground">{t("settingsUi.upgrade.intro")}</p>
      <div className="grid gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1">
          <Label htmlFor="upgrade-packages">{t("settingsUi.upgrade.packages")}</Label>
          <NativeSelect
            id="upgrade-packages"
            value={options.bundle ?? options.packages}
            disabled={!write}
            onChange={(e) => {
              const bundle = bundles.find((b) => b.id === e.target.value);
              change(
                bundle
                  ? { packages: "file", bundle: bundle.id }
                  : {
                      packages: e.target.value as UpgradeOptions["packages"],
                      bundle: undefined,
                    },
              );
            }}
          >
            {bundles.map((b) => (
              <NativeSelectOption key={b.id} value={b.id}>
                {t("settingsUi.upgrade.packagesFile", { version: b.version })}
              </NativeSelectOption>
            ))}
            <NativeSelectOption value="apt">
              {t("settingsUi.upgrade.packagesApt")}
            </NativeSelectOption>
            <NativeSelectOption value="skip">
              {t("settingsUi.upgrade.packagesSkip")}
            </NativeSelectOption>
          </NativeSelect>
        </div>
        <div className="flex flex-col gap-1">
          <Label htmlFor="upgrade-restart">{t("settingsUi.upgrade.restart")}</Label>
          <NativeSelect
            id="upgrade-restart"
            value={options.restart}
            disabled={!write}
            onChange={(e) => change({ restart: e.target.value as UpgradeOptions["restart"] })}
          >
            {(["auto", "daemon", "reboot"] as const).map((r) => (
              <NativeSelectOption key={r} value={r}>
                {t(`settingsUi.upgrade.restartMode.${r}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="upgrade-move-back"
            checked={options.move_back === true}
            disabled={!write}
            onCheckedChange={(on) => change({ move_back: on === true })}
          />
          <Label htmlFor="upgrade-move-back" className="text-[12.5px] font-medium">
            {t("settingsUi.upgrade.moveBack")}
          </Label>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="upgrade-no-margin"
            checked={options.allow_no_quorum_margin === true}
            disabled={!write}
            onCheckedChange={(on) => change({ allow_no_quorum_margin: on === true })}
          />
          <Label htmlFor="upgrade-no-margin" className="text-[12.5px] font-medium">
            {t("settingsUi.upgrade.allowNoMargin")}
          </Label>
        </div>
      </div>
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={loading}
          onClick={() => preview()}
        >
          {loading ? t("settingsUi.upgrade.planning") : t("settingsUi.upgrade.preview")}
        </Button>
        {write && plan && (
          <Button
            type="button"
            size="sm"
            disabled={!plan.can_start || loading}
            onClick={() => setConfirm(true)}
          >
            {t("settingsUi.upgrade.start")}
          </Button>
        )}
      </div>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {plan && <PlanView plan={plan} write={write} onChoose={choose} />}
      {confirm && plan && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setConfirm(false)}
          title={t("settingsUi.upgrade.confirmTitle")}
          description={t("settingsUi.upgrade.confirmText", {
            nodes: plan.nodes.length,
            eta: formatDuration(plan.eta_secs),
          })}
          confirmLabel={t("settingsUi.upgrade.start")}
          onConfirm={async () => {
            try {
              await call(api.POST("/cluster-upgrades", { body: body() }));
            } catch (err) {
              // 점검이 그 사이 바뀌었으면 새 계획을 보인다.
              if (err instanceof ApiError && err.code === "upgrade_precheck_failed") {
                void preview();
              }
              throw err;
            }
            setPlan(null);
            await queryClient.invalidateQueries({ queryKey: UPGRADES_KEY });
          }}
        />
      )}
    </div>
  );
}

/** 지난 업그레이드와 롤백(새것부터 — 서버가 끝난 것 20개를 남긴다) */
function History({ upgrades }: { upgrades: ClusterUpgrade[] }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 border-t px-4 py-3.5 sm:px-[18px]">
      <h3 className="text-[13px] font-medium">{t("settingsUi.upgrade.history.title")}</h3>
      <div className="overflow-x-auto">
        <table
          className="w-full text-left text-xs whitespace-nowrap"
          aria-label={t("settingsUi.upgrade.history.title")}
        >
          <thead className="text-muted-foreground">
            <tr>
              {(["at", "kind", "versions", "result", "by"] as const).map((k) => (
                <th key={k} scope="col" className="py-1 pr-4 font-medium">
                  {t(`settingsUi.upgrade.history.${k}`)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {upgrades.map(({ id, spec, status: s }) => (
              <tr key={id} className="border-t">
                <td className="py-1.5 pr-4">
                  {s.started_at ? new Date(s.started_at).toLocaleString() : "—"}
                </td>
                <td className="py-1.5 pr-4">
                  {t(
                    `settingsUi.upgrade.history.${spec.rollback ? "down" : spec.packages === "os" ? "os" : "up"}`,
                  )}
                </td>
                <td className="py-1.5 pr-4">
                  {spec.packages === "os"
                    ? "—"
                    : `${spec.from_version ?? "?"} → ${spec.to_version ?? "?"}`}
                </td>
                <td className="py-1.5 pr-4">
                  <StatusChip tone={STATE_TONE[s.state]} hint={upgradeHint(s.state)}>
                    {t(`settingsUi.upgrade.state.${s.state}`)}
                  </StatusChip>
                </td>
                <td className="py-1.5">{s.created_by ?? "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

const LEVEL_TONE = { ok: "success", warning: "warning", blocking: "danger" } as const;

/**
 * 점검 하나의 글: 서버가 값(`params`)을 달았으면 그 값을 넣은 문구, 아니면 code의 문구(버전 건너뛰기는 계획의 버전),
 * 모르는 code면 서버 글 그대로
 */
function checkText(t: TFunction, c: UpgradePlan["checks"][number], plan: UpgradePlan): string {
  const params = c.params ?? {};
  if (Object.keys(params).length > 0 && i18n.exists(`settingsUi.upgrade.checkWith.${c.code}`)) {
    return t(`settingsUi.upgrade.checkWith.${c.code}`, params);
  }
  return t(`settingsUi.upgrade.check.${c.code}`, {
    defaultValue: c.message,
    from: plan.from_version ?? "?",
    to: plan.to_version ?? "?",
  });
}

/** 사전 점검과 노드 차례·VM 이동 계획 */
export function PlanView({
  plan,
  write,
  os = false,
  onChoose,
}: {
  plan: UpgradePlan;
  write: boolean;
  /** OS 패치(계획 199)의 계획: Orbivisor 버전 대신 노드마다 설치할 패키지 수를 보인다 */
  os?: boolean;
  onChoose(vm: string, action: VmAction): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3" data-testid="upgrade-plan">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span className="font-medium">
          {os
            ? t("settingsUi.upgrade.osPlan")
            : `${plan.from_version ?? "?"} → ${plan.to_version ?? t("settingsUi.upgrade.newest")}`}
        </span>
        <Pill tone="neutral">
          {t("settingsUi.upgrade.eta", { eta: formatDuration(plan.eta_secs) })}
        </Pill>
        <Pill tone={plan.can_start ? "success" : "warning"}>
          {plan.can_start ? t("settingsUi.upgrade.canStart") : t("settingsUi.upgrade.blocked")}
        </Pill>
      </div>
      {plan.checks.length > 0 && (
        <ul className="flex flex-col gap-1 text-[12.5px]">
          {plan.checks.map((c) => (
            <li key={c.code} className="flex flex-wrap items-start gap-2">
              <StatusChip tone={LEVEL_TONE[c.level]}>
                {t(`settingsUi.upgrade.level.${c.level}`)}
              </StatusChip>
              <span className="min-w-0 flex-1">
                {checkText(t, c, plan)}
                {[...(c.nodes ?? []), ...(c.vms ?? [])].length > 0 && (
                  <span className="text-muted-foreground">
                    {" "}
                    ({[...(c.nodes ?? []), ...(c.vms ?? [])].join(", ")})
                  </span>
                )}
              </span>
            </li>
          ))}
        </ul>
      )}
      <ol className="flex flex-col gap-2">
        {plan.nodes.map((n, i) => (
          <li key={n.node} className="rounded-lg ring-1 ring-border">
            <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2 text-[13px]">
              <span className="tabular-nums text-muted-foreground">{i + 1}</span>
              <span className="font-medium">{n.name}</span>
              <Pill tone={n.role === "leader" ? "brand" : "neutral"}>
                {t(`settingsUi.upgrade.role.${n.role}`, { defaultValue: n.role })}
              </Pill>
              <span className="text-xs text-muted-foreground">
                {os
                  ? t("settingsUi.upgrade.osPackages", { count: n.packages })
                  : `${n.version ?? "?"}${n.candidate ? ` → ${n.candidate}` : ""}`}
              </span>
              <span className="flex-1" />
              <span className="text-xs text-muted-foreground">
                {!n.skip &&
                  `${t(n.reboot ? "settingsUi.upgrade.reboot" : "settingsUi.upgrade.daemon")} · ${formatDuration(n.eta_secs)}`}
              </span>
              {n.skip && <Pill tone="warning">{t("settingsUi.upgrade.skipped")}</Pill>}
            </div>
            {n.vms.length === 0 ? (
              <p className="px-3 py-2 text-xs text-muted-foreground">
                {t("settingsUi.upgrade.noVms")}
              </p>
            ) : (
              <table className="w-full text-xs">
                <tbody>
                  {n.vms.map((v) => (
                    <tr
                      key={v.vm}
                      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t px-3 py-1.5 first:border-t-0"
                    >
                      <td className="min-w-28 max-w-full font-medium break-words">{v.name}</td>
                      <td className="shrink-0">
                        {v.choices.length > 1 && write ? (
                          <NativeSelect
                            aria-label={t("settingsUi.upgrade.vmAction", { name: v.name })}
                            value={v.action}
                            onChange={(e) => onChoose(v.vm, e.target.value as VmAction)}
                          >
                            {v.choices.map((c) => (
                              <NativeSelectOption key={c} value={c}>
                                {t(`settingsUi.upgrade.action.${c}`)}
                              </NativeSelectOption>
                            ))}
                          </NativeSelect>
                        ) : (
                          t(`settingsUi.upgrade.action.${v.action}`)
                        )}
                      </td>
                      <td className="text-muted-foreground">
                        {v.to_name ? `→ ${v.to_name}` : "—"}
                      </td>
                      <td className="ml-auto text-right tabular-nums text-muted-foreground">
                        {v.memory_mib} MiB
                        {v.eta_secs !== undefined ? ` · ${formatDuration(v.eta_secs)}` : ""}
                      </td>
                      <td className="basis-full break-keep text-muted-foreground empty:hidden">
                        {v.reason_code
                          ? t(`settingsUi.upgrade.vmReason.${v.reason_code}`, {
                              ...v.reason_params,
                              defaultValue: v.reason ?? "",
                            })
                          : (v.reason ?? "")}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </li>
        ))}
      </ol>
    </div>
  );
}

type Action = "pause" | "resume" | "abort" | "retry" | "skip";

/** 도는 업그레이드: 노드마다 단계 막대와 동작 */
export function Progress({
  upgrade,
  write,
  onGoBack,
}: {
  upgrade: ClusterUpgrade;
  write: boolean;
  /** 멈춘 업그레이드를 중단한 뒤 앞 판으로 되돌리기를 연다(되돌릴 묶음이 있을 때만). */
  onGoBack?: (() => void) | undefined;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const [confirm, setConfirm] = useState<Action | "goBack" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const s = upgrade.status;
  const key = { params: { path: { key: upgrade.id } } };

  async function act(action: Action) {
    setError(null);
    const path = {
      pause: "/cluster-upgrades/{key}/actions/pause",
      resume: "/cluster-upgrades/{key}/actions/resume",
      abort: "/cluster-upgrades/{key}/actions/abort",
      retry: "/cluster-upgrades/{key}/actions/retry",
      skip: "/cluster-upgrades/{key}/actions/skip",
    } as const;
    await call(api.POST(path[action], key));
    await queryClient.invalidateQueries({ queryKey: UPGRADES_KEY });
  }
  const run = (action: Action) => act(action).catch((err) => setError(errorText(err)));
  const busy = s.pause_requested || s.abort_requested;

  return (
    <div className="flex flex-col gap-3 px-4 py-3.5 sm:px-[18px]" data-testid="upgrade-progress">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium">{upgrade.name}</span>
        {s.state === "scheduled" && upgrade.spec.start_at != null && (
          <Stamp time={new Date(upgrade.spec.start_at)} />
        )}
        <StatusChip
          tone={STATE_TONE[s.state]}
          busy={s.state === "running"}
          hint={upgradeHint(s.state)}
        >
          {t(`settingsUi.upgrade.state.${s.state}`)}
        </StatusChip>
        {s.pause_requested && s.state === "running" && (
          <Pill tone="warning">{t("settingsUi.upgrade.pausing")}</Pill>
        )}
        <span className="flex-1" />
        {write && (
          <div className="flex flex-wrap gap-2">
            {s.state === "running" && (
              <Button variant="outline" size="sm" disabled={busy} onClick={() => run("pause")}>
                {t("settingsUi.upgrade.do.pause")}
              </Button>
            )}
            {s.state === "paused" && (
              <Button variant="outline" size="sm" onClick={() => run("resume")}>
                {t("settingsUi.upgrade.do.resume")}
              </Button>
            )}
            {s.state === "blocked" && (
              <>
                <Button variant="outline" size="sm" onClick={() => run("retry")}>
                  {t("settingsUi.upgrade.do.retry")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => setConfirm("skip")}>
                  {t("settingsUi.upgrade.do.skip")}
                </Button>
              </>
            )}
            {onGoBack && (
              <Button variant="outline" size="sm" onClick={() => setConfirm("goBack")}>
                {t("settingsUi.upgrade.do.goBack")}
              </Button>
            )}
            {s.state !== "aborting" && (
              <Button
                variant="outline"
                size="sm"
                disabled={s.abort_requested}
                onClick={() => setConfirm("abort")}
              >
                {t("settingsUi.upgrade.do.abort")}
              </Button>
            )}
          </div>
        )}
      </div>
      {s.summary && <p className="text-[12.5px] text-muted-foreground">{s.summary}</p>}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <ol className="flex flex-col gap-2">
        {s.nodes.map((n) => (
          <NodeRow key={n.node} node={n} />
        ))}
      </ol>
      {confirm && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setConfirm(null)}
          title={t(`settingsUi.upgrade.confirm.${confirm}.title`)}
          description={t(`settingsUi.upgrade.confirm.${confirm}.text`)}
          confirmLabel={t(`settingsUi.upgrade.do.${confirm}`)}
          onConfirm={async () => {
            await act(confirm === "goBack" ? "abort" : confirm);
            if (confirm === "goBack") onGoBack?.();
          }}
        />
      )}
    </div>
  );
}

function NodeRow({ node: n }: { node: NodeStatus }) {
  const { t } = useTranslation();
  const marks = stepMarks(n);
  return (
    <li className="flex flex-col gap-1.5 rounded-lg px-3 py-2 ring-1 ring-border">
      <div className="flex flex-wrap items-center gap-2 text-[13px]">
        <span className="font-medium">{n.name}</span>
        <Pill
          tone={
            n.state === "done"
              ? "success"
              : n.state === "failed"
                ? "warning"
                : n.state === "running"
                  ? "brand"
                  : "neutral"
          }
        >
          {t(`settingsUi.upgrade.nodeState.${n.state}`)}
        </Pill>
        <span className="text-xs text-muted-foreground">
          {n.version_before ?? "?"}
          {n.version_after ? ` → ${n.version_after}` : ""}
        </span>
        {(n.moved?.length ?? 0) > 0 && (
          <span className="text-xs text-muted-foreground">
            {t("settingsUi.upgrade.moved", { count: n.moved!.length })}
          </span>
        )}
      </div>
      <ol className="flex flex-wrap gap-1" aria-label={t("settingsUi.upgrade.steps")}>
        {STEPS.map((step, i) => (
          <li
            key={step}
            className={cn(
              "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px]",
              marks[i] === "done" && "bg-success-soft text-success-fg",
              marks[i] === "now" &&
                (n.state === "failed"
                  ? "bg-destructive/10 text-destructive"
                  : "bg-brand-soft text-brand-fg"),
              marks[i] === "todo" && "bg-muted text-muted-foreground",
            )}
            aria-current={marks[i] === "now" ? "step" : undefined}
          >
            {marks[i] === "done" ? (
              <Check className="size-3" aria-hidden />
            ) : marks[i] === "now" && n.state === "failed" ? (
              <X className="size-3" aria-hidden />
            ) : (
              <Circle className="size-3" aria-hidden />
            )}
            {t(`settingsUi.upgrade.step.${step}`)}
          </li>
        ))}
      </ol>
      {n.error && <p className="text-xs text-destructive">{n.error}</p>}
      {(n.warnings ?? []).map((w) => (
        <p key={w} className="text-xs text-warning-fg">
          {w}
        </p>
      ))}
    </li>
  );
}
