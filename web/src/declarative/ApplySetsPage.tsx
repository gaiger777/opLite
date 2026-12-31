import { FileDown, FileUp } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  type ApplySet,
  appliedAtMs,
  kindCounts,
  useApplySets,
  useRefreshWhileApplying,
} from "@/declarative/api";
import { canRestoreAnything } from "@/history/api";
import { kindName } from "@/history/describe";
import { formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

/** 묶음의 비교 칩: 마지막 오류 > 다른 리소스 수 > 같음(아직 견주지 않았으면 그것) */
export function DriftChip({ set }: { set: ApplySet }) {
  const { t } = useTranslation();
  const drift = set.status.drift?.items ?? [];
  if (set.status.last_error) {
    return (
      <StatusChip tone="danger" hint={stateHint("apply.failed", { error: set.status.last_error })}>
        {t("declarative.sets.failed")}
      </StatusChip>
    );
  }
  if (drift.length > 0) {
    return (
      <StatusChip tone="warning" hint={stateHint("apply.drifted")}>
        {t("declarative.sets.drifted", { count: drift.length })}
      </StatusChip>
    );
  }
  if (!set.status.drift) {
    return (
      <StatusChip tone="neutral" hint={stateHint("apply.unchecked")}>
        {t("declarative.sets.unchecked")}
      </StatusChip>
    );
  }
  return <StatusChip tone="success">{t("declarative.sets.inSync")}</StatusChip>;
}

/** "가상 머신 2 · 볼륨 2 · 네트워크 1" — 묶음이 무엇을 관리하나 */
export function useManagedSummary(): (set: ApplySet) => string {
  const { t } = useTranslation();
  return (set) =>
    kindCounts(set)
      .map(([kind, count]) => t("declarative.sets.count", { kind: kindName(kind, t), count }))
      .join(" · ");
}

/** 마지막 적용: 누가·언제와 결과(성공·실패) */
export function LastApplied({ set }: { set: ApplySet }) {
  const { t, i18n } = useTranslation();
  const at = appliedAtMs(set);
  if (at === undefined) {
    return <>—</>;
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
      <span>
        {t("declarative.sets.appliedBy", {
          time: formatTime(new Date(at), i18n.language),
          user: set.status.applied_by ?? "—",
        })}
      </span>
      {set.status.last_error ? (
        <StatusChip
          tone="danger"
          hint={stateHint("apply.failed", { error: set.status.last_error })}
        >
          {t("declarative.sets.applyFailed")}
        </StatusChip>
      ) : (
        <StatusChip tone="success">{t("declarative.sets.applyOk")}</StatusChip>
      )}
    </span>
  );
}

// YAML 읽개와 편집기는 열 때 받는다.
const ApplyYamlDialog = lazy(() =>
  import("@/declarative/ApplyYamlDialog").then((m) => ({ default: m.ApplyYamlDialog })),
);
const ExportLiveDialog = lazy(() =>
  import("@/declarative/ExportLiveDialog").then((m) => ({ default: m.ExportLiveDialog })),
);

/**
 * 기록 › 코드로 관리(YAML)(계획 73 §12.5·§13, 계획 77-7): 머리의 "YAML 적용"·"YAML로 내보내기"(명령 없이 화면에서 — 사용자
 * 2026-12-31. 무엇인지는 화면 안내가 설명한다)와 묶음 목록 — 이름·무엇을 관리하나(종류별 수)·
 * 마지막 적용(누가·언제·결과)·파일과 비교(같음·n개 다름 → 상세의 비교로). 루트 `system.read`로 읽는다. 늦게 읽는 조각이다.
 */
export function ApplySetsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const readable = perms.reads("apply-set");
  const sets = useApplySets(readable);
  const managed = useManagedSummary();
  const [open, setOpen] = useState<"apply" | "export" | null>(null);
  useRefreshWhileApplying();
  const noWrite = canRestoreAnything(perms) ? undefined : "declarative.set.noWrite";
  const items = [...(sets.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const state = useTableState("apply-sets");
  const href = (set: ApplySet) => `/apply-sets/${encodeURIComponent(set.name)}`;
  const columns: Column<ApplySet>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (set) => set.name,
      className: "font-medium",
      cell: (set) => (
        <>
          <Link to={href(set)} className="underline-offset-4 hover:underline">
            {set.name}
          </Link>
          {set.spec.description && (
            <div className="max-w-96 truncate text-xs font-normal text-muted-foreground">
              {set.spec.description}
            </div>
          )}
        </>
      ),
    },
    {
      id: "objects",
      header: t("declarative.sets.objects"),
      cell: (set) => managed(set) || "—",
    },
    {
      id: "lastApplied",
      header: t("declarative.sets.lastApplied"),
      value: (set) => appliedAtMs(set) ?? 0,
      cell: (set) => <LastApplied set={set} />,
    },
    {
      id: "drift",
      header: t("declarative.sets.drift"),
      cell: (set) => (
        <span className="inline-flex items-center gap-2">
          <DriftChip set={set} />
          {(set.status.drift?.items ?? []).length > 0 && (
            <Link
              to={`${href(set)}#compare`}
              className="text-xs text-brand underline-offset-4 hover:underline"
            >
              {t("declarative.sets.whatDiffers")}
            </Link>
          )}
        </span>
      ),
    },
  ];
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="apply-sets-title"
        nav="/apply-sets"
        actions={
          <>
            <Button variant="outline" onClick={() => setOpen("export")}>
              <FileDown />
              {t("configMenu.yaml")}
            </Button>
            <ReasonButton
              reason={noWrite}
              reasons="apply-sets-reasons"
              onClick={() => setOpen("apply")}
            >
              <FileUp />
              {t("declarative.apply.title")}
            </ReasonButton>
          </>
        }
      />
      <ReasonList base="apply-sets-reasons" reasons={[noWrite]} />
      {!readable ? (
        <p className="text-sm text-muted-foreground">{t("nav.noAccess")}</p>
      ) : sets.data === undefined ? (
        <ListPending error={sets.error} />
      ) : items.length === 0 ? (
        <EmptyState
          title={t("declarative.sets.empty")}
          description={t("declarative.sets.emptyHint")}
          help="applySets.page"
        />
      ) : (
        <DataTable
          id="apply-sets"
          labelledBy="apply-sets-title"
          rows={items}
          columns={columns}
          rowId={(set) => set.id}
          rowName={(set) => set.name}
          rowHref={href}
          state={state}
          search={(set) => `${set.name} ${set.spec.description ?? ""}`}
          pageSize="fit"
          empty={t("declarative.sets.empty")}
        />
      )}
      {open && (
        <Suspense fallback={null}>
          {open === "apply" ? (
            <ApplyYamlDialog onClose={() => setOpen(null)} />
          ) : (
            <ExportLiveDialog onClose={() => setOpen(null)} />
          )}
        </Suspense>
      )}
    </div>
  );
}
