import { Plus } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { LogFilters } from "@/components/data-table/LogFilters";
import type { TableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { folderPath, folderTree } from "@/folders/folders";
import { readPref, writePref } from "@/lib/prefs";
import { isProvider } from "@/routing/routing";
import { NetworkSheet } from "@/sdn/NetworkSheet";
import {
  filterGraph,
  parseSelection,
  type PowerGroup,
  problemsOf,
  relatedTo,
  type SelKind,
} from "@/topology/model";
import { NodeView } from "@/topology/NodeView";
import { PathView } from "@/topology/PathView";
import { SelectionPanel } from "@/topology/SelectionPanel";
import { useTopology } from "@/topology/topology";

const POWER_GROUPS: PowerGroup[] = ["running", "stopped", "failed", "busy"];

type Mode = "path" | "nodes";

/**
 * 네트워크 › 구성도(2026-12-29 새 화면): 통신 경로(외부 → 라우터 → 네트워크 → VM)와 노드 배치. 항목을 고르면 이어진 것을 강조하고
 * (나머지는 그대로), 그림 아래에 경로를 단계로 보인다. 고른 것은 주소(`?focus=router:<id>`)에 있어 뒤로 가기로 풀린다. 찾기·거르기는 두
 * 보기에 같이 걸린다.
 */
export function TopologyPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const perms = usePermissions();
  const folders = useList("folder");
  const networks = useList("network");
  const [folder, setFolder] = useState<string>("");
  const [mode, setMode] = useState<Mode>(() =>
    readPref("topology.mode") === "nodes" ? "nodes" : "path",
  );
  const [query, setQuery] = useState("");
  const [network, setNetwork] = useState("");
  const [node, setNode] = useState("");
  const [power, setPower] = useState<PowerGroup | "">("");
  const topology = useTopology(folder || null);
  // 노드 장애의 영향은 고른 폴더 밖의 대상까지 센다
  const whole = useTopology(null).data;
  const [sheet, setSheet] = useState<string | null>(null);
  const all = topology.data;
  const [params, setParams] = useSearchParams();
  const focusParam = params.get("focus");
  const selection = useMemo(() => parseSelection(focusParam), [focusParam]);
  const graph = useMemo(
    () =>
      all &&
      filterGraph(all, {
        query,
        network: network || undefined,
        node: node || undefined,
        power: power || undefined,
      }),
    [all, query, network, node, power],
  );
  const related = useMemo(
    () => (graph && selection ? relatedTo(graph, selection) : null),
    [graph, selection],
  );
  const problems = useMemo(() => (all ? problemsOf(all) : []), [all]);
  /** 고르기(같은 것을 다시 누르면 푼다) */
  const select = (kind: SelKind, id: string) =>
    setParams((was) => {
      const next = new URLSearchParams(was);
      const value = `${kind}:${id}`;
      if (was.get("focus") === value) next.delete("focus");
      else next.set("focus", value);
      return next;
    });
  const clear = () =>
    setParams((was) => {
      const next = new URLSearchParams(was);
      next.delete("focus");
      return next;
    });
  const nodes = useMemo(
    () =>
      [...new Set((all?.vms ?? []).flatMap((v) => (v.node ? [v.node] : [])))].sort((a, b) =>
        a.localeCompare(b),
      ),
    [all],
  );
  const tree = folderTree(folders.data, "network");
  const hidden = all ? Object.values(all.hidden).reduce((sum, n) => sum + n, 0) : 0;

  const openSelected = () => {
    if (!all || !selection) return;
    const { kind, id } = selection;
    switch (kind) {
      case "network":
      case "external": {
        // 단순 네트워크는 서랍이 없어 목록으로
        const net = all.networks.find((x) => x.id === id);
        const known = networks.data?.some((x) => x.id === id);
        if (known && (net?.kind === "sdn" || net?.kind === "provider")) setSheet(id);
        else void navigate("/networks");
        return;
      }
      case "router":
        void navigate(`/routers?open=${encodeURIComponent(id)}`);
        return;
      case "lb":
        void navigate(`/load-balancers?open=${encodeURIComponent(id)}`);
        return;
      case "vm":
        void navigate(`/vms/${encodeURIComponent(all.vms.find((v) => v.id === id)?.name ?? id)}`);
    }
  };

  // 거르기 막대(`LogFilters`)가 읽고 쓰는 상태: 이 화면의 값들을 그대로 잇는다(주소에는 두지 않는다 — 지금처럼)
  const filterValues: Record<string, string> = { network, node, power, folder };
  const filterSetters: Record<string, (value: string) => void> = {
    q: setQuery,
    network: setNetwork,
    node: setNode,
    power: (value) => setPower(value as PowerGroup | ""),
    folder: setFolder,
  };
  const filterState: TableState = {
    q: query,
    sort: null,
    get: (key) => filterValues[key] ?? "",
    set: (key, value) => filterSetters[key]?.(value),
    setSort: () => {},
    query: "",
    apply: () => {},
  };

  const opened = sheet ? networks.data?.find((n) => n.id === sheet) : undefined;

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="topology-title"
        nav="/networks/topology"
        help="topology"
        intro={t("help.topology.intro")}
        actions={
          perms.anywhere("network.config") && (
            <Button asChild>
              <Link to="/networks?create=1">
                <Plus />
                {t("topology.empty.create")}
              </Link>
            </Button>
          )
        }
      />
      {/*
        거르기 줄(계획 85 — 한 줄·이름은 칸 안): 목록 화면의 거르기 막대와 같은 부품(`LogFilters`). 찾기 칸은 자리 글이
        이름을 대신하고(읽어 주기 이름은 그대로), 거름은 이름이 든 칩("네트워크" → "네트워크: lan" + ×), 그 뒤에 보기 전환과
        감추기 체크. 칸 위의 이름표는 없다 — 모든 칸이 같은 높이·같은 밑선에 놓인다.
      */}
      <LogFilters
        label={t("topology.filters")}
        state={filterState}
        searchLabel={t("topology.search")}
        searchPlaceholder={t("topology.searchPlaceholder")}
        filters={[
          {
            id: "network",
            label: t("topology.networkFilter"),
            options: [...(all?.networks ?? [])]
              .sort((x, y) => x.name.localeCompare(y.name))
              .map((n) => ({ value: n.id, label: n.name })),
          },
          ...(nodes.length > 0
            ? [
                {
                  id: "node",
                  label: t("topology.nodeFilter"),
                  options: nodes.map((n) => ({ value: n, label: n })),
                },
              ]
            : []),
          {
            id: "power",
            label: t("topology.stateFilter"),
            options: POWER_GROUPS.map((g) => ({ value: g, label: t(`topology.state.${g}`) })),
          },
          ...(tree.folders.length > 0
            ? [
                {
                  id: "folder",
                  label: t("topology.folder"),
                  options: tree.folders
                    .map((f) => ({ value: f.id, label: folderPath(tree, f.id) }))
                    .sort((x, y) => x.label.localeCompare(y.label)),
                },
              ]
            : []),
        ]}
      >
        <ToggleGroup
          type="single"
          variant="outline"
          spacing={0}
          value={mode}
          aria-label={t("topology.mode")}
          onValueChange={(value) => {
            if (value === "path" || value === "nodes") {
              setMode(value);
              writePref("topology.mode", value);
            }
          }}
        >
          <ToggleGroupItem value="path">{t("topology.path.title")}</ToggleGroupItem>
          <ToggleGroupItem value="nodes">{t("topology.nodes.title")}</ToggleGroupItem>
        </ToggleGroup>
      </LogFilters>
      {all && all.networks.length > 0 && (
        <p className="flex flex-wrap items-center gap-x-1.5 text-sm text-muted-foreground">
          {[
            t("topology.v.nets", { count: all.networks.length }),
            t("topology.v.routers", { count: all.routers.length }),
            t("topology.v.lbs", { count: all.load_balancers.length }),
            t("topology.v.vms", { count: all.vms.length }),
          ].join(" · ")}
          {problems.slice(0, 3).map((p) => (
            <button
              key={p.id}
              type="button"
              onClick={() => select(p.kind, p.id)}
              className="rounded-md bg-danger-soft px-2 py-0.5 text-xs font-medium text-danger-fg outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("topology.path.check", { name: p.name })}
            </button>
          ))}
          {problems.length > 3 && (
            <span className="text-xs text-danger-fg">
              {t("topology.nodes.rest", { count: problems.length - 3 })}
            </span>
          )}
        </p>
      )}
      {all && selection && !relatedTo(all, selection) && (
        <p role="status" className="rounded-md border px-3 py-2 text-sm text-muted-foreground">
          {t("topology.focus.missing")}
        </p>
      )}
      {!all || !graph ? (
        <ListPending error={topology.error} />
      ) : all.networks.length === 0 ? (
        <EmptyState
          diagram="sdn"
          help="topology.page"
          title={t("topology.empty.title")}
          description={t("topology.empty.description")}
        />
      ) : graph.networks.length === 0 ? (
        <p
          role="status"
          className="rounded-md border px-3 py-6 text-center text-sm text-muted-foreground"
        >
          {t("topology.noMatch")}
        </p>
      ) : (
        <div className="flex flex-col gap-4">
          <div className="min-w-0">
            {mode === "path" ? (
              <PathView
                graph={graph}
                selection={related ? selection : null}
                related={related}
                onSelect={select}
              />
            ) : (
              <NodeView
                graph={graph}
                all={whole ?? all}
                nodes={nodes}
                selection={related ? selection : null}
                related={related}
                onSelect={select}
              />
            )}
          </div>
          {related && selection && (
            <SelectionPanel
              graph={graph}
              selection={selection}
              related={related}
              onSelect={select}
              onOpen={openSelected}
              onClose={clear}
            />
          )}
        </div>
      )}
      {hidden > 0 && (
        <p className="text-sm text-muted-foreground">{t("topology.hidden", { count: hidden })}</p>
      )}
      {topology.nicless > 0 && (
        <p className="text-sm text-muted-foreground">
          {t("topology.nicless", { count: topology.nicless })}
        </p>
      )}
      {opened && (
        <NetworkSheet
          network={opened}
          writes={
            perms.has("network.config", objectTarget("network", opened)) &&
            (!isProvider(opened) || perms.has("cluster.admin"))
          }
          onClose={() => setSheet(null)}
        />
      )}
    </div>
  );
}
