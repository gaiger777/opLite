import { cn } from "cn";
import { BellOff, Send } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";

import { AlertList } from "@/alerts/AlertList";
import { AlertRulesTab } from "@/alerts/AlertRulesTab";
import { SilenceDialog } from "@/alerts/SilenceDialog";
import { draftFor, type SilenceDraft } from "@/alerts/silences";
import { SilencesTab } from "@/alerts/SilencesTab";
import {
  HISTORY_PERIODS,
  type NotificationRecord,
  useAlertHistory,
  useAlertRules,
  useAlerts,
} from "@/alerts/alerts";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable, useIsPhone } from "@/components/data-table/DataTable";
import { LogFilters } from "@/components/data-table/LogFilters";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { markAlertsSeen } from "@/layout/badges";
import { usePageViews } from "@/layout/pageViews";
import { stateHint } from "@/stateHints/stateHint";
import { alertHref } from "@/tasks/target";

/** 보낸 알림 표가 주소에 두는 거름 키 */
const HISTORY_FILTER_KEYS = ["status", "state", "node", "target", "period"] as const;
const TABS = ["active", "rules", "silences", "history"] as const;

/**
 * 경보: 활성 경보, 규칙, 보낸 알림 기록(`?tab=active|rules|history`). `/alerts/rules/-new?when=<식>&nodes=…&name=…`
 * (계획 82-6 — 하드웨어 탭의 "이 부품 경보 만들기")는 규칙 탭에서 미리 채운 새 규칙 대화상자를 연다.
 */
export function AlertsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const creating = /\/alerts\/rules\/-new\/?$/.test(useLocation().pathname);
  // 규칙 목록은 루트 `alert.read`다(서버 `Root(AlertRead)`). 폴더에만 있으면 탭을 보이지 않는다.
  // 무음(계획 111-2)도 루트 `alert.read`다.
  const tabs = TABS.filter(
    (id) => (id !== "rules" && id !== "silences") || perms.has("alert.read"),
  );
  const tab =
    creating && tabs.includes("rules")
      ? "rules"
      : (tabs.find((id) => id === params.get("tab")) ?? "active");
  // 활성·규칙·보낸 알림은 화면 탭 줄의 보기다(계획 110-7)
  usePageViews(
    tabs.map((id) => ({ id, label: t(`alerts.tab.${id}`) })),
    tab,
  );
  const [prefill] = useState(() =>
    creating
      ? {
          when: params.get("when") ?? undefined,
          nodes: params.get("nodes") ?? undefined,
          name: params.get("name") ?? undefined,
          from: params.get("from") ?? undefined,
          draft: params.get("draft") ?? undefined,
        }
      : undefined,
  );
  // 규칙·무음 탭은 제 동작 단추를 화면 머리 오른쪽에 둔다
  const header = (actions?: React.ReactNode) => (
    <PageHeader nav="/alerts" help="alerts" intro={t("help.alerts.intro")} actions={actions} />
  );
  return (
    <div className="flex flex-col gap-4">
      {tab !== "rules" && tab !== "silences" && header()}
      {tab === "active" && <ActiveAlerts rulesTab={tabs.includes("rules")} />}
      {tab === "rules" && (
        <AlertRulesTab
          header={header}
          prefill={creating ? prefill : undefined}
          onPrefillDone={() => navigate("/alerts?tab=rules", { replace: true })}
        />
      )}
      {tab === "silences" && <SilencesTab header={header} />}
      {tab === "history" && <NotificationHistory />}
    </div>
  );
}

/** 답하지 않은 노드·옛 노드(그 노드의 경보·기록은 빠졌다) */
export function MissingNodes({
  unreachable,
  unsupported,
}: {
  unreachable: string[];
  unsupported: string[];
}) {
  const { t } = useTranslation();
  return (
    <>
      {unreachable.length > 0 && (
        <p className="text-sm text-muted-foreground">
          {t("alerts.unreachable", { nodes: unreachable.join(", ") })}
        </p>
      )}
      {unsupported.length > 0 && (
        <p className="text-sm text-muted-foreground">
          {t("alerts.unsupported", { nodes: unsupported.join(", ") })}
        </p>
      )}
    </>
  );
}

/**
 * 활성 경보. 비었으면 조용한 까닭이 "문제없음"인지 "아무것도 안 지켜봄"인지 보이게 켜진 규칙 수를 함께 말한다(계획 85-7 —
 * "규칙 20개 중 0개 켜짐"). 규칙을 읽을 수 있으면(`rulesTab`) 규칙 탭으로 가는 단추도 둔다.
 */
function ActiveAlerts({ rulesTab }: { rulesTab: boolean }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [silencing, setSilencing] = useState<SilenceDraft | null>(null);
  const alerts = useAlerts();
  const rules = useAlertRules(rulesTab);
  // 활성 경보를 보면 메뉴의 점이 꺼진다(활동과 같게)
  useEffect(() => markAlertsSeen(alerts.data?.alerts ?? []), [alerts.data]);
  if (!alerts.data) {
    return <ListPending error={alerts.error} />;
  }
  const total = rules.data?.length ?? 0;
  const on = rules.data?.filter((r) => r.spec.enabled).length ?? 0;
  const watching =
    rules.data === undefined
      ? null
      : total === 0
        ? t("alerts.noRules")
        : on === 0
          ? t("alerts.watchingNone", { total })
          : t("alerts.watching", { total, on });
  return (
    <div className="flex flex-col gap-2">
      {alerts.data.alerts.length === 0 ? (
        <EmptyState
          icon={BellOff}
          title={t("alerts.none")}
          description={
            <>
              {t("help.alerts.empty")}
              {watching && (
                <span
                  data-watching=""
                  className={cn("mt-1 block font-medium", on === 0 && "text-warning-fg")}
                >
                  {watching}
                </span>
              )}
            </>
          }
          help="alerts.page"
          action={
            rulesTab &&
            rules.data !== undefined && (
              <Button variant={on === 0 ? "default" : "outline"} asChild>
                <Link
                  to={on === 0 && total > 0 ? "/alerts?tab=rules&enabled=off" : "/alerts?tab=rules"}
                >
                  {t("alerts.openRules")}
                </Link>
              </Button>
            )
          }
        />
      ) : (
        <AlertList
          alerts={alerts.data.alerts}
          label={t("alerts.tab.active")}
          subjectHref={alertHref}
          onSilence={
            perms.has("alert.manage") ? (alert) => setSilencing(draftFor(alert)) : undefined
          }
        />
      )}
      {silencing && <SilenceDialog draft={silencing} onClose={() => setSilencing(null)} />}
      <MissingNodes unreachable={alerts.data.unreachable} unsupported={alerts.data.unsupported} />
    </div>
  );
}

const NOTIFICATION_STATES: NotificationRecord["state"][] = ["firing", "resolved", "event", "test"];
/** 줄의 어림 높이(실패 줄은 오류 한 줄이 더 있다)와 표 밖(머리·탭·거르기) */
const HISTORY_FIT = { rowHeight: 44, chrome: 460 };

/**
 * 경보 › 보낸 알림(계획 85-3 — 틀 T5): 다른 기록 화면과 같은 거르기 막대(상태 칩 모두·보냄·실패 n, 찾기, 종류·노드·알림
 * 받을 곳·기간 칩 — "적용" 없이 바로, 주소에 남는다). 결과가 맨 앞이고 시각은 정확하게(해·초까지). 1분마다 다시 읽어도 표가
 * 흔들리지 않는다(`DataTable`의 차분한 줄·고정 열 폭).
 */
function NotificationHistory() {
  const { t } = useTranslation();
  const phone = useIsPhone();
  const state = useTableState("alert-history", HISTORY_FILTER_KEYS);
  const period = HISTORY_PERIODS.find((p) => p === state.get("period")) ?? "day";
  const history = useAlertHistory(period);
  const records = useMemo(() => history.data?.records ?? [], [history.data]);
  const status = state.get("status");
  const q = state.q.trim().toLowerCase();
  // 상태를 뺀 거름(상태 칩의 수는 이것으로 센다)
  const base = records.filter(
    (r) =>
      (!state.get("state") || r.state === state.get("state")) &&
      (!state.get("node") || r.node === state.get("node")) &&
      (!state.get("target") || r.target === state.get("target")) &&
      (q === "" ||
        [r.rule, r.subject, r.target, r.error].some((v) => v?.toLowerCase().includes(q))),
  );
  const failed = base.filter((r) => !r.ok).length;
  // 줄 id: 같은 때·노드·대상·규칙의 기록이 둘 있을 수 있어 차례 번호를 붙인다 — 오래된 쪽부터 세어 새 기록이 위에 와도 바뀌지
  // 않는다
  const ids = useMemo(() => {
    const out = new Map<NotificationRecord, string>();
    const seen = new Map<string, number>();
    for (const r of [...records].reverse()) {
      const base = `${r.at}/${r.node}/${r.target ?? ""}/${r.rule ?? ""}/${r.subject ?? ""}/${r.state}`;
      const n = seen.get(base) ?? 0;
      seen.set(base, n + 1);
      out.set(r, n === 0 ? base : `${base}#${n}`);
    }
    return out;
  }, [records]);
  const shown =
    status === "sent"
      ? base.filter((r) => r.ok)
      : status === "failed"
        ? base.filter((r) => !r.ok)
        : base;
  const values = (pick: (r: NotificationRecord) => string | undefined, current: string) =>
    [...new Set([...records.map(pick), current].filter((v): v is string => !!v))]
      .sort()
      .map((v) => ({ value: v, label: v }));
  const result: Column<NotificationRecord> = {
    id: "result",
    header: t("alerts.history.result"),
    cell: (r) =>
      r.ok ? (
        <StatusChip tone="success">{t("alerts.history.sent")}</StatusChip>
      ) : (
        <>
          <StatusChip tone="danger" hint={stateHint("alerts.sendFailed")}>
            {t("alerts.history.failed")}
          </StatusChip>
          {r.error && (
            <span className="block text-xs break-words whitespace-normal text-muted-foreground">
              {r.error}
            </span>
          )}
        </>
      ),
  };
  const rule: Column<NotificationRecord> = {
    id: "rule",
    header: t("alerts.history.rule"),
    className: "whitespace-normal",
    cell: (r) => r.rule ?? "—",
  };
  const columns: Column<NotificationRecord>[] = [
    // 휴대폰 카드는 규칙이 첫 줄, 결과·시각이 둘째 줄이다
    ...(phone ? [rule, result] : [result, rule]),
    {
      id: "state",
      header: t("alerts.history.state"),
      className: "whitespace-nowrap",
      cell: (r) => t(`alerts.history.states.${r.state}`),
    },
    {
      id: "subject",
      header: t("alerts.history.subject"),
      className: "font-mono text-xs break-all whitespace-normal",
      cell: (r) => r.subject ?? "—",
    },
    { id: "target", header: t("alerts.history.target"), priority: 2, cell: (r) => r.target ?? "—" },
    { id: "node", header: t("common.node"), priority: 2, cell: (r) => r.node },
    {
      id: "at",
      header: t("alerts.history.at"),
      className: "w-[8.5rem] whitespace-nowrap",
      cell: (r) => <Stamp time={new Date(r.at)} />,
    },
  ];
  return (
    <div className="flex flex-col gap-2">
      <LogFilters
        label={t("alerts.history.filters")}
        state={state}
        statuses={[
          { value: "", label: t("alerts.history.all"), count: base.length },
          { value: "sent", label: t("alerts.history.sent"), count: base.length - failed },
          { value: "failed", label: t("alerts.history.failed"), count: failed, tone: "danger" },
        ]}
        searchLabel={t("alerts.history.search")}
        searchPlaceholder={t("alerts.history.searchPlaceholder")}
        filters={[
          {
            id: "state",
            label: t("alerts.history.state"),
            options: NOTIFICATION_STATES.map((s) => ({
              value: s,
              label: t(`alerts.history.states.${s}`),
            })),
          },
          {
            id: "node",
            label: t("common.node"),
            options: values((r) => r.node, state.get("node")),
          },
          {
            id: "target",
            label: t("alerts.history.target"),
            options: values((r) => r.target, state.get("target")),
          },
          {
            id: "period",
            label: t("alerts.history.period"),
            fallback: "day",
            options: HISTORY_PERIODS.map((p) => ({
              value: p,
              label: t(`alerts.history.periods.${p}`),
            })),
          },
        ]}
      />
      {history.isSuccess && records.length === 0 ? (
        <EmptyState
          icon={Send}
          title={t("alerts.history.empty")}
          description={t("help.alerts.historyEmpty")}
          help="alerts.page"
        />
      ) : (
        <DataTable
          id="alert-history"
          rows={shown}
          columns={columns}
          rowId={(r) => ids.get(r)!}
          rowName={(r) => r.rule ?? r.target ?? r.node}
          query={history}
          label={t("alerts.tab.history")}
          empty={records.length > 0 ? t("table.noMatch") : t("alerts.history.empty")}
          pageSize="fit"
          fit={HISTORY_FIT}
          phoneCard={(r) => (
            <div className="flex items-center justify-between gap-2 text-xs">
              {result.cell(r)}
              <Stamp time={new Date(r.at)} className="text-muted-foreground" />
            </div>
          )}
        />
      )}
      {history.data?.truncated && (
        <p className="text-sm text-muted-foreground">{t("alerts.history.truncated")}</p>
      )}
      {history.data && (
        <MissingNodes
          unreachable={history.data.unreachable}
          unsupported={history.data.unsupported}
        />
      )}
    </div>
  );
}
