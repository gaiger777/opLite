import { ChevronDown, Download, Gauge } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { usePageViews } from "@/layout/pageViews";
import { useDrawerParam } from "@/lib/drawerParam";
import { useDebounced } from "@/lib/useDebounced";
import { stateHint } from "@/stateHints/stateHint";
import {
  exportHref,
  isUnavailable,
  type Period,
  periodOf,
  periodQuery,
  rangeFor,
  type UsageAmounts,
  type UsagePeriodHead,
  useUsageFolders,
  useUsageVms,
  useUsageVolumes,
  type VmFilter,
  vmsQuery,
  writePeriod,
} from "@/usage/api";
import type { Basis } from "@/usage/columns";
import { formatMinute } from "@/usage/format";
import { FoldersTable, VM_FILTER_KEYS, VmsTable, VolumesTable } from "@/usage/tables";
import { PeriodWindow, UsagePeriodPicker } from "@/usage/UsagePeriodPicker";
import { VmUsageDrawer } from "@/usage/VmUsageDrawer";

const TABS = ["vms", "folders", "volumes"] as const;
type Tab = (typeof TABS)[number];
/** 찾기 칸은 치는 동안 매번 묻지 않게 잠깐 기다린다 */
const SEARCH_WAIT_MS = 300;

/** 내보내기 메뉴(CSV·JSON — 지금 화면의 질의 그대로, 설계 §7.3). 세션 쿠키로 바로 받는다. */
function ExportMenu({
  kind,
  query,
  disabled,
}: {
  kind: "vms" | "folders" | "volumes";
  query: Record<string, string>;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="outline" disabled={disabled} aria-label={t("usage.export.label")}>
          <Download aria-hidden />
          {t("usage.export.button")}
          <ChevronDown aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {(["csv", "json"] as const).map((format) => (
          <DropdownMenuItem key={format} asChild>
            <a href={exportHref(kind, format, query)} download>
              {t(`usage.export.${format}`)}
            </a>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** 기간 머리의 알림: 지금 시간 포함(확정 아님)·확정, 가려진 구간 수, 계량 시작 전이 낀 기간 */
function PeriodNotes({ head }: { head: UsagePeriodHead }) {
  const { t } = useTranslation();
  const started = head.started_ms;
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
      {head.open && (
        <StatusChip tone="warning" hint={stateHint("usage.open")}>
          {t("usage.open")}
        </StatusChip>
      )}
      {head.final && (
        <StatusChip tone="success" title={t("usage.finalHint")}>
          {t("usage.final")}
        </StatusChip>
      )}
      {head.hidden_segments > 0 && (
        <p role="note" className="text-muted-foreground">
          {t("usage.hidden", { count: head.hidden_segments })}
        </p>
      )}
      {started !== undefined && started > head.from_ms && (
        <p className="text-muted-foreground">
          {t("usage.startedAt", { time: formatMinute(started) })}
        </p>
      )}
    </div>
  );
}

/**
 * 사용량(`/usage`, 계획 87-5 — 설계 §10.1~§10.3): 화면 탭 줄의 보기 VM별 · 폴더별 · 붙지 않은 볼륨. 기간(롤링·달력·사용자 지정 — 고른
 * 창은 늘 연도 포함 절대 시각과 시간대), 기준 실행 | 할당(vCPU·메모리 열), 내보내기(CSV·JSON). 탭·기간·기준·거름은 주소에 둔다.
 * 옛 서버·섞인 판(끝점 없음 — 404)이면 "모든 노드를 올리면 계량이 시작됩니다", 계량을 아직 켜지 않았으면 그 안내.
 */
/** 보기(VM별·폴더별·볼륨)를 바꿔도 남는 주소 키 */
const PERIOD_KEYS = ["period", "from", "until", "basis"];

/** 실행·할당 두 기준의 vCPU·메모리 합이 같은가(기간 내내 켜져 있던 VM만) — 0뿐이면 말하지 않는다 */
function sameBasis(a: UsageAmounts | undefined): boolean {
  return (
    !!a &&
    a.vcpu_hours_allocated > 0 &&
    a.vcpu_hours_running === a.vcpu_hours_allocated &&
    a.memory_gib_hours_running === a.memory_gib_hours_allocated
  );
}

export function UsagePage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const tab: Tab = TABS.find((id) => id === params.get("tab")) ?? "vms";
  // VM별·폴더별·붙지 않은 볼륨은 화면 탭 줄의 보기다(계획 110-7) — 기간·기준은 보기를 바꿔도 남는다
  usePageViews(
    TABS.map((id) => ({ id, label: t(`usage.tabs.${id}`) })),
    tab,
    PERIOD_KEYS,
  );
  const period = periodOf(params);
  const basis: Basis = params.get("basis") === "allocated" ? "allocated" : "running";
  const state = useTableState("usage-vms", VM_FILTER_KEYS);
  const q = useDebounced(state.q.trim(), SEARCH_WAIT_MS);
  const filter: VmFilter = {
    q,
    folder: state.get("folder"),
    deleted: state.get("deleted") === "1",
    templates: state.get("templates") === "1",
  };
  const vms = useUsageVms(period, filter, tab === "vms");
  const folders = useUsageFolders(period, tab === "folders");
  const volumes = useUsageVolumes(period, tab === "volumes");
  const active = tab === "vms" ? vms : tab === "folders" ? folders : volumes;
  const head: UsagePeriodHead | undefined = active.data;
  // 지운 VM의 사용량 서랍(`?vm=<id>`)
  const drawer = useDrawerParam("vm");
  const drawerName =
    vms.data?.rows.find((r) => r.vm === drawer.value)?.name ?? drawer.value?.slice(-8) ?? "";
  const update = (change: (p: URLSearchParams) => void) =>
    setParams(
      (p) => {
        change(p);
        return p;
      },
      { replace: true },
    );
  const setPeriod = (next: Period) => update((p) => writePeriod(p, next));
  const exportQuery =
    tab === "vms"
      ? vmsQuery(period, filter)
      : tab === "volumes"
        ? { ...periodQuery(period), attached: "false" }
        : periodQuery(period);

  const header = (
    <PageHeader
      nav="/usage"
      help="usage"
      intro={t("usage.intro")}
      actions={
        <ExportMenu
          kind={tab}
          query={exportQuery}
          disabled={!head || head.started_ms === undefined}
        />
      }
    />
  );
  if (isUnavailable(active.error)) {
    return (
      <div className="flex flex-col gap-5">
        <PageHeader nav="/usage" help="usage" intro={t("usage.intro")} />
        <EmptyState
          icon={Gauge}
          title={t("usage.empty.unavailableTitle")}
          description={t("usage.empty.unavailable")}
          help="usage.page"
        />
      </div>
    );
  }
  if (head && head.started_ms === undefined) {
    return (
      <div className="flex flex-col gap-5">
        <PageHeader nav="/usage" help="usage" intro={t("usage.intro")} />
        <EmptyState
          icon={Gauge}
          title={t("usage.empty.notStartedTitle")}
          description={t("usage.empty.notStarted")}
          help="usage.page"
        />
      </div>
    );
  }
  const query = {
    isPending: active.isPending,
    isError: active.isError,
    error: active.error,
  };
  const range = rangeFor(period);
  return (
    <div className="flex flex-col gap-5">
      {header}
      <div className="flex flex-col gap-3">
        <div className="flex flex-wrap items-end gap-x-4 gap-y-2">
          <UsagePeriodPicker key={params.get("period") ?? ""} value={period} onChange={setPeriod} />
          {head && (
            <div className="flex min-h-9 items-center">
              <PeriodWindow head={head} />
            </div>
          )}
          {tab !== "volumes" && (
            <div className="ml-auto flex flex-col gap-1">
              <span id="usage-basis" className="text-xs text-muted-foreground">
                {t("usage.basis.label")}
              </span>
              <ToggleGroup
                type="single"
                variant="outline"
                size="sm"
                spacing={0}
                value={basis}
                onValueChange={(v) =>
                  v &&
                  update((p) => {
                    if (v === "running") {
                      p.delete("basis");
                    } else {
                      p.set("basis", v);
                    }
                  })
                }
                aria-labelledby="usage-basis"
                aria-describedby="usage-basis-hint"
              >
                {(["running", "allocated"] as const).map((b) => (
                  <ToggleGroupItem key={b} value={b} className="px-3 text-xs">
                    {t(`usage.basis.${b}`)}
                  </ToggleGroupItem>
                ))}
              </ToggleGroup>
            </div>
          )}
        </div>
        {tab !== "volumes" && (
          // 기준 설명은 늘 보인다. VM별에서 두 기준이 같으면(기간 내내 켜져 있던 VM만 — 폴더별 응답에는 합이 없다) 눌러도 숫자가 그대로인 까닭을 말한다.
          <p id="usage-basis-hint" className="text-xs text-muted-foreground">
            {t("usage.basis.hint")}
            {tab === "vms" && sameBasis(vms.data?.totals) && ` ${t("usage.basis.same")}`}
          </p>
        )}
        {head && <PeriodNotes head={head} />}
        {tab === "vms" && (
          <VmsTable
            data={vms.data}
            query={query}
            basis={basis}
            state={state}
            range={range}
            onOpenDeleted={(row) => drawer.open(row.vm)}
          />
        )}
        {tab === "folders" && <FoldersTable data={folders.data} query={query} basis={basis} />}
        {tab === "volumes" && <VolumesTable data={volumes.data} query={query} />}
      </div>
      {drawer.value && (
        <VmUsageDrawer vm={drawer.value} name={drawerName} period={period} onClose={drawer.close} />
      )}
    </div>
  );
}
