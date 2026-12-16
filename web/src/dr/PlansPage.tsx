import { Plus } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions } from "@/components/RowActions";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { oldNodes, type RecoveryPlan, usePlans } from "@/dr/api";
import { formatDuration } from "@/dr/model";
import { RpoBar, RunStateChip } from "@/dr/parts";
import { useCreateParam } from "@/lib/createParam";

/** 기능 `dr-plans`를 모르는 노드가 있으면 그 이름(쓰기는 409 `cluster_upgrading`이므로 먼저 알린다) */
export function UpgradeNotice({ old }: { old: string[] }) {
  const { t } = useTranslation();
  if (old.length === 0) {
    return null;
  }
  return (
    <p role="status" className="rounded-md border border-warning bg-warning-soft px-3 py-2 text-sm">
      {t("dr.upgrading", { nodes: old.join(", ") })}
    </p>
  );
}

function vmCount(plan: RecoveryPlan) {
  return plan.spec.groups.reduce((n, g) => n + g.vms.length, 0);
}

/**
 * 백업·복구 › DR(재해 복구)(계획 76 §4): 복구 계획 목록 — 원천(원격), 보호 VM 수, RPO 지킴 막대, 마지막 시험의 RTO·결과, 도는 실행.
 * 만들기는 루트 `cluster.admin`(`recovery-plan` 쓰기)이고 새 계획은 편집 화면(`/dr-plans/-new`)이다. 늦게 읽는 조각이다.
 */
export function PlansPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const plans = usePlans(perms.reads("recovery-plan"));
  const nodes = useList("node");
  const old = oldNodes(nodes.data);
  const write = perms.can("write", "recovery-plan") && nodes.data !== undefined && old.length === 0;
  // `?create=1`(+ `from`·`panel`·`draft`)은 새 계획 작성기 화면으로 넘긴다
  useCreateParam((p) => {
    const q = new URLSearchParams(
      Object.entries(p).filter((e): e is [string, string] => e[1] !== undefined),
    );
    void navigate(`/dr-plans/-new${q.size > 0 ? `?${q}` : ""}`);
  }, write);
  const items = plans.data ?? [];
  const state = useTableState("dr-plans");

  const newButton = write && (
    <Button asChild>
      <Link to="/dr-plans/-new">
        <Plus />
        {t("dr.plans.new")}
      </Link>
    </Button>
  );

  const href = (p: RecoveryPlan) => `/dr-plans/${encodeURIComponent(p.name)}`;
  const columns: Column<RecoveryPlan>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (p) => p.name,
      className: "font-medium",
      cell: (p) => (
        <Link to={href(p)} className="underline-offset-4 hover:underline">
          {p.name}
        </Link>
      ),
    },
    {
      id: "source",
      header: t("dr.plan.source"),
      value: (p) => p.spec.source,
      cell: (p) => p.spec.source,
    },
    {
      id: "vms",
      header: t("dr.plan.vms"),
      numeric: true,
      value: vmCount,
      cell: vmCount,
    },
    {
      id: "rpo",
      header: t("dr.plan.rpo"),
      cell: (p) => <RpoBar protection={p.status.protection} />,
    },
    {
      id: "lastTest",
      header: t("dr.plan.lastTest"),
      priority: 2,
      cell: (p) => {
        const last = p.status.last_test;
        return last ? (
          <span className="flex flex-wrap items-center gap-2">
            <RunStateChip state={last.result} />
            <span className="text-xs tabular-nums">
              {last.rto_secs !== undefined
                ? t("dr.rto", { time: formatDuration(last.rto_secs) })
                : "—"}
            </span>
          </span>
        ) : (
          <span className="text-xs text-muted-foreground">{t("dr.plan.neverTested")}</span>
        );
      },
    },
    {
      id: "running",
      header: t("dr.plan.running"),
      priority: 2,
      cell: (p) =>
        p.status.run ? (
          <Link
            to={`/dr-runs/${p.status.run}`}
            className="text-sm underline-offset-4 hover:underline"
          >
            <RunStateChip state="running" />
          </Link>
        ) : (
          "—"
        ),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (p) => (
        <RowActions
          name={p.name}
          similar={
            write ? () => void navigate(`/dr-plans/-new?from=${encodeURIComponent(p.name)}`) : null
          }
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="dr-plans-title"
        nav="/dr-plans"
        help="dr"
        intro={t("dr.help.intro")}
        actions={items.length > 0 && newButton}
      />
      <UpgradeNotice old={old} />
      <DataTable
        id="dr-plans"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(p) => void navigate(href(p))}
        labelledBy="dr-plans-title"
        rows={items}
        columns={columns}
        rowId={(p) => p.id}
        rowName={(p) => p.name}
        query={plans}
        state={state}
        search={(p) => `${p.name} ${p.spec.source}`}
        pageSize="fit"
        empty={t("dr.plans.empty")}
        emptyState={
          <EmptyState
            title={t("dr.plans.empty")}
            description={t("dr.plans.emptyHint")}
            diagram="replicationDr"
            help="dr.page"
            action={newButton}
          />
        }
      />
    </div>
  );
}
