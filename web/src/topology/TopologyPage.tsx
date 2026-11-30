import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { folderPath, folderTree } from "@/folders/folders";
import { readPref, writePref } from "@/lib/prefs";
import { isProvider } from "@/routing/routing";
import { NetworkSheet } from "@/sdn/NetworkSheet";
import { TONE_COLOR } from "@/topology/shapes";
import { type OpenTarget, TopologyList } from "@/topology/TopologyList";
import { useTopology } from "@/topology/topology";
import { filterGraph, type PowerGroup, type VItem } from "@/topology/vertical";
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

  const opened = sheet ? networks.data?.find((n) => n.id === sheet) : undefined;

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="topology-title"
        title={t("nav.topology")}
        help="topology"
        intro={t("help.topology.intro")}
      />
      <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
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
            }
          }}
        >
          <ToggleGroupItem value="picture">{t("topology.picture")}</ToggleGroupItem>
          <ToggleGroupItem value="list">{t("topology.list")}</ToggleGroupItem>
        </ToggleGroup>
        <div className="flex w-full flex-col gap-1.5 sm:w-64">
          <Label htmlFor="topology-search">{t("topology.search")}</Label>
          <Input
            id="topology-search"
            type="search"
            value={query}
            placeholder={t("topology.searchPlaceholder")}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
        <Filter
          id="topology-network"
          label={t("topology.networkFilter")}
          value={network}
          onChange={setNetwork}
          options={[
            ["", t("topology.allNetworks")],
            ...[...(all?.networks ?? [])]
              .sort((a, b) => a.name.localeCompare(b.name))
              .map((n): [string, string] => [n.id, n.name]),
          ]}
        />
        {nodes.length > 0 && (
          <Filter
            id="topology-node"
            label={t("topology.nodeFilter")}
            value={node}
            onChange={setNode}
            options={[["", t("topology.allNodes")], ...nodes.map((n): [string, string] => [n, n])]}
          />
        )}
        <Filter
          id="topology-state"
          label={t("topology.stateFilter")}
          value={power}
          onChange={(v) => setPower(v as PowerGroup | "")}
          options={[
            ["", t("topology.allStates")],
            ...POWER_GROUPS.map((p): [string, string] => [p, t(`topology.state.${p}`)]),
          ]}
        />
        {tree.folders.length > 0 && (
          <Field id="topology-folder" label={t("topology.folder")} help={t("help.topology.folder")}>
            {(a11y) => (
              <NativeSelect
                id="topology-folder"
                value={folder}
                onChange={(e) => setFolder(e.target.value)}
                {...a11y}
              >
                <NativeSelectOption value="">{t("topology.allFolders")}</NativeSelectOption>
                {tree.folders
                  .map((f) => ({ id: f.id, path: folderPath(tree, f.id) }))
                  .sort((a, b) => a.path.localeCompare(b.path))
                  .map((f) => (
                    <NativeSelectOption key={f.id} value={f.id}>
                      {f.path}
                    </NativeSelectOption>
                  ))}
              </NativeSelect>
            )}
          </Field>
        )}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 pb-2">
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
        </div>
      </div>
      {big && (
        <p role="status" className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg">
          {t("topology.big")}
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
          action={
            perms.anywhere("network.config") && (
              <Link to="/networks?create=1" className="text-sm underline">
                {t("topology.empty.create")}
              </Link>
            )
          }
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

/** 이름표 붙은 고르기 하나 */
function Filter({
  id,
  label,
  value,
  onChange,
  options,
}: {
  id: string;
  label: string;
  value: string;
  onChange(value: string): void;
  options: [string, string][];
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <NativeSelect id={id} value={value} onChange={(e) => onChange(e.target.value)}>
        {options.map(([v, text]) => (
          <NativeSelectOption key={v} value={v}>
            {text}
          </NativeSelectOption>
        ))}
      </NativeSelect>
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
