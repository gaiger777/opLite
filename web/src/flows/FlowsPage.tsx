import { Eye, Waypoints } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  FLOW_OBSERVE,
  isForbidden,
  isOldServer,
  useClusterFeature,
  useFlows,
  useFlowWatches,
} from "@/flows/api";
import { FirewallHeader } from "@/flows/FirewallHeader";
import { FlowGraph } from "@/flows/FlowGraph";
import { Badges, WatchBand } from "@/flows/bands";
import { FlowTable } from "@/flows/FlowTable";
import {
  buildGraph,
  type FlowGroupBy,
  flowQuery,
  type FlowsResponse,
  type GraphGroupBy,
  labelKeys,
  periodOf,
  PERIODS,
  type Scope,
  scopeOf,
  watchSummary,
  writeScope,
} from "@/flows/model";
import { ScopePicker } from "@/flows/scope";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { useNow } from "@/lib/useNow";

// 관측 빠른 카드는 처음 펼칠 때 받는다(빠른 카드 조각·공통 문구 — 만들기 개편 CX-7)
const WatchCard = lazy(() => import("@/flows/create/load").then((m) => m.loadWatchCard()));

const GROUP_BYS: FlowGroupBy[] = ["flow", "peer", "port", "vm_pair", "rule"];
const VERDICTS = ["", "deny,would_deny", "allow"] as const;

/**
 * 흐름(`/flows`, 계획 89-8 — 설계 §11, 틀 T1 목록 + 모니터): 범위(VM·폴더·네트워크·그룹)·기간, 관측 띠(켜진 관측 수·가장 먼저
 * 끝나는 것 — 관측 만들기 대화상자), 표(묶기 바꾸기·판정 거르기) 또는 2D 묶음 그림. 상태는 주소 쿼리에 둔다(`?folder=`·`?period=`·
 * `?group_by=`·`?view=graph`). 기능을 모르는 서버·권한 없음은 빈 상태가 알린다.
 */
export function FlowsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [params, setParams] = useSearchParams();
  const scope = scopeOf(params);
  const period = periodOf(params.get("period"));
  const view = params.get("view") === "graph" ? "graph" : "table";
  const rawGroupBy = params.get("group_by") as FlowGroupBy | null;
  // 그림은 VM 사이 선 묶기로 읽는다
  const groupBy: FlowGroupBy =
    view === "graph"
      ? "vm_pair"
      : rawGroupBy && GROUP_BYS.includes(rawGroupBy)
        ? rawGroupBy
        : "flow";
  const verdict = VERDICTS.find((v) => v === params.get("verdict")) ?? "";
  const feature = useClusterFeature(FLOW_OBSERVE);
  const allowed = perms.anywhere("network.flows");
  const usable = allowed && feature !== "no";
  const now = useNow(60_000);
  const { live, query } = flowQuery(
    scope,
    period,
    { groupBy, ...(verdict && { verdict }), ...(view === "graph" && { limit: 10_000 }) },
    now,
  );
  const ready = scope.kind === "all" || scope.id !== "";
  const flows = useFlows(live, query, usable && ready);
  const watches = useFlowWatches(usable);
  // 목록 위 제자리 카드(null은 아직 연 적 없음 — 접어도 값은 카드에 남는다)
  const [watching, setWatching] = useState<boolean | null>(null);
  const watchButton = useRef<HTMLButtonElement>(null);
  useCreateParam(() => setWatching(true), usable);
  const set = (change: (p: URLSearchParams) => void) =>
    setParams(
      (p) => {
        change(p);
        return p;
      },
      { replace: true },
    );
  const setScope = (next: Scope) => set((p) => writeScope(p, next));

  const old = feature === "no" || isOldServer(flows.error) || isOldServer(watches.error);
  const forbidden = !allowed || isForbidden(flows.error);
  const summary = watchSummary(watches.data ?? [], Math.floor(now / 1000));
  const noWatch = watches.isSuccess && summary.active.length === 0;

  const header = (
    <FirewallHeader
      id="flows-title"
      help="flows"
      intro={t("flows.intro")}
      actions={
        // 지켜보기가 없고 흐름도 없으면 [보기 시작] 단추는 빈 화면 가운데 하나만 둔다
        usable &&
        !(noWatch && (flows.isPending || flows.data?.rows.length === 0)) && (
          <Button ref={watchButton} variant="outline" onClick={() => setWatching(true)}>
            <Eye />
            {t("flows.watch.open")}
          </Button>
        )
      }
    />
  );
  if (old || forbidden) {
    return (
      <div className="flex flex-col gap-4">
        {header}
        <EmptyState
          icon={Waypoints}
          title={old ? t("flows.empty.oldTitle") : t("flows.empty.forbiddenTitle")}
          description={old ? t("flows.empty.old") : t("flows.empty.forbidden")}
          help="flows.page"
        />
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      {header}
      {watching !== null && (
        <Suspense fallback={null}>
          <WatchCard
            scope={scope}
            open={watching}
            onOpenChange={(o) => {
              setWatching(o);
              if (!o) {
                setTimeout(() => watchButton.current?.focus());
              }
            }}
          />
        </Suspense>
      )}
      <WatchBand summary={summary} loading={watches.isPending} onWatch={() => setWatching(true)} />
      <div className="flex flex-wrap items-center gap-2">
        <ScopePicker id="flows-scope" scope={scope} onChange={setScope} allowAll />
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={period}
          onValueChange={(v) =>
            v && set((p) => (v === "day" ? p.delete("period") : p.set("period", v)))
          }
          aria-label={t("flows.period.label")}
        >
          {PERIODS.map((p) => (
            <ToggleGroupItem key={p} value={p} className="px-3 text-xs">
              {t(`flows.period.${p}`)}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        <NativeSelect
          aria-label={t("flows.verdictFilter.label")}
          value={verdict}
          onChange={(e) =>
            set((p) => (e.target.value ? p.set("verdict", e.target.value) : p.delete("verdict")))
          }
        >
          {VERDICTS.map((v) => (
            <NativeSelectOption key={v} value={v}>
              {t(`flows.verdictFilter.${v === "" ? "all" : v === "allow" ? "allowed" : "denied"}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        {view === "table" && (
          <NativeSelect
            aria-label={t("flows.groupBy.label")}
            value={groupBy}
            onChange={(e) =>
              set((p) =>
                e.target.value === "flow"
                  ? p.delete("group_by")
                  : p.set("group_by", e.target.value),
              )
            }
          >
            {GROUP_BYS.map((g) => (
              <NativeSelectOption key={g} value={g}>
                {t(`flows.groupBy.${g}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={view}
          onValueChange={(v) =>
            v && set((p) => (v === "graph" ? p.set("view", "graph") : p.delete("view")))
          }
          aria-label={t("flows.view.label")}
          className="sm:ml-auto"
        >
          <ToggleGroupItem value="table" className="px-3 text-xs">
            {t("flows.view.table")}
          </ToggleGroupItem>
          <ToggleGroupItem value="graph" className="px-3 text-xs">
            {t("flows.view.graph")}
          </ToggleGroupItem>
        </ToggleGroup>
      </div>
      {flows.data && <Badges res={flows.data} />}
      {!ready ? (
        <p className="text-sm text-muted-foreground">{t("flows.scope.choose")}</p>
      ) : view === "graph" ? (
        <GraphView res={flows.data} pending={flows.isPending} error={flows.error} />
      ) : (
        <FlowTable
          id="flows"
          label={t("flows.tableLabel")}
          rows={flows.data?.rows ?? []}
          groupBy={groupBy}
          query={flows}
          empty={t("flows.empty.rows")}
          emptyState={
            <EmptyState
              icon={Waypoints}
              title={noWatch ? t("flows.empty.noWatchTitle") : t("flows.empty.rows")}
              description={noWatch ? t("flows.empty.noWatch") : t("flows.empty.rowsHint")}
              help="flows.page"
              action={
                noWatch && (
                  <Button ref={watchButton} onClick={() => setWatching(true)}>
                    <Eye />
                    {t("flows.watch.open")}
                  </Button>
                )
              }
            />
          }
        />
      )}
    </div>
  );
}

function GraphView({
  res,
  pending,
  error,
}: {
  res: FlowsResponse | undefined;
  pending: boolean;
  error: unknown;
}) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const folderPath = useFolderPaths();
  const [params, setParams] = useSearchParams();
  const keys = labelKeys(vms.data ?? []);
  const options: GraphGroupBy[] = [
    "folder",
    "security_group",
    ...keys.map((k) => `label:${k}` as const),
  ];
  const raw = params.get("box") as GraphGroupBy | null;
  const by: GraphGroupBy = raw && options.includes(raw) ? raw : (options[2] ?? "folder");
  const graph = res ? buildGraph(res.rows, vms.data ?? [], by, folderPath) : undefined;
  if (error) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, error)}
      </p>
    );
  }
  if (pending || !graph) {
    return <p className="text-sm text-muted-foreground">{t("common.loading")}</p>;
  }
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <NativeSelect
        aria-label={t("flows.graph.boxBy")}
        className="w-fit"
        value={by}
        onChange={(e) =>
          setParams(
            (p) => {
              p.set("box", e.target.value);
              return p;
            },
            { replace: true },
          )
        }
      >
        {options.map((o) => (
          <NativeSelectOption key={o} value={o}>
            {o.startsWith("label:")
              ? t("flows.graph.byLabel", { key: o.slice("label:".length) })
              : t(`flows.graph.by.${o}`)}
          </NativeSelectOption>
        ))}
      </NativeSelect>
      {graph.edges.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("flows.empty.rows")}</p>
      ) : (
        <FlowGraph graph={graph} />
      )}
    </div>
  );
}
