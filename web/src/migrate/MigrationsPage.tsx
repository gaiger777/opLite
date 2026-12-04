import { ArrowLeftRight, Plug, Plus } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import type { Vm, VmImport } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { RowActions } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { sourceText } from "@/imports/imports";
import { ImportedVm, ImportError, ImportPhaseBadge } from "@/imports/parts";
import { useCreateParam } from "@/lib/createParam";
import { uuidTime } from "@/lib/format";
import { type RecoveryPlan, usePlanRuns, usePlans } from "@/dr/api";
import { MIGRATED_FROM_LABEL, type SourceId, sourceOf } from "@/migrate/sources";
import { type Migration, useMigrations, useSources } from "@/vmware/api";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";
import { CountsText, MigrationPhaseChip } from "@/vmware/phase";

/**
 * 목록 거르기(`?source=`): 모두 · VMware 이전 · OVA·ESXi 가져오기 · 디스크 이미지 · 다른 Orbivisor. 옛 주소
 * `/vmware-migrations`·`/imports`가 이것으로 온다.
 */
const FILTERS = ["all", "vmware", "import", "disk", "orbivisor"] as const;
type Filter = (typeof FILTERS)[number];

/** 합친 목록의 한 줄. 디스크 이미지·다른 클러스터는 마법사가 레이블(`MIGRATED_FROM_LABEL`)을 붙인 VM·복구 계획이다. */
type Row =
  | { kind: "vmware"; id: string; name: string; migration: Migration }
  | { kind: "import"; id: string; name: string; imp: VmImport }
  | { kind: "disk"; id: string; name: string; vm: Vm }
  | { kind: "orbivisor"; id: string; name: string; plan: RecoveryPlan };

function SourceCell({ id, label, detail }: { id: SourceId; label: string; detail?: string }) {
  const Icon = sourceOf(id)!.icon;
  return (
    <span className="flex items-start gap-2">
      <Icon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
      <span className="flex min-w-0 flex-col">
        <span>{label}</span>
        {detail && (
          <span className="max-w-xs truncate text-xs text-muted-foreground">{detail}</span>
        )}
      </span>
    </span>
  );
}

/**
 * 다른 클러스터 계획 줄의 상태: 실제 실행(계획된 이전·장애 조치 — 시험은 빼고 가장 최근 것)으로. 실행이 없으면 "계획됨".
 */
function PlanMoveState({ plan }: { plan: RecoveryPlan }) {
  const { t } = useTranslation();
  const runs = usePlanRuns(plan.name);
  const last = (runs.data ?? [])
    .filter((r) => r.spec.kind !== "test" && r.spec.kind !== "cleanup")
    .map((r) => r.status.state)[0];
  if (plan.status.run && (!last || last === "running")) {
    return (
      <StatusChip tone="info" busy>
        {t("migrations.list.remote.running")}
      </StatusChip>
    );
  }
  if (!last) {
    return <StatusChip tone="neutral">{t("migrations.list.remote.planned")}</StatusChip>;
  }
  const tone = {
    running: "info",
    succeeded: "success",
    partial: "warning",
    failed: "danger",
    cancelled: "neutral",
  } as const;
  return (
    <StatusChip tone={tone[last]} busy={last === "running"}>
      {t(`migrations.list.remote.${last}`)}
    </StatusChip>
  );
}

/**
 * 이전 › 이전·가져오기(계획 80 §5): 모든 원본의 이전·가져오기를 한 목록으로(VMware 이전 계획 + OVA·ESXi 가져오기 + 마법사가
 * 만든 디스크 이미지 VM·다른 클러스터 복구 계획 — 서버의 목록들을 웹이 합친다). 줄을 열면 그 원본의 상세 화면이고, 새 이전은 원본을 고르는 마법사(`/migrations/-new`)다. 늦게 읽는
 * 조각이다.
 */
export function MigrationsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const filter: Filter = FILTERS.find((f) => f === params.get("source")) ?? "all";
  const readsVmware = perms.reads("vmware-migration");
  const migrations = useMigrations(readsVmware);
  const sources = useSources(perms.reads("vmware-source"));
  const imports = useList("vm-import");
  const vms = useList("vm");
  const plans = usePlans(perms.reads("recovery-plan"));
  const write = perms.has("vm.create");
  const state = useTableState("migrations", ["source"]);
  useCreateParam(() => void navigate("/migrations/-new"), write);
  const sourceName = (id: string) => sources.data?.find((s) => s.id === id)?.name;

  const loading = imports.data === undefined || (readsVmware && migrations.data === undefined);
  const shows = (f: Filter) => filter === "all" || filter === f;
  const all: Row[] = [
    ...(migrations.data ?? []).map((m) => ({
      kind: "vmware" as const,
      id: m.id,
      name: m.name,
      migration: m,
    })),
    ...(imports.data ?? []).map((imp) => ({
      kind: "import" as const,
      id: imp.id,
      name: imp.name,
      imp,
    })),
    ...(vms.data ?? [])
      .filter((vm) => vm.labels?.[MIGRATED_FROM_LABEL] === "disk_image")
      .map((vm) => ({ kind: "disk" as const, id: vm.id, name: vm.name, vm })),
    ...(plans.data ?? [])
      .filter((plan) => plan.labels?.[MIGRATED_FROM_LABEL] === "orbivisor")
      .map((plan) => ({ kind: "orbivisor" as const, id: plan.id, name: plan.name, plan })),
  ];
  const rows = all.filter((row) => shows(row.kind)).sort((a, b) => b.id.localeCompare(a.id));
  const total = all.length;

  const href = (row: Row) =>
    row.kind === "disk"
      ? `/vms/${encodeURIComponent(row.name)}`
      : row.kind === "orbivisor"
        ? `/dr-plans/${encodeURIComponent(row.name)}`
        : row.kind === "vmware"
          ? `/vmware-migrations/${encodeURIComponent(row.name)}`
          : `/imports/${encodeURIComponent(row.name)}`;
  const columns: Column<Row>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (row) => row.name,
      className: "font-medium",
      cell: (row) => (
        <Link to={href(row)} className="underline-offset-4 hover:underline">
          {row.name}
        </Link>
      ),
    },
    {
      id: "source",
      header: t("migrations.list.source"),
      cell: (row) =>
        row.kind === "disk" ? (
          <SourceCell
            id="disk"
            label={t("migrations.source.disk.name")}
            detail={row.vm.spec.disks?.[0]?.volume}
          />
        ) : row.kind === "orbivisor" ? (
          <SourceCell
            id="orbivisor"
            label={t("migrations.source.orbivisor.name")}
            detail={row.plan.spec.source}
          />
        ) : row.kind === "vmware" ? (
          <SourceCell
            id="vmware"
            label={t("migrations.source.vmware.name")}
            detail={`${sourceName(row.migration.spec.source) ?? "—"} · ${t(`vmware.mode.${row.migration.spec.mode}`)}`}
          />
        ) : (
          <SourceCell
            id={"ova" in row.imp.spec.source ? "ova" : "esxi"}
            label={t(`migrations.source.${"ova" in row.imp.spec.source ? "ova" : "esxi"}.name`)}
            detail={sourceText(row.imp)}
          />
        ),
    },
    {
      id: "vms",
      header: t("migrations.list.vms"),
      priority: 2,
      cell: (row) =>
        row.kind === "disk" ? (
          <span className="tabular-nums">1</span>
        ) : row.kind === "orbivisor" ? (
          <span className="tabular-nums">
            {row.plan.spec.groups.reduce((n, g) => n + g.vms.length, 0)}
          </span>
        ) : row.kind === "vmware" ? (
          <span className="flex flex-col">
            <span className="tabular-nums">
              {Object.values(row.migration.status.counts ?? {}).reduce((a, b) => a + b, 0)}
            </span>
            <CountsText migration={row.migration} />
          </span>
        ) : (
          <span className="flex flex-col">
            <span>{row.imp.status.source_vm?.name ?? "—"}</span>
            <span className="text-xs text-muted-foreground">
              <ImportedVm imp={row.imp} />
            </span>
          </span>
        ),
    },
    {
      id: "state",
      header: t("common.state"),
      cell: (row) =>
        row.kind === "disk" ? (
          <VmPhaseBadge vm={row.vm} />
        ) : row.kind === "orbivisor" ? (
          <PlanMoveState plan={row.plan} />
        ) : row.kind === "vmware" ? (
          <MigrationPhaseChip phase={row.migration.status.phase} />
        ) : (
          <>
            <ImportPhaseBadge phase={row.imp.status.phase} />
            <ImportError imp={row.imp} />
          </>
        ),
    },
    {
      id: "created",
      header: t("migrations.list.created"),
      priority: 2,
      value: (row) => uuidTime(row.id).getTime(),
      cell: (row) => <Stamp time={uuidTime(row.id)} />,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (row) => (
        <RowActions
          name={row.name}
          primary={{ id: "open", label: t("table.open"), onSelect: () => void navigate(href(row)) }}
        />
      ),
    },
  ];

  const newButton = write && (
    <Button asChild>
      <Link to="/migrations/-new">
        <Plus />
        {t("migrations.list.new")}
      </Link>
    </Button>
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="migrations-title"
        nav="/migrations"
        intro={total > 0 ? t("migrations.list.intro") : undefined}
        actions={
          total > 0 && (
            <div className="flex flex-wrap gap-2">
              {perms.reads("vmware-source") && (
                <Button variant="outline" asChild>
                  <Link to="/migrations/sources">
                    <Plug />
                    {t("nav.migrationSources")}
                  </Link>
                </Button>
              )}
              {newButton}
            </div>
          )
        }
      />
      {loading ? (
        <ListPending error={imports.error ?? migrations.error} />
      ) : total === 0 ? (
        <EmptyState
          icon={ArrowLeftRight}
          title={t("migrations.list.empty")}
          description={t("migrations.list.emptyHint")}
          action={newButton}
        />
      ) : (
        <>
          <div
            role="group"
            aria-label={t("migrations.list.filter")}
            className="flex flex-wrap gap-2"
          >
            {FILTERS.map((f) => (
              <Button
                key={f}
                variant={filter === f ? "secondary" : "outline"}
                size="sm"
                aria-pressed={filter === f}
                onClick={() =>
                  setParams(
                    (p) => {
                      if (f === "all") {
                        p.delete("source");
                      } else {
                        p.set("source", f);
                      }
                      return p;
                    },
                    { replace: true },
                  )
                }
              >
                {t(`migrations.list.filters.${f}`)}
              </Button>
            ))}
          </div>
          <DataTable
            id="migrations"
            labelledBy="migrations-title"
            rows={rows}
            columns={columns}
            rowId={(row) => row.id}
            rowName={(row) => row.name}
            state={state}
            search={(row) => row.name}
            pageSize="fit"
            fit={{ rowHeight: 52 }}
            empty={t("migrations.list.noneHere")}
          />
        </>
      )}
    </div>
  );
}
