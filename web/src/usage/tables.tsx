// 사용량 화면의 세 표(설계 §10.2·§10.3): VM별·폴더별(트리)·붙지 않은 볼륨. 모두 공용 `DataTable`(차분한 표 — 열 폭 고정,
// 실시간 값이 없어 떨림 없음).
import { ChevronRight } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import type { ChipFilter } from "@/components/data-table/FilterChips";
import type { TableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { StatusChip } from "@/components/StatusChip";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { folderPath, folderTree } from "@/folders/folders";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { formatBytes } from "@/lib/format";
import {
  PAGE_ROWS,
  type MetricRange,
  type UsageFolderList,
  type UsageFolderRow,
  type UsageVmList,
  type UsageVmRow,
  type UsageVolumeList,
  type UsageVolumeRow,
} from "@/usage/api";
import {
  type Basis,
  Coverage,
  hasEnergy,
  metricColumns,
  metricTotals,
  Num,
  PhoneAmounts,
} from "@/usage/columns";

type Query = { isPending: boolean; isError: boolean; error: unknown };

/** VM 모니터 › 사용량 주소(살아 있는 VM — 기간은 지표의 범위로) */
export function vmUsageHref(name: string, range: MetricRange): string {
  const params = new URLSearchParams({ tab: "monitor", view: "usage" });
  if (range !== "hour") {
    params.set("range", range);
  }
  return `/vms/${encodeURIComponent(name)}?${params.toString()}`;
}

function NameTags({ deleted, template }: { deleted: boolean; template?: boolean }) {
  const { t } = useTranslation();
  return (
    <>
      {deleted && <StatusChip tone="neutral">{t("usage.deleted")}</StatusChip>}
      {template && <StatusChip tone="info">{t("usage.template")}</StatusChip>}
    </>
  );
}

/** VM별 표의 거름 키(주소 쿼리) */
export const VM_FILTER_KEYS = ["folder", "deleted", "templates"] as const;

/**
 * VM별(설계 §10.2): 이름(지운 VM 꼬리표)·폴더(그때)·실행 시간·vCPU·시간·메모리·디스크 GiB·시간·받은/보낸 패킷·바이트·CPU 초·디스크
 * 읽기/쓰기·덮음, 아래 합계 줄. 찾기·폴더 칩·지운 것/템플릿 체크는 서버 질의다(합계가 거른 줄의 합이 되게). 줄을 누르면 살아 있는
 * VM은 VM 모니터 › 사용량, 지운 VM은 넓은 서랍(`onOpenDeleted`).
 */
export function VmsTable({
  data,
  query,
  basis,
  state,
  range,
  onOpenDeleted,
}: {
  data: UsageVmList | undefined;
  query: Query;
  basis: Basis;
  state: TableState;
  range: MetricRange;
  onOpenDeleted?(row: UsageVmRow): void;
}) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const folders = useList("folder");
  const live = useMemo(
    () => new Map((vms.data ?? []).map((vm) => [vm.id, vm.name] as const)),
    [vms.data],
  );
  const folderFilter: ChipFilter = useMemo(() => {
    const tree = folderTree(folders.data, "vm");
    return {
      id: "folder",
      label: t("usage.filter.folder"),
      options: tree.folders
        .map((f) => ({ value: f.id, label: folderPath(tree, f.id) }))
        .sort((a, b) => a.label.localeCompare(b.label)),
    };
  }, [folders.data, t]);
  const rows = data?.rows ?? [];
  // VM 전력 몫 열(계획 93-7): 장부에 전력 칸이 있을 때만
  const energy = hasEnergy(rows, data?.totals);
  const filtering =
    state.q !== "" ||
    state.get("folder") !== "" ||
    state.get("deleted") !== "" ||
    state.get("templates") !== "";
  const name = (row: UsageVmRow) => {
    const current = live.get(row.vm);
    return (
      <span className="inline-flex min-w-0 items-center gap-1.5">
        {current !== undefined ? (
          <Link
            to={vmUsageHref(current, range)}
            className="truncate font-medium underline-offset-4 hover:underline"
          >
            {row.name}
          </Link>
        ) : onOpenDeleted ? (
          <button
            type="button"
            onClick={() => onOpenDeleted(row)}
            className="truncate rounded-sm text-left font-medium underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          >
            {row.name}
          </button>
        ) : (
          <span className="truncate font-medium">{row.name}</span>
        )}
        <NameTags deleted={row.deleted} template={row.template} />
      </span>
    );
  };
  const columns: Column<UsageVmRow>[] = [
    { id: "name", header: t("usage.col.name"), value: (r) => r.name, cell: name },
    {
      id: "folder",
      header: t("usage.col.folder"),
      priority: 3.25,
      value: (r) => r.folder_path,
      cell: (r) => <span className="truncate">{r.folder_path}</span>,
    },
    ...metricColumns<UsageVmRow>(t, basis, (r) => r, energy),
    {
      id: "coverage",
      header: t("usage.col.coverage"),
      numeric: true,
      value: (r) => r.coverage,
      cell: (r) => <Coverage row={r} name={r.name} />,
    },
  ];
  const checkbox = (key: "deleted" | "templates") => (
    <div className="flex items-center gap-2">
      <Checkbox
        id={`usage-${key}`}
        checked={state.get(key) === "1"}
        onCheckedChange={(v) => state.set(key, v === true ? "1" : "")}
      />
      <Label htmlFor={`usage-${key}`} className="whitespace-nowrap">
        {t(`usage.filter.${key}`)}
      </Label>
    </div>
  );
  const totals = data?.totals;
  return (
    <div className="flex flex-col gap-2">
      <DataTable
        id="usage-vms"
        label={t("usage.tabs.vms")}
        rows={rows}
        columns={columns}
        rowId={(r) => r.vm}
        rowName={(r) => r.name}
        query={query}
        state={state}
        search={(r) => r.name}
        searchLabel={t("usage.filter.search")}
        filters={[{ ...folderFilter, test: () => true }]}
        chips
        toolbar={
          <>
            {checkbox("deleted")}
            {checkbox("templates")}
          </>
        }
        defaultSort={{ id: "name", desc: false }}
        // 빈 표도 거르기 줄을 둔다 — 기간 안의 VM이 모두 지워졌으면 "지운 VM 포함"을 켜야 보인다(87-7 e2e).
        empty={t(filtering ? "usage.empty.noMatch" : "usage.empty.vms")}
        phoneCard={(r) => <PhoneAmounts amounts={r} basis={basis} />}
        footer={
          totals && rows.length > 0
            ? {
                label: t("usage.totalsOf", { count: data.total_rows }),
                cells: {
                  ...metricTotals(totals, basis, energy),
                  coverage: <Coverage row={totals} name={t("usage.totals")} />,
                },
                phone: (
                  <section
                    aria-label={t("usage.totals")}
                    className="flex flex-col gap-2 rounded-lg border bg-surface-1 p-3"
                  >
                    <p className="font-medium">{t("usage.totalsOf", { count: data.total_rows })}</p>
                    <PhoneAmounts amounts={totals} basis={basis} />
                  </section>
                ),
              }
            : undefined
        }
      />
      {data && data.total_rows > data.rows.length && (
        <p className="text-xs text-muted-foreground">
          {t("usage.more", {
            shown: Math.min(PAGE_ROWS, data.rows.length),
            total: data.total_rows,
          })}
        </p>
      )}
    </div>
  );
}

/** 폴더 경로의 깊이(`/` = 0, `/prod` = 1) */
function depthOf(path: string): number {
  return path === "/" ? 0 : path.split("/").length - 1;
}

/** 경로의 부모 경로(`/prod/web` → `/prod`, `/prod` → `/`) */
function parentOf(path: string): string | null {
  if (path === "/") {
    return null;
  }
  const at = path.lastIndexOf("/");
  return at <= 0 ? "/" : path.slice(0, at);
}

/** 접은 경로 아래의 줄은 뺀다(트리 차례 그대로) */
export function visibleTree(
  rows: readonly UsageFolderRow[],
  collapsed: ReadonlySet<string>,
): UsageFolderRow[] {
  return rows.filter((row) => {
    for (let p = parentOf(row.path); p !== null; p = parentOf(p)) {
      if (collapsed.has(p)) {
        return false;
      }
    }
    return true;
  });
}

/**
 * 폴더별(설계 §10.3): 트리 표(펼침 — 줄마다 그 아래 폴더 포함 합), 열은 VM별과 같다. 지운 폴더는 그때 경로와 꼬리표(그 몫은
 * 루트에만 든다). 줄 차례는 경로(트리) — 정렬하지 않는다.
 */
export function FoldersTable({
  data,
  query,
  basis,
}: {
  data: UsageFolderList | undefined;
  query: Query;
  basis: Basis;
}) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const rows = useMemo(
    () => [...(data?.rows ?? [])].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)),
    [data],
  );
  const parents = useMemo(
    () => new Set(rows.map((r) => parentOf(r.path)).filter((p): p is string => p !== null)),
    [rows],
  );
  const shown = useMemo(() => visibleTree(rows, collapsed), [rows, collapsed]);
  const label = (row: UsageFolderRow) =>
    row.path === "/" && !row.folder ? t("usage.root") : (row.path.split("/").pop() ?? row.path);
  const toggle = (path: string) => {
    const next = new Set(collapsed);
    if (!next.delete(path)) {
      next.add(path);
    }
    setCollapsed(next);
  };
  const columns: Column<UsageFolderRow>[] = [
    {
      id: "name",
      header: t("usage.col.folder"),
      cell: (row) => {
        const open = !collapsed.has(row.path);
        const name = label(row);
        return (
          <span
            className="flex min-w-0 items-center gap-1"
            style={{ paddingLeft: `${depthOf(row.path) * 16}px` }}
            title={row.path}
          >
            {parents.has(row.path) && !row.deleted ? (
              <button
                type="button"
                aria-expanded={open}
                aria-label={t(open ? "usage.collapse" : "usage.expand", { name })}
                onClick={() => toggle(row.path)}
                className="inline-flex size-6 shrink-0 items-center justify-center rounded-sm outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"
              >
                <ChevronRight
                  aria-hidden
                  className={
                    open ? "size-4 rotate-90 transition-transform" : "size-4 transition-transform"
                  }
                />
              </button>
            ) : (
              <span aria-hidden className="inline-block size-6 shrink-0" />
            )}
            <span className="truncate font-medium">{name}</span>
            {row.deleted && <StatusChip tone="neutral">{t("usage.deletedFolder")}</StatusChip>}
          </span>
        );
      },
    },
    {
      id: "vms",
      header: t("usage.col.vms"),
      numeric: true,
      priority: 2,
      cell: (row) => row.vms.toLocaleString(),
    },
    ...metricColumns<UsageFolderRow>(t, basis, (r) => r, hasEnergy(rows)),
    {
      id: "coverage",
      header: t("usage.col.coverage"),
      numeric: true,
      cell: (row) => <Coverage row={row} name={label(row)} />,
    },
  ];
  return (
    <div className="flex flex-col gap-2">
      <p className="text-sm text-muted-foreground">{t("usage.foldersHelp")}</p>
      <DataTable
        id="usage-folders"
        label={t("usage.tabs.folders")}
        rows={shown}
        columns={columns}
        rowId={(r) => r.folder ?? `path:${r.path}`}
        rowName={label}
        query={query}
        empty={t("usage.empty.folders")}
        emptyState={<EmptyState title={t("usage.empty.folders")} />}
        phoneCard={(r) => <PhoneAmounts amounts={r} basis={basis} />}
      />
    </div>
  );
}

/** 128비트 정수 글(`byte_ms`)의 합 → GiB·시간(소수 셋째 자리 — 반올림은 합에서 한 번, 설계 §5.7) */
export function gibHoursOf(byteMs: readonly string[]): number {
  const sum = byteMs.reduce((acc, v) => acc + BigInt(v || "0"), 0n);
  const unit = 1024n ** 3n * 3_600_000n;
  // 소수 셋째 자리까지 반 올림
  const milli = (sum * 1000n + unit / 2n) / unit;
  return Number(milli) / 1000;
}

/** 붙지 않은 볼륨(설계 §10.3): 이름·풀·풀 폴더(그때)·크기·GiB·시간·붙지 않은 시간 */
export function VolumesTable({ data, query }: { data: UsageVolumeList | undefined; query: Query }) {
  const { t } = useTranslation();
  const folderName = useFolderPaths();
  const rows = data?.rows ?? [];
  const columns: Column<UsageVolumeRow>[] = [
    {
      id: "name",
      header: t("usage.col.name"),
      value: (r) => r.name,
      cell: (r) => (
        <span className="inline-flex min-w-0 items-center gap-1.5">
          <span className="truncate font-medium">{r.name}</span>
          <NameTags deleted={r.deleted} />
        </span>
      ),
    },
    {
      id: "pool",
      header: t("usage.col.pool"),
      value: (r) => r.pool.name,
      cell: (r) => r.pool.name,
    },
    {
      id: "poolFolder",
      header: t("usage.col.poolFolder"),
      priority: 2,
      value: (r) => (r.folder ? folderName(r.folder) : "/"),
      cell: (r) => (r.folder ? folderName(r.folder) : "/"),
    },
    {
      id: "size",
      header: t("usage.col.size"),
      numeric: true,
      value: (r) => r.size_bytes,
      cell: (r) => formatBytes(r.size_bytes),
    },
    {
      id: "gibHours",
      header: t("usage.col.gibHours"),
      numeric: true,
      value: (r) => r.gib_hours,
      cell: (r) => <Num value={r.gib_hours} kind="amount" />,
    },
    {
      id: "hours",
      header: t("usage.col.hours"),
      numeric: true,
      priority: 2,
      value: (r) => r.ms,
      cell: (r) => <Num value={Math.round(r.ms / 3_600) / 1000} kind="amount" />,
    },
  ];
  return (
    <DataTable
      id="usage-volumes"
      label={t("usage.tabs.volumes")}
      rows={rows}
      columns={columns}
      rowId={(r) => r.volume}
      rowName={(r) => r.name}
      query={query}
      empty={t("usage.empty.volumes")}
      emptyState={<EmptyState title={t("usage.empty.volumes")} />}
      footer={
        rows.length > 0
          ? {
              label: t("usage.totals"),
              cells: {
                gibHours: <Num value={gibHoursOf(rows.map((r) => r.byte_ms))} kind="amount" />,
              },
            }
          : undefined
      }
    />
  );
}
