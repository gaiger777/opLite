import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import {
  Ban,
  Eraser,
  FlaskConical,
  PowerOff,
  ShieldAlert,
  ShieldCheck,
  ShieldOff,
  Trash2,
} from "lucide-react";
import { ChevronRight } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useBlocker, useNavigate, useParams, useSearchParams } from "react-router";
import { toast } from "sonner";

import { api, ApiError, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  type DrReport,
  type DrRun,
  type DrRunSummary,
  drErrorText,
  type FenceResponse,
  localized,
  oldNodes,
  otherPlan,
  type RecoveryPlan,
  refreshDr,
  reportKey,
  usePlan,
  usePlanRuns,
  useReport,
} from "@/dr/api";
import { type Edit, planEdits } from "@/dr/edits";
import { FailoverDialog, FenceDialog, ReprotectDialog, TestDialog } from "@/dr/dialogs";
import {
  type Draft,
  emptyDraft,
  formatDuration,
  sameSpec,
  toDraft,
  toSpec,
  validate,
} from "@/dr/model";
import { PlanEditor } from "@/dr/PlanEditor";
import { UpgradeNotice } from "@/dr/PlansPage";
import { cancelText, ReadinessCell, RpoBar, RunStateChip } from "@/dr/parts";
import { formatTime } from "@/lib/format";
import { WizardActions, WizardSteps } from "@/migrate/WizardSteps";
import { useRemotes } from "@/remotes/remotes";

const TABS = ["overview", "plan", "runs"] as const;
type Tab = (typeof TABS)[number];

type Dialog =
  "test" | "failover" | "fence" | "clearFence" | "cleanup" | "cancel" | "delete" | "reprotect";

/**
 * 저장 응답의 `warnings`(계획 79 — 이 계획을 지켜보는 켠 DR 경보 규칙이 없는 조건, 서버 문구에 조건 이름이 있다)를 알림 한 번으로
 * 보인다. 조건 이름을 알아보면 그 화면 이름으로, 아니면 서버 문구 그대로.
 */
function warnAlerts(t: TFunction, warnings: readonly string[] | undefined) {
  if (!warnings?.length) {
    return;
  }
  const kinds = warnings.map((w) => /\bdr_[a-z_]+/.exec(w)?.[0]);
  const list = kinds.every((k) => k !== undefined)
    ? kinds.map((k) => t(`alerts.kind.${k}`)).join(", ")
    : warnings.join(" ");
  toast.warning(t("dr.edit.alertsMissing", { list }));
}

function useTime() {
  const { i18n } = useTranslation();
  return (secs: number) => formatTime(new Date(secs * 1000), i18n.language);
}

/** 계획 하나(계획 76 §4): 개요(보호 상태·보고), 계획(편집), 실행 기록 탭과 시험·장애 조치·뒷정리·취소 단추. 늦게 읽는 조각이다. */
export function PlanPage() {
  const { name = "" } = useParams();
  const plan = usePlan(name);
  if (!plan.data) {
    return <ListPending error={plan.error} />;
  }
  return <PlanView key={plan.data.id} plan={plan.data} />;
}

function PlanView({ plan }: { plan: RecoveryPlan }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [params, setParams] = useSearchParams();
  const report = useReport(plan.name);
  const runs = usePlanRuns(plan.id);
  const nodes = useList("node");
  const old = oldNodes(nodes.data);
  const ready = nodes.data !== undefined && old.length === 0;
  const write = perms.can("write", "recovery-plan");
  const operate = perms.can("operate", "recovery-plan") && ready;
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [fenced, setFenced] = useState<FenceResponse | null>(null);
  const tab: Tab = TABS.find((id) => id === params.get("tab")) ?? "overview";
  const running = plan.status.run;
  const runningKind = runs.data?.find((r) => r.id === running)?.spec.kind;
  // 뒷정리가 지울 것은 서버가 센 것(보고의 `leftovers` — 시험 실행이 만든 VM과 거품 네트워크). 남은 것이 없으면 막는다.
  const leftovers = [
    ...(report.data?.leftovers.vms ?? []),
    ...(report.data?.leftovers.networks ?? []),
  ];
  const nothingToClean = report.data !== undefined && leftovers.length === 0;
  // 장애 조치는 도는 시험을 끊고 시작한다(서버). 다른 실행(장애 조치·뒷정리)이 돌면 막는다.
  const preemptsTest = !!running && runningKind === "test";
  const fencePending = (plan.status.source_fence_pending ?? []).map((f) => f.vm);
  const openRun = (run: DrRun) => void navigate(`/dr-runs/${run.id}`);

  const actions = operate && (
    <>
      <Button variant="outline" disabled={!!running} onClick={() => setDialog("test")}>
        <FlaskConical />
        {t("dr.action.test")}
      </Button>
      <Button
        variant="outline"
        disabled={!!running || nothingToClean}
        title={nothingToClean ? t("dr.cleanup.nothing") : undefined}
        onClick={() => {
          // 남은 시험 VM·네트워크를 손으로 지웠을 수 있다: 영향 목록을 다시 센다(리뷰 2 웹 7 — 사건은 보고를 다시 읽지 않음).
          void queryClient.invalidateQueries({ queryKey: reportKey(plan.name), exact: true });
          setDialog("cleanup");
        }}
      >
        <Eraser />
        {t("dr.action.cleanup")}
      </Button>
      {running && (
        <Button variant="outline" onClick={() => setDialog("cancel")}>
          <Ban />
          {t("dr.action.cancel")}
        </Button>
      )}
      {report.data?.last_failover && (
        <Button variant="outline" onClick={() => setDialog("reprotect")}>
          <ShieldCheck />
          {t("dr.action.reprotect")}
        </Button>
      )}
      <Button
        variant="destructive"
        disabled={!!running && !preemptsTest}
        onClick={() => setDialog("failover")}
      >
        <ShieldAlert />
        {t("dr.action.failover")}
      </Button>
    </>
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="dr-plan-title"
        title={plan.name}
        help="dr"
        description={t("dr.plan.summary", { source: plan.spec.source, pool: plan.spec.pool })}
        actions={actions}
      />
      <UpgradeNotice old={old} />
      {fencePending.length > 0 && (
        <div
          role="alert"
          className="flex flex-wrap items-center gap-3 rounded-md border border-danger bg-danger-soft px-3 py-2 text-sm text-danger-fg"
        >
          <span className="min-w-0 flex-1">
            {t("dr.fence.band", { source: plan.spec.source, vms: fencePending.join(", ") })}
          </span>
          {operate && (
            <span className="flex flex-wrap gap-2">
              <Button variant="destructive" size="sm" onClick={() => setDialog("fence")}>
                <PowerOff />
                {t("dr.fence.button")}
              </Button>
              <Button variant="outline" size="sm" onClick={() => setDialog("clearFence")}>
                <ShieldOff />
                {t("dr.fence.clear")}
              </Button>
            </span>
          )}
        </div>
      )}
      {fenced && <FenceResult result={fenced} onClose={() => setFenced(null)} />}
      {running && (
        <p
          role="status"
          className="flex flex-wrap items-center gap-2 rounded-md border px-3 py-2 text-sm"
        >
          <RunStateChip state="running" />
          <Link to={`/dr-runs/${running}`} className="underline-offset-4 hover:underline">
            {t("dr.plan.openRun")}
          </Link>
        </p>
      )}
      <Tabs
        value={tab}
        onValueChange={(value) =>
          setParams(
            (p) => {
              p.set("tab", value);
              return p;
            },
            { replace: true },
          )
        }
      >
        <TabsList>
          {TABS.map((id) => (
            <TabsTrigger key={id} value={id}>
              {t(`dr.tab.${id}`)}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="overview">
          {report.data ? (
            <Overview report={report.data} lastTest={plan.status.last_test} />
          ) : (
            <ListPending error={report.error} />
          )}
        </TabsContent>
        <TabsContent value="plan">
          {tab === "plan" && <EditPlan plan={plan} readOnly={!write || !ready} />}
        </TabsContent>
        <TabsContent value="runs">
          {runs.data ? (
            <RunsTable
              runs={runs.data.map((r) => ({
                id: r.id,
                name: r.name,
                kind: r.spec.kind,
                state: r.status.state,
                started_at: r.status.started_at,
                finished_at: r.status.finished_at,
                rto_secs: r.status.rto_secs,
                prepare_secs: r.status.prepare_secs,
                failed_vms: [],
              }))}
              label={t("dr.tab.runs")}
            />
          ) : (
            <ListPending error={runs.error} />
          )}
        </TabsContent>
      </Tabs>

      {dialog === "test" && (
        <TestDialog
          plan={plan}
          report={report.data}
          onClose={() => setDialog(null)}
          onStarted={openRun}
        />
      )}
      {dialog === "failover" && (
        <FailoverDialog
          plan={plan}
          report={report.data}
          preemptsTest={preemptsTest}
          onClose={() => setDialog(null)}
          onStarted={openRun}
        />
      )}
      {dialog === "fence" && (
        <FenceDialog
          plan={plan}
          onClose={() => setDialog(null)}
          onDone={(result) => {
            setFenced(result);
            setDialog(null);
          }}
        />
      )}
      {dialog === "reprotect" && <ReprotectDialog plan={plan} onClose={() => setDialog(null)} />}
      <ConfirmDialog
        open={dialog === "clearFence"}
        onOpenChange={(open) => !open && setDialog(null)}
        title={t("dr.fence.clearTitle", { name: plan.name })}
        description={t("dr.fence.clearDescription", { source: plan.spec.source })}
        confirmLabel={t("dr.fence.clear")}
        impact={[t("dr.fence.clearImpact", { vms: fencePending.join(", ") })]}
        onConfirm={async () => {
          try {
            await call(
              api.POST("/dr-plans/{key}/actions/clear-fence", {
                params: { path: { key: plan.id } },
              }),
            );
            toast.success(t("dr.fence.cleared"));
            setFenced(null);
          } catch (err) {
            throw localized(t, err);
          } finally {
            await refreshDr(queryClient);
          }
        }}
      />
      <ConfirmDialog
        open={dialog === "cleanup"}
        onOpenChange={(open) => !open && setDialog(null)}
        title={t("dr.cleanup.title", { name: plan.name })}
        description={t("dr.cleanup.description")}
        confirmLabel={t("dr.action.cleanup")}
        impact={leftovers}
        onConfirm={async () => {
          try {
            const run = await call(
              api.POST("/dr-plans/{key}/actions/cleanup", { params: { path: { key: plan.id } } }),
            );
            toast.success(t("dr.cleanup.started", { name: plan.name }));
            openRun(run);
          } catch (err) {
            throw localized(t, err);
          } finally {
            await refreshDr(queryClient);
          }
        }}
      />
      <ConfirmDialog
        open={dialog === "cancel"}
        onOpenChange={(open) => !open && setDialog(null)}
        title={t("dr.cancel.title", { name: plan.name })}
        description={cancelText(t, runningKind)}
        confirmLabel={t("dr.action.cancel")}
        onConfirm={async () => {
          try {
            await call(
              api.POST("/dr-plans/{key}/actions/cancel", { params: { path: { key: plan.id } } }),
            );
            toast.success(t("dr.cancel.done", { name: plan.name }));
          } catch (err) {
            throw localized(t, err);
          } finally {
            await refreshDr(queryClient);
          }
        }}
      />
      <ConfirmDialog
        open={dialog === "delete"}
        onOpenChange={(open) => !open && setDialog(null)}
        title={t("common.deleteNamed", { name: plan.name })}
        description={t("dr.delete.description")}
        confirmLabel={t("common.delete")}
        typeToConfirm={plan.name}
        onConfirm={async () => {
          try {
            await call(
              api.DELETE("/dr-plans/{key}", {
                params: { path: { key: plan.id }, header: { "If-Match": plan.revision } },
              }),
            );
          } catch (err) {
            throw localized(t, err);
          }
          toast.success(t("dr.delete.done", { name: plan.name }));
          await refreshDr(queryClient);
          void navigate("/dr-plans");
        }}
      />
      {write && ready && tab === "plan" && (
        <div>
          <Button
            variant="ghost"
            className="text-destructive"
            disabled={!!running}
            onClick={() => setDialog("delete")}
          >
            <Trash2 />
            {t("dr.delete.button")}
          </Button>
        </div>
      )}
    </div>
  );
}

/** fence-source 결과: VM마다 결과(`result` 다섯 값 — 모르는 값은 ok로 어림)와 아직 남은 VM */
function FenceResult({ result, onClose }: { result: FenceResponse; onClose(): void }) {
  const { t, i18n } = useTranslation();
  return (
    <section
      aria-label={t("dr.fence.result")}
      className="flex flex-col gap-1 rounded-md border px-3 py-2 text-sm"
    >
      <div className="flex items-center justify-between gap-2">
        <h2 className="font-medium">{t("dr.fence.result")}</h2>
        <Button variant="ghost" size="sm" onClick={onClose}>
          {t("dr.fence.close")}
        </Button>
      </div>
      <ul className="flex flex-col gap-0.5">
        {result.results.map((r) => (
          <li key={r.vm} className="flex flex-wrap gap-x-2">
            <span className="font-medium">{r.vm}</span>
            <span className={r.ok ? "text-success-fg" : "text-danger-fg"}>
              {i18n.exists(`dr.fence.outcome.${r.result}`)
                ? t(`dr.fence.outcome.${r.result}`)
                : t(r.ok ? "dr.fence.stopped" : "dr.fence.failed")}
            </span>
            {r.error && <span className="text-muted-foreground">{r.error}</span>}
          </li>
        ))}
      </ul>
      {result.pending.length > 0 && (
        <p className="text-danger-fg">
          {t("dr.fence.stillPending", { vms: result.pending.map((f) => f.vm).join(", ") })}
        </p>
      )}
    </section>
  );
}

/**
 * 개요: RPO 지킴, VM별 복구 지점과 장애 조치 준비(`failover_readiness` — 실제 장애 조치가 쓸 네트워크·보안 그룹·풀·노드),
 * 최근 시험 셋의 RTO와 마지막 시험이 본 준비 문제 수, 지난 장애 조치(`GET /report` — 나이는 보고를 센 때의 것)
 */
function Overview({
  report,
  lastTest,
}: {
  report: DrReport;
  lastTest: RecoveryPlan["status"]["last_test"];
}) {
  const { t } = useTranslation();
  const time = useTime();
  const readiness = new Map(report.failover_readiness.map((r) => [r.vm, r]));
  const notReady = report.failover_readiness.filter((r) => !r.ok).length;
  return (
    <div className="flex flex-col gap-6 pt-2">
      {!report.source_registered && (
        <p role="alert" className="text-sm text-destructive">
          {t("dr.report.sourceMissing", { source: report.source })}
        </p>
      )}
      <section aria-labelledby="dr-protection" className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="dr-protection" className="text-base font-semibold">
            {t("dr.report.protection")}
          </h2>
          <span className="flex flex-wrap items-center gap-3 text-sm">
            <RpoBar protection={report.protection} />
            {notReady > 0 && (
              <StatusChip tone="warning">{t("dr.readiness.badge", { count: notReady })}</StatusChip>
            )}
            <span className="text-muted-foreground">
              {report.rpo_target_secs > 0
                ? t("dr.report.target", { time: formatDuration(report.rpo_target_secs) })
                : t("dr.report.noTarget")}
            </span>
          </span>
        </div>
        <div className="overflow-x-auto">
          <Table aria-labelledby="dr-protection">
            <TableHeader>
              <TableRow>
                <TableHead>{t("dr.report.vm")}</TableHead>
                <TableHead>{t("dr.report.point")}</TableHead>
                <TableHead>{t("dr.report.pointAt")}</TableHead>
                <TableHead>{t("dr.report.age")}</TableHead>
                <TableHead>{t("dr.report.status")}</TableHead>
                <TableHead>{t("dr.readiness.column")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {report.protection.map((p) => (
                <TableRow key={p.vm}>
                  <TableCell className="font-medium">{p.vm}</TableCell>
                  <TableCell>
                    {p.backup ? (
                      <Link
                        to={`/backups?q=${encodeURIComponent(p.backup)}`}
                        className="underline-offset-4 hover:underline"
                      >
                        {p.backup}
                      </Link>
                    ) : (
                      "—"
                    )}
                  </TableCell>
                  <TableCell>{p.point_at !== undefined ? time(p.point_at) : "—"}</TableCell>
                  <TableCell className="tabular-nums">
                    {p.age_secs !== undefined ? formatDuration(p.age_secs) : "—"}
                  </TableCell>
                  <TableCell>
                    {p.ok ? (
                      <span className="text-success-fg">{t("dr.report.ok")}</span>
                    ) : (
                      <span className="font-medium text-danger-fg">
                        {t(`dr.issue.${p.issue ?? "no-recovery-point"}`)}
                      </span>
                    )}
                  </TableCell>
                  <TableCell>
                    <ReadinessCell readiness={readiness.get(p.vm)} />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      </section>
      <section aria-labelledby="dr-tests" className="flex flex-col gap-2">
        <h2 id="dr-tests" className="text-base font-semibold">
          {t("dr.report.tests")}
        </h2>
        {/* 그 시험 실행이 본 문제다(위 표는 지금 센 것 — 리뷰 2 웹 9): 그 실행으로 잇는다. */}
        {lastTest?.readiness_issues ? (
          <p className="text-sm text-warning-fg">
            {t("dr.readiness.lastTest", { count: lastTest.readiness_issues })}{" "}
            {lastTest.run && (
              <Link to={`/dr-runs/${lastTest.run}`} className="underline-offset-4 hover:underline">
                {t("dr.readiness.openLastTest")}
              </Link>
            )}
          </p>
        ) : null}
        {report.tests.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("dr.plan.neverTested")}</p>
        ) : (
          <RunsTable runs={report.tests} label={t("dr.report.tests")} showFailed />
        )}
      </section>
      <section aria-labelledby="dr-failover" className="flex flex-col gap-2">
        <h2 id="dr-failover" className="text-base font-semibold">
          {t("dr.report.lastFailover")}
        </h2>
        {report.last_failover ? (
          <RunsTable runs={[report.last_failover]} label={t("dr.report.lastFailover")} showFailed />
        ) : (
          <p className="text-sm text-muted-foreground">{t("dr.report.noFailover")}</p>
        )}
      </section>
    </div>
  );
}

/** 실행 요약 표(보고의 시험·장애 조치와 실행 기록 탭) */
function RunsTable({
  runs,
  label,
  showFailed = false,
}: {
  runs: readonly DrRunSummary[];
  label: string;
  showFailed?: boolean;
}) {
  const { t } = useTranslation();
  const time = useTime();
  if (runs.length === 0) {
    return <p className="pt-2 text-sm text-muted-foreground">{t("dr.runs.empty")}</p>;
  }
  return (
    <div className="overflow-x-auto">
      <Table aria-label={label}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("dr.runs.kind")}</TableHead>
            <TableHead>{t("common.state")}</TableHead>
            <TableHead>{t("dr.runs.started")}</TableHead>
            <TableHead>{t("dr.runs.rto")}</TableHead>
            {showFailed && <TableHead>{t("dr.runs.failedVms")}</TableHead>}
          </TableRow>
        </TableHeader>
        <TableBody>
          {runs.map((r) => (
            <TableRow key={r.id}>
              <TableCell>
                <Link to={`/dr-runs/${r.id}`} className="underline-offset-4 hover:underline">
                  {t(`dr.kind.${r.kind}`)}
                </Link>
              </TableCell>
              <TableCell>
                <RunStateChip state={r.state} />
              </TableCell>
              <TableCell>{time(r.started_at)}</TableCell>
              <TableCell className="tabular-nums">
                {r.rto_secs !== undefined ? formatDuration(r.rto_secs) : "—"}
                {r.prepare_secs !== undefined &&
                  ` (${t("dr.runs.prepare", { time: formatDuration(r.prepare_secs) })})`}
              </TableCell>
              {showFailed && <TableCell>{r.failed_vms.join(", ") || "—"}</TableCell>}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </div>
  );
}

/**
 * 계획 탭: 편집과 저장(PUT 통째, `If-Match`). 계획의 판은 status 쓰기(보호 상태·실행)로도 오르므로, 409이면 계획을 다시 읽어
 * spec이 편집을 시작한 때와 같으면 새 판으로 한 번 더 저장한다. spec이 바뀌었으면 그때만 알리고 "내 것으로 덮기"와 "다시 읽기
 * (고친 것 버림)"를 준다(리뷰 1 웹 1).
 */
function EditPlan({ plan, readOnly }: { plan: RecoveryPlan; readOnly: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const remotes = useRemotes();
  // 고치지 않았으면 늘 지금 계획을 보인다. 초안은 spec이 바뀔 때만 다시 만든다(그룹 key가 그리기마다 바뀌지 않게).
  const specKey = JSON.stringify(plan.spec);
  const [fresh, setFresh] = useState(() => ({
    key: specKey,
    draft: toDraft(plan.name, plan.spec),
  }));
  if (fresh.key !== specKey) {
    setFresh({ key: specKey, draft: toDraft(plan.name, plan.spec) });
  }
  const [stored, setStored] = useState(() => planEdits.get(plan.id));
  const edit: Edit = stored ?? { draft: fresh.draft, base: plan.spec, revision: plan.revision };
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<{
    message: string;
    latest?: RecoveryPlan;
    other?: string;
  } | null>(null);
  const [busy, setBusy] = useState(false);

  function keep(next: Edit | undefined) {
    if (next) {
      planEdits.set(plan.id, next);
    } else {
      planEdits.delete(plan.id);
    }
    setStored(next);
  }

  async function discard() {
    keep(undefined);
    setErrors({});
    setFailure(null);
    await refreshDr(queryClient);
  }

  const put = (revision: number) =>
    call(
      api.PUT("/dr-plans/{key}", {
        params: { path: { key: plan.id }, header: { "If-Match": revision } },
        body: { labels: plan.labels, spec: toSpec(edit.draft) },
      }),
    );
  const conflict = (err: unknown) => err instanceof ApiError && err.code === "revision_mismatch";

  async function save(over?: RecoveryPlan) {
    const found = validate(edit.draft, false);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return;
    }
    setBusy(true);
    setFailure(null);
    try {
      let saved;
      try {
        saved = await put(over ? over.revision : edit.revision);
      } catch (err) {
        if (over || !conflict(err)) {
          throw err;
        }
        const latest = await call(
          api.GET("/dr-plans/{key}", { params: { path: { key: plan.id } } }),
        );
        if (!sameSpec(latest.spec, edit.base)) {
          setFailure({ message: drErrorText(t, err), latest });
          return;
        }
        // 바뀐 것은 status뿐이다: 새 판으로 다시 저장한다.
        saved = await put(latest.revision);
      }
      toast.success(t("dr.edit.saved", { name: plan.name }));
      warnAlerts(t, saved.warnings);
      await refreshDr(queryClient);
      keep(undefined);
    } catch (err) {
      setFailure({ message: drErrorText(t, err), other: otherPlan(err) });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-4 pt-2">
      <PlanEditor
        draft={edit.draft}
        onChange={(draft) => keep({ ...edit, draft })}
        isNew={false}
        readOnly={readOnly || busy}
        errors={errors}
        remotes={remotes.data ?? []}
      />
      {failure && (
        <div role="alert" className="flex flex-wrap items-center gap-2 text-sm text-destructive">
          <span>{failure.message}</span>
          {failure.other && <OtherPlanLink plan={failure.other} />}
          {failure.latest && (
            <>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void save(failure.latest)}
              >
                {t("dr.edit.overwrite")}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void discard()}
              >
                {t("dr.edit.reload")}
              </Button>
            </>
          )}
        </div>
      )}
      {Object.keys(errors).length > 0 && (
        <p role="alert" className="text-sm text-destructive">
          {t("dr.edit.fix")}
        </p>
      )}
      {!readOnly && (
        <div className="flex flex-wrap gap-2">
          <Button disabled={busy} onClick={() => void save()}>
            {t("common.save")}
          </Button>
          {stored && (
            <Button variant="outline" disabled={busy} onClick={() => void discard()}>
              {t("dr.edit.discard")}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

/** 409 `dr_vm_in_other_plan`: 그 VM이 든 다른 계획으로 가는 길 */
function OtherPlanLink({ plan }: { plan: string }) {
  const { t } = useTranslation();
  return (
    <Link to={`/dr-plans/${encodeURIComponent(plan)}`} className="underline underline-offset-4">
      {t("dr.edit.openOtherPlan", { name: plan })}
    </Link>
  );
}

/** 새 계획의 단계(계획 85-6 틀 T3-C): 기본 → VM·차례 → 네트워크 맞추기 → 확인 */
const NEW_STEPS = ["basics", "groups", "maps", "confirm"] as const;
type NewStep = (typeof NEW_STEPS)[number];

/** 검사 오류 칸(`validate`)이 어느 단계의 것인지 */
function stepOfError(key: string): NewStep {
  if (/^(g\d|groups$|vms$)/.test(key)) {
    return "groups";
  }
  if (/^(net|sg|tnet)\d/.test(key)) {
    return "maps";
  }
  return "basics";
}

/**
 * 새 계획(`/dr-plans/-new`, 계획 85-6 — 단계 화면): 위 단계 줄 + 본문(같은 편집의 구획 하나) + 오른쪽 고정 요약 + 아래
 * [뒤로][다음]. "다음"은 그 단계의 칸만 보고, 마지막 "확인"에서 만든다(`POST /dr-plans` — 보내는 본문은 계획 탭 편집과 같다).
 */
export function NewPlanPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const remotes = useRemotes();
  const nodes = useList("node");
  const old = oldNodes(nodes.data);
  const [initial] = useState<Draft>(emptyDraft);
  const [draft, setDraft] = useState<Draft>(initial);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<{ message: string; other?: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const allowed = perms.can("write", "recovery-plan");
  const stepName = (s: NewStep) => t(`dr.wizard.step.${s}`);
  // 단계는 주소에(`?step=` — 뒤로·앞으로 가기가 단계 사이를 오간다). 앞 단계에 틀린 칸이 있으면 그 첫 단계를 보인다.
  const [params, setParams] = useSearchParams();
  const asked = Math.max(0, NEW_STEPS.indexOf(params.get("step") as NewStep));
  const invalid = Object.keys(validate(draft, true)).map((key) =>
    NEW_STEPS.indexOf(stepOfError(key)),
  );
  const at = Math.min(asked, ...invalid.filter((i) => i < asked));
  const step = NEW_STEPS[at]!;
  const go = (to: number) =>
    setParams(
      (p) => {
        const next = new URLSearchParams(p);
        if (to === 0) {
          next.delete("step");
        } else {
          next.set("step", NEW_STEPS[to]!);
        }
        return next;
      },
      { preventScrollReset: true },
    );

  // 단계가 바뀌면 포커스를 단계 제목으로(화면 읽기는 aria-live로 단계 이름을 듣는다). 처음 열 때는 옮기지 않는다.
  const heading = useRef<HTMLHeadingElement>(null);
  const shown = useRef(step);
  useEffect(() => {
    if (shown.current !== step) {
      shown.current = step;
      heading.current?.focus();
    }
  }, [step]);

  // 고친 초안을 두고 떠나면(취소·사이드바·새로 고침) 묻는다 — 단계 사이(같은 주소의 `?step=`)는 묻지 않는다.
  const created = useRef(false);
  const dirty = JSON.stringify(draft) !== JSON.stringify(initial);
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      dirty &&
      !busy &&
      !created.current &&
      !nextLocation.pathname.startsWith("/login") &&
      currentLocation.pathname !== nextLocation.pathname,
  );
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  /** 이 단계(들)의 칸을 본다. 틀린 칸이 있으면 그 단계로 가서 false. */
  function check(upto: number): boolean {
    const found = Object.fromEntries(
      Object.entries(validate(draft, true)).filter(
        ([key]) => NEW_STEPS.indexOf(stepOfError(key)) <= upto,
      ),
    );
    setErrors(found);
    const keys = Object.keys(found);
    if (keys.length === 0) {
      return true;
    }
    const first = Math.min(...keys.map((key) => NEW_STEPS.indexOf(stepOfError(key))));
    if (first !== at) {
      go(first);
    }
    return false;
  }

  async function create() {
    if (!check(NEW_STEPS.length - 1)) {
      return;
    }
    setBusy(true);
    setFailure(null);
    try {
      const plan = await call(
        api.POST("/dr-plans", { body: { name: draft.name, spec: toSpec(draft) } }),
      );
      toast.success(t("dr.edit.created", { name: plan.name }));
      warnAlerts(t, plan.warnings);
      created.current = true;
      await refreshDr(queryClient);
      void navigate(`/dr-plans/${encodeURIComponent(plan.name)}`);
    } catch (err) {
      setFailure({ message: drErrorText(t, err), other: otherPlan(err) });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-5">
      <PageHeader
        title={t("dr.plans.newTitle")}
        description={t("dr.plans.newDescription")}
        help="dr"
      />
      <UpgradeNotice old={old} />
      {!allowed ? (
        <p role="alert" className="text-sm text-destructive">
          {t("nav.noAccess")}
        </p>
      ) : (
        <>
          <WizardSteps
            steps={NEW_STEPS}
            current={at}
            label={t("dr.wizard.steps")}
            name={stepName}
          />
          <div className="grid min-w-0 gap-5 lg:grid-cols-[minmax(0,1fr)_340px]">
            <form
              noValidate
              aria-labelledby="dr-new-step"
              className="flex min-w-0 flex-col gap-4"
              onSubmit={(e) => {
                e.preventDefault();
                // 이 폼의 제출만(안에서 연 대화상자 — VM 고르기 — 의 제출은 포털이어도 React 나무로 올라온다)
                if (e.target !== e.currentTarget) {
                  return;
                }
                if (step === "confirm") {
                  void create();
                } else if (check(at)) {
                  setErrors({});
                  go(at + 1);
                }
              }}
            >
              <h2
                id="dr-new-step"
                ref={heading}
                tabIndex={-1}
                aria-live="polite"
                className="text-[13px] font-medium text-muted-foreground outline-none"
              >
                {t("dr.wizard.stepOf", {
                  n: at + 1,
                  total: NEW_STEPS.length,
                  name: stepName(step),
                })}
              </h2>
              {step === "confirm" ? (
                <PlanConfirm draft={draft} />
              ) : (
                <PlanEditor
                  draft={draft}
                  onChange={setDraft}
                  isNew
                  readOnly={busy}
                  errors={errors}
                  remotes={remotes.data ?? []}
                  only={step}
                />
              )}
              {failure && (
                <p role="alert" className="flex flex-wrap gap-2 text-sm text-destructive">
                  <span>{failure.message}</span>
                  {failure.other && <OtherPlanLink plan={failure.other} />}
                </p>
              )}
              {Object.keys(errors).length > 0 && (
                <p role="alert" className="text-sm text-destructive">
                  {t("dr.edit.fix")}
                </p>
              )}
              <WizardActions>
                <Button variant="outline" asChild>
                  <Link to="/dr-plans">{t("common.cancel")}</Link>
                </Button>
                {at > 0 && (
                  <Button
                    type="button"
                    variant="outline"
                    disabled={busy}
                    onClick={() => {
                      setErrors({});
                      go(at - 1);
                    }}
                  >
                    {t("dr.wizard.back")}
                  </Button>
                )}
                {step === "confirm" ? (
                  <Button type="submit" disabled={busy || old.length > 0}>
                    {t("common.create")}
                  </Button>
                ) : (
                  <Button type="submit" disabled={busy}>
                    {t("dr.wizard.next", { step: stepName(NEW_STEPS[at + 1]!) })}
                    <ChevronRight />
                  </Button>
                )}
              </WizardActions>
            </form>
            <PlanSummary draft={draft} />
          </div>
        </>
      )}
      <ConfirmDialog
        open={blocker.state === "blocked"}
        onOpenChange={(open) => {
          if (!open && blocker.state === "blocked") blocker.reset();
        }}
        title={t("forms.discardTitle")}
        description={t("forms.discardDescription")}
        confirmLabel={t("forms.discard")}
        onConfirm={async () => blocker.proceed?.()}
      />
    </div>
  );
}

/** 맵 줄 가운데 찬 것(비운 줄은 보내지 않는다) */
const filled = (pairs: Draft["networks"]) => pairs.filter((p) => p.from.trim() || p.to.trim());

/** 새 계획 오른쪽 고정 요약: 지금까지 고른 것 */
function PlanSummary({ draft }: { draft: Draft }) {
  const { t } = useTranslation();
  const vms = draft.groups.reduce((n, g) => n + g.vms.length, 0);
  const maps =
    filled(draft.networks).length +
    filled(draft.securityGroups).length +
    filled(draft.testNetworks).length;
  const rows: [string, string][] = [
    [t("common.name"), draft.name || "—"],
    [t("dr.plan.source"), draft.source || "—"],
    [t("dr.edit.pool"), draft.pool || "—"],
    [t("dr.edit.rpo"), draft.rpoHours || "—"],
    [t("dr.edit.groups"), t("dr.wizard.groupsCount", { groups: draft.groups.length, vms })],
    [t("dr.wizard.maps"), String(maps)],
  ];
  return (
    <aside
      aria-labelledby="dr-new-summary"
      className="flex h-fit flex-col gap-3 rounded-[10px] border bg-card p-5 shadow-[0_1px_2px_oklch(0_0_0/6%)] lg:sticky lg:top-4"
    >
      <h2 id="dr-new-summary" className="font-semibold">
        {t("dr.wizard.summary")}
      </h2>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-sm">
        {rows.map(([label, value]) => (
          <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="[overflow-wrap:anywhere]">{value}</dd>
          </div>
        ))}
      </dl>
    </aside>
  );
}

/** 확인 단계: 부팅 차례와 맞출 이름을 한눈에(고치려면 "뒤로") */
function PlanConfirm({ draft }: { draft: Draft }) {
  const { t } = useTranslation();
  const maps: [string, Draft["networks"]][] = [
    [t("dr.edit.networks"), filled(draft.networks)],
    [t("dr.edit.securityGroups"), filled(draft.securityGroups)],
    [t("dr.edit.testNetworks"), filled(draft.testNetworks)],
  ];
  return (
    <div className="flex flex-col gap-5">
      <Section title={t("dr.edit.groups")} description={t("dr.wizard.confirmHint")}>
        <ol className="flex flex-col gap-2">
          {draft.groups.map((g, i) => (
            <li key={g.key} className="rounded-lg border p-3 text-sm">
              <p className="font-medium">{t("dr.edit.groupLabel", { n: i + 1, name: g.name })}</p>
              <p className="text-muted-foreground">
                {t(`dr.wait.${g.wait}`)} · {g.vms.map((v) => v.vm).join(", ") || "—"}
              </p>
            </li>
          ))}
        </ol>
      </Section>
      <Section title={t("dr.wizard.maps")}>
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
          {maps.map(([label, pairs]) => (
            <div key={label} className="contents">
              <dt className="text-muted-foreground">{label}</dt>
              <dd className="[overflow-wrap:anywhere]">
                {pairs.length === 0
                  ? t("dr.edit.noMappings")
                  : pairs.map((p) => `${p.from} → ${p.to}`).join(", ")}
              </dd>
            </div>
          ))}
        </dl>
      </Section>
    </div>
  );
}
