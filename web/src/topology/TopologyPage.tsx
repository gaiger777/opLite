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
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { folderPath, folderTree } from "@/folders/folders";
import { readPref, writePref } from "@/lib/prefs";
import { isProvider } from "@/routing/routing";
import { NetworkSheet } from "@/sdn/NetworkSheet";
import { TONE_COLOR } from "@/topology/shapes";
import { type OpenTarget, TopologyList } from "@/topology/TopologyList";
import { type Topology, useTopology } from "@/topology/topology";
import {
  filterGraph,
  focusGraph,
  focusOf,
  type FocusTarget,
  parseFocus,
  type PowerGroup,
  type VItem,
} from "@/topology/vertical";
import { VerticalScene } from "@/topology/VerticalScene";

/** 이만큼 넘으면 폴더로 거르기를 권한다(§12.1 크기) */
const BIG_NETWORKS = 200;
const BIG_VMS = 2000;
const POWER_GROUPS: PowerGroup[] = ["running", "stopped", "failed", "busy"];

type Mode = "picture" | "list";

/**
 * 네트워크 › 토폴로지(설계 2026-11-30): 위에서 아래로 바깥 연결 → 라우터 → 네트워크 버스 → VM 카드의 세로 층 그림(SVG —
 * 그래프 라이브러리 없음), 또는 트리 목록. 찾기·거르기는 두 보기에 같이 걸린다. 늦게 읽는 조각이라 첫 화면 묶음에 그림
 * 코드가 없다.
 */
export function TopologyPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const perms = usePermissions();
  const folders = useList("folder");
  const networks = useList("network");
  const [folder, setFolder] = useState<string>("");
  const [mode, setMode] = useState<Mode>(() =>
    readPref("topology.mode") === "list" ? "list" : "picture",
  );
  const [hideSimple, setHideSimple] = useState(false);
  const [hideVms, setHideVms] = useState(false);
  const [query, setQuery] = useState("");
  const [network, setNetwork] = useState("");
  const [node, setNode] = useState("");
  const [power, setPower] = useState<PowerGroup | "">("");
  const topology = useTopology(folder || null);
  const [sheet, setSheet] = useState<string | null>(null);
  const all = topology.data;
  // 초점 보기(계획 132): `?focus=router:<id>` — 주소로 바로 열고, 뒤로 가기가 전체로 돌아간다
  const [params, setParams] = useSearchParams();
  const focusParam = params.get("focus");
  const target = useMemo(() => parseFocus(focusParam), [focusParam]);
  // 초점 보기를 오가면 옮길 원소 — 주소가 바뀐 뒤의 그림에서만 쓴다(주소는 늦게 바뀐다)
  const [landing, setLanding] = useState<{ id: string; focus: string | null } | null>(null);
  const focused = useMemo(() => (all && target ? focusGraph(all, target) : null), [all, target]);
  const graph = useMemo(
    () =>
      all &&
      filterGraph(focused ?? all, {
        query,
        network: network || undefined,
        node: node || undefined,
        power: power || undefined,
      }),
    [all, focused, query, network, node, power],
  );
  const center = (item: VItem) => {
    const to = focusOf(item);
    if (!to) {
      return;
    }
    setParams((was) => {
      const next = new URLSearchParams(was);
      next.set("focus", `${to.kind}:${to.id}`);
      return next;
    });
    setLanding({ id: to.id, focus: `${to.kind}:${to.id}` });
  };
  const back = () => {
    if (!target) {
      return;
    }
    setParams((was) => {
      const next = new URLSearchParams(was);
      next.delete("focus");
      return next;
    });
    setLanding({ id: target.id, focus: null });
  };
  const nodes = useMemo(
    () =>
      [...new Set((all?.vms ?? []).flatMap((v) => (v.node ? [v.node] : [])))].sort((a, b) =>
        a.localeCompare(b),
      ),
    [all],
  );
  const tree = folderTree(folders.data, "network");
  const big = all && (all.networks.length > BIG_NETWORKS || all.vms.length > BIG_VMS);
  const hidden = all ? Object.values(all.hidden).reduce((sum, n) => sum + n, 0) : 0;

  const open = (target: OpenTarget) => {
    switch (target.kind) {
      case "network":
        setSheet(target.id);
        return;
      case "simple":
      case "provider": {
        // 공급자 네트워크도 서랍이 있다(서브넷·유동 IP 범위). 단순 네트워크는 목록에서.
        const n = networks.data?.find((x) => x.id === target.id);
        if (target.kind === "provider" && n) {
          setSheet(target.id);
        } else {
          void navigate("/networks");
        }
        return;
      }
      case "router":
        void navigate(`/routers?open=${encodeURIComponent(target.id)}`);
        return;
      case "lb":
        void navigate(`/load-balancers?open=${encodeURIComponent(target.id)}`);
        return;
      case "fip":
        void navigate("/floating-ips");
        return;
      case "vm":
        void navigate(`/vms/${encodeURIComponent(target.name)}`);
        return;
    }
  };

  const openItem = (item: VItem) => {
    switch (item.kind) {
      case "vm":
        open({ kind: "vm", name: item.label });
        return;
      case "network":
      case "simple":
      case "provider":
      case "router":
      case "lb":
        open({ kind: item.kind, id: item.id });
        return;
      default:
        // "더"·"접기"는 그림이 스스로 다룬다
        return;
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
        <div className="flex items-center gap-2">
          <Checkbox
            id="topology-hide-simple"
            checked={hideSimple}
            onCheckedChange={(on) => setHideSimple(on === true)}
          />
          <Label htmlFor="topology-hide-simple">{t("topology.hideSimple")}</Label>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="topology-hide-vms"
            checked={hideVms}
            onCheckedChange={(on) => setHideVms(on === true)}
          />
          <Label htmlFor="topology-hide-vms">{t("topology.hideVms")}</Label>
        </div>
        <ToggleGroup
          type="single"
          variant="outline"
          spacing={0}
          value={mode}
          aria-label={t("topology.mode")}
          onValueChange={(value) => {
            if (value === "picture" || value === "list") {
              setMode(value);
              writePref("topology.mode", value);
              setLanding(null);
            }
          }}
        >
          <ToggleGroupItem value="picture">{t("topology.picture")}</ToggleGroupItem>
          <ToggleGroupItem value="list">{t("topology.list")}</ToggleGroupItem>
        </ToggleGroup>
      </LogFilters>
      {big && !focused && (
        <p role="status" className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg">
          {t("topology.big")}
        </p>
      )}
      {all && target && (
        <FocusBar all={all} target={target} found={focused !== null} onBack={back} />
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
      ) : mode === "picture" ? (
        <>
          <Legend />
          <VerticalScene
            graph={graph}
            hideSimple={hideSimple}
            hideVms={hideVms}
            onOpen={openItem}
            onCenter={center}
            onBack={back}
            autoFold={!focused}
            routersFrom={all.routers}
            landing={landing?.focus === focusParam ? landing : null}
            centeredOn={focused ? target : null}
          />
          <p className="text-xs text-muted-foreground">{t("topology.keys")}</p>
        </>
      ) : (
        <TopologyList graph={graph} hideSimple={hideSimple} hideVms={hideVms} onOpen={open} />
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

/**
 * 초점 보기 줄(계획 132): 위치("전체 › 라우터 r1"), 그 항목의 요약(네트워크면 붙은 라우터 — 볼 수 있는 것만), "전체로". 대상이
 * 받은 그림에 없으면(볼 수 없거나 없어진 것) 이름 없이 알리고 전체를 그린다.
 */
function FocusBar({
  all,
  target,
  found,
  onBack,
}: {
  all: Topology;
  target: FocusTarget;
  found: boolean;
  onBack(): void;
}) {
  const { t } = useTranslation();
  if (!found) {
    return (
      <p role="status" className="rounded-md border px-3 py-2 text-sm text-muted-foreground">
        {t("topology.focus.missing")}
      </p>
    );
  }
  let name: string;
  let summary: string;
  if (target.kind === "router") {
    const r = all.routers.find((x) => x.id === target.id)!;
    name = r.name;
    const nets = new Set(r.interfaces);
    summary = [
      t("topology.v.nets", { count: all.networks.filter((n) => nets.has(n.id)).length }),
      t("topology.v.vms", {
        count: all.vms.filter((v) => v.nics.some((nic) => nets.has(nic.network))).length,
      }),
    ].join(" · ");
  } else if (target.kind === "network") {
    name = all.networks.find((x) => x.id === target.id)!.name;
    const on = all.routers
      .filter((r) => r.interfaces.includes(target.id))
      .map((r) => r.name)
      .sort((a, b) => a.localeCompare(b));
    summary =
      on.length > 0 ? t("topology.focus.routers", { count: on.length, names: on.join(", ") }) : "";
  } else {
    const v = all.vms.find((x) => x.id === target.id)!;
    name = v.name;
    summary = t("topology.v.nets", { count: new Set(v.nics.map((n) => n.network)).size });
  }
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-md border bg-card px-3 py-2 text-sm">
      <nav aria-label={t("topology.focus.label")}>
        <ol className="flex flex-wrap items-center gap-1.5">
          <li>
            <button
              type="button"
              className="text-muted-foreground underline-offset-4 hover:underline"
              onClick={onBack}
            >
              {t("topology.focus.all")}
            </button>
          </li>
          <li aria-hidden className="text-muted-foreground">
            ›
          </li>
          <li aria-current="page" className="font-medium">
            {t(`topology.focus.${target.kind}`, { name })}
          </li>
        </ol>
      </nav>
      {summary && <span className="text-muted-foreground">{summary}</span>}
      <Button variant="outline" size="sm" className="ml-auto" onClick={onBack}>
        {t("topology.focus.back")}
      </Button>
    </div>
  );
}

/** 색 설명(그림 위 — 그림이 길어도 먼저 보인다) */
function Legend() {
  const { t } = useTranslation();
  const lines: [string, string][] = [
    [TONE_COLOR.provider, t("topology.legend.provider")],
    [TONE_COLOR.overlay, t("topology.legend.overlay")],
    [TONE_COLOR.simple, t("topology.legend.simple")],
  ];
  const dots: [string, string][] = [
    [TONE_COLOR.router, t("topology.legend.router")],
    [TONE_COLOR.running, t("topology.legend.running")],
    [TONE_COLOR.stopped, t("topology.legend.stopped")],
    [TONE_COLOR.failed, t("topology.legend.failed")],
    [TONE_COLOR.busy, t("topology.legend.busy")],
    [TONE_COLOR.lb, t("topology.legend.lb")],
    [TONE_COLOR.fip, t("topology.legend.fip")],
    [TONE_COLOR.warning, t("topology.legend.warning")],
  ];
  return (
    <ul aria-label={t("topology.legendLabel")} className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
      {lines.map(([color, label]) => (
        <li key={label} className="flex items-center gap-1.5">
          <span aria-hidden className="h-[3px] w-4 rounded-full" style={{ background: color }} />
          {label}
        </li>
      ))}
      {dots.map(([color, label]) => (
        <li key={label} className="flex items-center gap-1.5">
          <span aria-hidden className="size-2.5 rounded-full" style={{ background: color }} />
          {label}
        </li>
      ))}
      <li className="flex items-center gap-1.5">
        <span aria-hidden className="w-4 border-t border-dashed border-muted-foreground" />
        {t("topology.legend.noLink")}
      </li>
    </ul>
  );
}
