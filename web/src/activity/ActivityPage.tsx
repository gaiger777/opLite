import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { AuditEntry, Task } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { readsAudit } from "@/layout/nav";
import { EntrySummary } from "@/audit/AuditPage";
import { auditOutcome, auditTarget, describeAudit } from "@/audit/describe";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { PeekFacts } from "@/components/data-table/PeekFacts";
import { useTableState } from "@/components/data-table/state";
import { PageHeader } from "@/components/PageHeader";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { actorName, type HistoryEntry, PERIODS, useTimeline } from "@/history/api";
import { changeSummary, kindName } from "@/history/describe";
import { markFailuresSeen } from "@/layout/badges";
import { uuidTime } from "@/lib/format";
import { failureTitle } from "@/tasks/failures/failure";
import { requesterName, useTaskHref } from "@/tasks/taskLink";
import { useTargetLookup } from "@/tasks/TaskTable";
import { taskTarget } from "@/tasks/target";
import { describeTask } from "@/tasks/tasks";

/** 고를 수 있는 기간(지금부터 거꾸로) */
const RANGES = ["1h", "24h", "7d"] as const;
type Range = (typeof RANGES)[number];
const FILTER_KEYS = ["kind", "result"] as const;

type Kind = "task" | "change" | "audit";
type Result = "ok" | "failed" | "running";

/** 시간줄 한 줄 — 작업·설정 변경·감사(작업·변경으로 이미 보이는 요청은 뺀다) */
interface Row {
  id: string;
  kind: Kind;
  at: number;
  title: string;
  who: string;
  result?: Result;
  reason?: string;
  task?: Task;
  change?: HistoryEntry;
  audit?: AuditEntry;
}

const RESULT_TONE: Record<Result, StatusTone> = {
  ok: "success",
  failed: "danger",
  running: "info",
};

/**
 * 활동(계획 110-8, 설계 D5): 작업·설정 변경·감사(admin)를 **한 시간줄**로. 같은 요청이 남긴 작업·변경·감사는 한 줄이다(감사 줄은
 * 작업·변경이 말하지 않는 것만 — 로그인, 실패한 요청 …). 거르기: 종류·결과·찾기·기간. 줄을 누르면 옆 상세(넓은 창)·서랍에 그
 * 줄의 자세한 것과 원래 화면(작업 서랍·설정 기록·감사 로그)으로 가는 길. 원래 화면들은 같은 항목의 화면 탭으로 남는다.
 */
export function ActivityPage() {
  const { t } = useTranslation();
  const api = useApi();
  const reader = readsAudit(usePermissions());
  const [params, setParams] = useSearchParams();
  const range: Range = RANGES.find((r) => r === params.get("period")) ?? "24h";
  const state = useTableState("activity", FILTER_KEYS);
  const tasks = useList("task");
  // 이 화면을 열면 실패한 작업은 본 것 — 사이드바 점이 꺼진다
  useEffect(() => markFailuresSeen(tasks.data ?? []), [tasks.data]);
  const vms = useList("vm");
  const nodes = useList("node");
  const lookup = useTargetLookup();
  const changes = useTimeline({ period: range });
  const audit = useQuery({
    queryKey: ["audit", "activity", range],
    queryFn: () =>
      call(
        api.GET("/audit", { params: { query: { since: String(Date.now() - PERIODS[range]) } } }),
      ),
    enabled: reader,
  });
  const names = useMemo(() => new Map((vms.data ?? []).map((vm) => [vm.id, vm.name])), [vms.data]);
  const taskById = useMemo(
    () => new Map((tasks.data ?? []).map((task) => [task.id, task])),
    [tasks.data],
  );

  const now = Math.max(tasks.dataUpdatedAt, changes.dataUpdatedAt, audit.dataUpdatedAt);
  const rows = useMemo(() => {
    const since = now - PERIODS[range];
    const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name;
    const out: Row[] = [];
    for (const task of tasks.data ?? []) {
      const at = uuidTime(task.id).getTime();
      if (at < since) continue;
      const state = task.status.state;
      out.push({
        id: `task:${task.id}`,
        kind: "task",
        at,
        title: describeTask(task, t, taskTarget(task, lookup).name, nodeName),
        who: requesterName(task, t),
        result: state === "failed" ? "failed" : state === "succeeded" ? "ok" : "running",
        reason:
          state === "failed"
            ? (failureTitle(task, t) ?? task.status.error ?? undefined)
            : undefined,
        task,
      });
    }
    const told = new Set<string>();
    for (const entry of changes.data?.pages.flatMap((page) => page.items) ?? []) {
      if (entry.request) told.add(entry.request);
      out.push({
        id: `change:${entry.kind}:${entry.id}:${entry.revision}`,
        kind: "change",
        at: entry.at_ms,
        title: `${t(`history.ops.${entry.op}`)} · ${kindName(entry.kind, t)} ${entry.name}`,
        who: actorName(entry.actor),
        reason: changeSummary(entry, t).join(" · ") || undefined,
        change: entry,
      });
    }
    for (const entry of audit.data?.entries ?? []) {
      // 작업·변경이 이미 말하는 요청은 한 줄로(감사 줄을 따로 두지 않는다)
      if ((entry.task && taskById.has(entry.task)) || told.has(entry.id)) continue;
      const outcome = auditOutcome(entry, t);
      const described = describeAudit(entry, t, names);
      const target = auditTarget(entry, described, names);
      out.push({
        id: `audit:${entry.id}`,
        kind: "audit",
        at: entry.time,
        title: [described ?? entry.action, target].filter(Boolean).join(" · "),
        who: entry.user ?? t("auditOps.ui.byNode"),
        result: outcome ? (outcome.failed ? "failed" : "ok") : undefined,
        reason: outcome?.failed ? outcome.text : undefined,
        audit: entry,
      });
    }
    return out.sort((a, b) => b.at - a.at);
  }, [tasks.data, changes.data, audit.data, now, range, t, lookup, nodes.data, names, taskById]);

  const columns: Column<Row>[] = [
    {
      id: "at",
      header: t("activity.when"),
      value: (row) => row.at,
      cell: (row) => <Stamp time={new Date(row.at)} />,
    },
    {
      id: "kind",
      header: t("activity.kind"),
      cell: (row) => <StatusChip tone="neutral">{t(`activity.kinds.${row.kind}`)}</StatusChip>,
    },
    {
      id: "title",
      header: t("activity.what"),
      className: "max-w-[36rem] whitespace-normal",
      cell: (row) => (
        <span className="flex flex-col">
          <span className="font-medium">{row.title}</span>
          {row.reason && (
            <span className="line-clamp-1 text-xs text-muted-foreground">{row.reason}</span>
          )}
        </span>
      ),
    },
    { id: "who", header: t("activity.who"), value: (row) => row.who, cell: (row) => row.who },
    {
      id: "result",
      header: t("activity.result"),
      cell: (row) =>
        row.result ? (
          <StatusChip tone={RESULT_TONE[row.result]}>
            {t(`activity.results.${row.result}`)}
          </StatusChip>
        ) : (
          "—"
        ),
    },
  ];
  const query = {
    isPending: tasks.isPending || changes.isPending || (reader && audit.isPending),
    isError: tasks.isError && changes.isError,
    error: tasks.error ?? changes.error,
  };
  return (
    <div className="flex flex-col gap-4">
      <PageHeader id="activity-title" nav="/activity" intro={t("activity.intro")} />
      <DataTable<Row>
        id="activity"
        labelledBy="activity-title"
        rows={rows}
        columns={columns}
        rowId={(row) => row.id}
        rowName={(row) => row.id}
        query={query}
        empty={t("activity.empty")}
        state={state}
        search={(row) => `${row.title} ${row.who} ${row.reason ?? ""}`}
        filters={[
          {
            id: "kind",
            label: t("activity.kind"),
            options: (["task", "change", ...(reader ? ["audit" as const] : [])] as Kind[]).map(
              (k) => ({ value: k, label: t(`activity.kinds.${k}`) }),
            ),
            test: (row, value) => row.kind === value,
          },
          {
            id: "result",
            label: t("activity.result"),
            options: (["failed", "running", "ok"] as const).map((r) => ({
              value: r,
              label: t(`activity.results.${r}`),
            })),
            test: (row, value) => row.result === value,
          },
        ]}
        toolbarEnd={
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={range}
            onValueChange={(v) =>
              v &&
              setParams(
                (p) => {
                  if (v === "24h") p.delete("period");
                  else p.set("period", v);
                  return p;
                },
                { replace: true },
              )
            }
            aria-label={t("activity.period")}
          >
            {RANGES.map((r) => (
              <ToggleGroupItem key={r} value={r} className="px-2.5 text-xs">
                {t(`activity.periods.${r}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        }
        pageSize="fit"
        peek={(row) => <ActivityDetail row={row} tasks={taskById} names={names} />}
        dock
        keys
      />
    </div>
  );
}

/** 옆 상세: 그 줄의 자세한 것과 원래 화면으로 가는 길 */
function ActivityDetail({
  row,
  tasks,
  names,
}: {
  row: Row;
  tasks: ReadonlyMap<string, Task>;
  names: ReadonlyMap<string, string>;
}) {
  const { t } = useTranslation();
  const taskHref = useTaskHref();
  let body: ReactNode = null;
  let open: { to: string; label: string } | null = null;
  if (row.task) {
    body = (
      <PeekFacts
        facts={[
          [t("activity.who"), row.who],
          ...(row.reason ? [[t("activity.why"), row.reason] as [string, ReactNode]] : []),
        ]}
      />
    );
    open = { to: taskHref(row.task.id), label: t("activity.openTask") };
  } else if (row.change) {
    const lines = changeSummary(row.change, t);
    body = (
      <div className="flex flex-col gap-2 px-4">
        <PeekFacts facts={[[t("activity.who"), row.who]]} />
        {lines.length > 0 && (
          <ul className="list-disc pl-5 text-sm">
            {lines.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        )}
      </div>
    );
    open = {
      to: `/history?kind=${encodeURIComponent(row.change.kind)}&key=${encodeURIComponent(row.change.id)}`,
      label: t("activity.openHistory"),
    };
  } else if (row.audit) {
    body = (
      <div className="px-4">
        <EntrySummary entry={row.audit} tasks={tasks} names={names} />
      </div>
    );
    open = { to: "/audit", label: t("activity.openAudit") };
  }
  return (
    <>
      <SheetHeader>
        <SheetTitle className="pr-8">{row.title}</SheetTitle>
        <SheetDescription asChild>
          <div className="flex items-center gap-2">
            <StatusChip tone="neutral">{t(`activity.kinds.${row.kind}`)}</StatusChip>
            {row.result && (
              <StatusChip tone={RESULT_TONE[row.result]}>
                {t(`activity.results.${row.result}`)}
              </StatusChip>
            )}
            <Stamp time={new Date(row.at)} />
          </div>
        </SheetDescription>
      </SheetHeader>
      {body}
      {open && (
        <div className="p-4">
          <Button size="sm" asChild>
            <Link to={open.to}>{open.label}</Link>
          </Button>
        </div>
      )}
    </>
  );
}
