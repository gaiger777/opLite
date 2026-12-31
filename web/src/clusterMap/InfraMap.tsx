import { Info, Server, SlidersHorizontal } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";

import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { HEAT_COLOR, NEUTRAL, TILE_COLOR } from "@/clusterMap/colors";
import { COALESCE_MS, type ClusterMapData, useClusterMapData } from "@/clusterMap/data";
import { type Focus, readingOrder } from "@/clusterMap/keys";
import { mapLabels, railName, speedText } from "@/clusterMap/labels";
import {
  type GroupBy,
  layoutCluster,
  type MapLink,
  type MapScene as Scene,
  type SlabItem,
} from "@/clusterMap/layout";
import { MapScene, type MapOpen } from "@/clusterMap/MapScene";
import type { DragLogic, SheetTarget } from "@/clusterMap/MapSheet";
import type { MapRail } from "@/clusterMap/network";
import { type ClusterModel, labelKeys, toModel } from "@/clusterMap/model";
import type { LiveOps } from "@/clusterMap/ops";
import { MAP_LAYERS, type MapLayer } from "@/clusterMap/paths";
import {
  focusOf,
  foldedOwner,
  keyOfSelection,
  type MapSelection,
  parseFocus,
  selectionOf,
} from "@/clusterMap/selection";
import { loadMapStrings } from "@/clusterMap/strings";
import { useMapDrag } from "@/clusterMap/useMapDrag";
import { useIsPhone } from "@/components/data-table/DataTable";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { InlineField } from "@/components/InlineField";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { DndProvider } from "@/dnd/DndProvider";
import i18n from "@/i18n";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { useNodeActions } from "@/nodes/NodeActions";
import { isUnavailable, usePhysicalTopology } from "@/physical/api";

export type { MapSelection } from "@/clusterMap/selection";

/** 서랍(미리 보기와 그 자리의 동작)은 처음 누를 때 받는다 — 그림을 그리는 데 필요 없다(지도 조각을 가볍게). */
const MapSheet = lazy(() => import("@/clusterMap/MapSheet").then((m) => ({ default: m.MapSheet })));
// 범례는 펼칠 때 받는다(진단 §2.6 — 그림 밑 두 줄을 차지하지 않게, 지도 칸 예산)
const Legend = lazy(() => import("@/clusterMap/Legend").then((m) => ({ default: m.Legend })));
// "목록으로 보기"도 고를 때 받는다(화면 고도화 1 3일차 — 지도 칸 예산 26 KiB)
const MapList = lazy(() => import("@/clusterMap/MapList").then((m) => ({ default: m.MapList })));

/** 이만큼 넘으면 판 하나만 보기를 권한다(§9.2) */
const BIG_NODES = 200;

type Mode = "picture" | "list";

interface Filter {
  /** 판 하나만(판 열쇠), 빈 글이면 모두 */
  slab: string;
  hideStopped: boolean;
  problems: boolean;
}

const NO_FILTER: Filter = { slab: "", hideStopped: false, problems: false };

/** 묶기 열쇠 ↔ 기억 글(`zone`·`rack`·`none`·`label:<키>`) */
export function groupText(by: GroupBy): string {
  return by.kind === "label" ? `label:${by.key}` : by.kind;
}

export function parseGroup(text: string | null): GroupBy {
  if (text === "rack" || text === "none" || text === "zone") {
    return { kind: text };
  }
  if (text?.startsWith("label:") && text.length > 6) {
    return { kind: "label", key: text.slice(6) };
  }
  return { kind: "zone" };
}

export function parseLayers(text: string | null, fallback: MapLayer[] = ["load"]): MapLayer[] {
  if (text === null) {
    return fallback;
  }
  return MAP_LAYERS.filter((l) => text.split(",").includes(l));
}

function parseFilter(text: string | null): Filter {
  try {
    const v = JSON.parse(text ?? "null") as Partial<Filter> | null;
    return {
      slab: typeof v?.slab === "string" ? v.slab : "",
      hideStopped: v?.hideStopped === true,
      problems: v?.problems === true,
    };
  } catch {
    return NO_FILTER;
  }
}

/** 거르기: 꺼진 VM 감추기, 판 하나만(그 판의 노드와 그 위 VM만) */
function filterModel(model: ClusterModel, scene: Scene, filter: Filter): ClusterModel {
  let { nodes, vms } = model;
  if (filter.slab && scene.slabs.some((s) => s.key === filter.slab && s.kind !== "unplaced")) {
    const keep = new Set(scene.nodes.filter((n) => n.slab === filter.slab).map((n) => n.id));
    nodes = nodes.filter((n) => keep.has(n.id));
    vms = vms.filter((vm) => vm.node !== null && keep.has(vm.node));
  }
  if (filter.hideStopped) {
    vms = vms.filter((vm) => vm.phase !== "stopped");
  }
  if (nodes === model.nodes && vms === model.vms) {
    return model;
  }
  const ids = new Set(nodes.map((n) => n.id));
  return {
    ...model,
    nodes,
    vms,
    moves: model.moves.filter((m) => ids.has(m.from) && ids.has(m.to)),
  };
}

/** 지도 문구(늦게 받는 조각)가 아직 없으면 받고 그동안 기다림 — 홈이 이 조각만 늦게 읽어도 된다 */
function useMapStrings(): boolean {
  const [ready, setReady] = useState(() => i18n.exists("clusterMap.pictureLabel", { lng: "en" }));
  useEffect(() => {
    if (!ready) {
      let live = true;
      void loadMapStrings().then(() => live && setReady(true));
      return () => {
        live = false;
      };
    }
  }, [ready]);
  return ready;
}

export interface InfraMapProps {
  /**
   * `page`: 개요 › 인프라 지도(도구 띠·범례·서랍 — 계획 70 그대로). `home`: 홈의 큰 칸(고정 높이, 범례 접힘, 보기 설정은
   * 단추 하나, 서랍 없음 — 고른 것은 `onSelect`로 밖에 알린다).
   */
  variant: "home" | "page";
  /** `page`를 홈의 넓은 서랍 안에 그린다(화면 머리 없이 — 서랍 제목이 대신, 그림은 서랍 높이에 맞춤) */
  inSheet?: boolean;
  /** 고른 것(밖의 자세히 판과 짝) — 가리키거나 초점이 없을 때 밝힘 */
  selected?: MapSelection;
  /** 누름·Enter(고름), 빈 곳 누름(`null`) */
  onSelect?(s: MapSelection | null): void;
  /** 이리로 옮기고 강조: `node:<이름|id>`·`vm:<이름|id>`·`port:<노드>/<포트>`·`rail:<carrier>`(없으면 `page`는 주소의 `?focus=`) */
  focus?: string;
  /** 같은 `focus`로 다시 옮기기(홈 — 누를 때마다 올림, 리뷰 2) */
  focusSeq?: number;
}

/**
 * 2.5D 인프라 지도(계획 70·75): 노드를 장애 영역 판 위의 블록으로, VM을 그 위 타일로, 네트워크 레이어는 블록 앞 포트 줄과
 * 판 앞 레일로 그린다(3D처럼 보이는 2D SVG — WebGL 없음). 가리키면 카드, 누르면 `page`는 미리 보기 서랍과 그 자리의 동작,
 * `home`은 `onSelect`. 레이어·묶기·거르기·그림 | 목록은 사용자별로 기억한다. 늦게 읽는 조각이다(홈과 지도 화면이 함께 씀).
 */
export default function InfraMap(props: InfraMapProps) {
  const ready = useMapStrings();
  return ready ? <InfraMapBody {...props} /> : <ListPending error={null} />;
}

function InfraMapBody({
  variant,
  inSheet = false,
  selected,
  onSelect,
  focus: focusProp,
  focusSeq,
}: InfraMapProps) {
  const home = variant === "home";
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const perms = usePermissions();
  const navigate = useNavigate();
  const [search] = useSearchParams();
  const phone = useIsPhone();
  const data = useClusterMapData();
  const actions = useNodeActions();
  const keysId = useId();
  // 켜진 VM 타일을 노드로 끌거나 `m`으로 옮기기 대화상자를 연다(계획 71 §10, 홈에서도 같다). 판정 함수는 서랍 조각과 함께
  // 그림을 그린 뒤 미리 받는다(첫 누르기의 서랍도 빨라진다). 휴대폰의 홈은 쪽을 내리는 손짓과 겹쳐 끌지 않는다.
  const noDrag = home && phone;
  const [logic, setLogic] = useState<DragLogic | null>(null);
  useEffect(() => {
    if (noDrag) {
      return;
    }
    let live = true;
    // 끌기 틀의 문구도 함께(홈과 홈의 서랍은 지도 경로를 거치지 않아 먼저 받지 못한다)
    void Promise.all([
      import("@/clusterMap/MapSheet"),
      import("@/dnd/strings").then((s) => s.loadDndStrings()),
    ]).then(([m]) => live && setLogic(m.dragLogic));
    return () => {
      live = false;
    };
  }, [noDrag]);
  // 가리키기 카드는 그림을 그린 뒤 받는다(첫 가리키기 전에 — 지도 칸 예산, 계획 77-8)
  const [cards, setCards] = useState<typeof import("@/clusterMap/MapCard") | null>(null);
  useEffect(() => {
    let live = true;
    void import("@/clusterMap/MapCard").then((m) => live && setCards(m));
    return () => {
      live = false;
    };
  }, []);
  // 실시간 작업 띠(계획 133)는 그림을 그린 뒤 받는다(지도 칸 예산) — 그 셈이 화살표·꼬리표를 얹는다
  const [opsUi, setOpsUi] = useState<typeof import("@/clusterMap/OpsStrip") | null>(null);
  const [ops, setOps] = useState<LiveOps | null>(null);
  useEffect(() => {
    let live = true;
    void import("@/clusterMap/OpsStrip").then((m) => live && setOpsUi(m));
    return () => {
      live = false;
    };
  }, []);
  const drag = useMapDrag(data.nodes.data, data.vms.data, data.placement.data, logic);

  const pref = (key: string) => readUserPref(user, `clusterMap.${key}`);
  // 홈은 레이어를 따로 기억한다(기본: 부하 + 네트워크 — 장애 포트가 보이게)
  const layersPref = home ? "homeLayers" : "layers";
  const [mode, setModeState] = useState<Mode>(() => (pref("mode") === "list" ? "list" : "picture"));
  const [group, setGroupState] = useState<GroupBy>(() => parseGroup(pref("group")));
  const [layers, setLayersState] = useState<MapLayer[]>(() =>
    parseLayers(pref(layersPref), home ? ["load", "network"] : ["load"]),
  );
  const [filter, setFilterState] = useState<Filter>(() => parseFilter(pref("filter")));
  const save = (key: string, value: string) => writeUserPref(user, `clusterMap.${key}`, value);
  const setMode = (m: Mode) => {
    setModeState(m);
    save("mode", m);
  };
  const setGroup = (g: GroupBy) => {
    setGroupState(g);
    save("group", groupText(g));
    // 판 열쇠가 묶기에 따라 바뀐다
    setFilter({ ...filter, slab: "" });
  };
  const setLayers = (next: MapLayer[]) => {
    setLayersState(next);
    save(layersPref, next.join(","));
  };
  const setFilter = (f: Filter) => {
    setFilterState(f);
    save("filter", JSON.stringify(f));
  };

  // `?focus=`(홈은 `focus`): 포트·레일이면 네트워크 레이어를 (기억하지 않고) 켠다
  const focusParam = focusProp ?? (home ? null : search.get("focus"));
  const focusTarget = useMemo(() => parseFocus(focusParam), [focusParam]);
  // 사용자가 그 요청 뒤에 레이어를 끄면 따른다(리뷰 2)
  const [netOff, setNetOff] = useState<string | null>(null);
  const wantsNet =
    (focusTarget?.kind === "port" || focusTarget?.kind === "rail") && netOff !== focusParam;
  const netShown = layers.includes("network") || wantsNet;
  // 물리 관계(계획 75): 네트워크 레이어를 켰고 루트 읽기가 있을 때만. 403·409(섞인 판)면 지금 업링크 띠 하나 그대로.
  const physical = usePhysicalTopology(netShown && perms.has("cluster.read"));
  // 403·409면 없음. 그 밖의 실패(다시 읽다 한 번 실패)는 받아 둔 마지막 값을 그대로 쓴다(그림이 접혔다 펴지지 않게 — 리뷰 1).
  const physicalData = isUnavailable(physical.error) ? null : (physical.data ?? null);
  // 포트·레일 카드와 서랍 몸통은 네트워크 레이어를 켤 때 늦게 받는다(오기 전에는 화면 읽기 글이 카드)
  const [netUi, setNetUi] = useState<typeof import("@/clusterMap/netUi") | null>(null);
  useEffect(() => {
    if (!netShown || netUi) {
      return;
    }
    let live = true;
    void import("@/clusterMap/netUi").then((m) => live && setNetUi(m));
    return () => {
      live = false;
    };
  }, [netShown, netUi]);
  const full = useMemo(() => {
    const m = data.input ? toModel({ ...data.input, physical: physicalData }) : null;
    return m && ops && opsUi ? opsUi.withOps(m, ops) : m;
  }, [data.input, physicalData, ops, opsUi]);
  // 기억한 묶기 레이블·판이 이제 없으면(레이블을 지움) 기본으로 되돌리고 기억도 고친다 — 고르기 상자가 없는 값을 갖지 않게
  if (full && group.kind === "label" && !labelKeys(full.nodes).includes(group.key)) {
    setGroupState({ kind: "zone" });
    save("group", "zone");
  }
  // 추천 레이어: `/placement`를 못 읽거나 균형 조정기가 꺼졌으면 막는다
  const recsReason = !full
    ? null
    : !full.placement
      ? "clusterMap.recsUnavailable"
      : full.balancer === "off"
        ? "clusterMap.recsOff"
        : null;
  const shown = MAP_LAYERS.filter(
    (l) =>
      (layers.includes(l) || (l === "network" && wantsNet)) &&
      (l !== "recommendations" || recsReason === null),
  );
  // 레일 띠는 판 깊이를 바꾸므로 배치의 입력이다
  const rails = netShown && (full?.rails?.length ?? 0) > 0;
  // 꺼진 VM 덩어리를 펼친 노드(계획 77-8 — 기억하지 않음)
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  const fullScene = useMemo(
    () => (full ? layoutCluster(full, { group, rails, open }) : null),
    [full, group, rails, open],
  );
  if (
    fullScene &&
    filter.slab &&
    !fullScene.slabs.some((s) => s.key === filter.slab && s.kind !== "unplaced")
  ) {
    setFilter({ ...filter, slab: "" });
  }
  const model = useMemo(
    () => (full && fullScene ? filterModel(full, fullScene, filter) : null),
    [full, fullScene, filter],
  );
  const scene = useMemo(
    () =>
      model ? (model === full ? fullScene : layoutCluster(model, { group, rails, open })) : null,
    [model, full, fullScene, group, rails, open],
  );
  const labels = useMemo(
    () => (model && scene ? mapLabels(t, model, scene) : new Map<string, string>()),
    [t, model, scene],
  );
  const nodesByKey = useMemo(
    () => new Map((model?.nodes ?? []).map((n) => [`node:${n.id}`, n])),
    [model],
  );
  const vmNames = useMemo(() => new Map((model?.vms ?? []).map((v) => [v.id, v.name])), [model]);

  // 그림에 그리는 화살표 — 목록 보기와 노드 서랍의 "마이그레이션과 추천"도 같은 것(키보드·화면 읽기로 화살표 서랍에 닿는 길)
  const showRecs = shown.includes("recommendations");
  const links = (scene?.links ?? []).filter((l) => l.kind !== "recommendation" || showRecs);

  const [sheet, setSheet] = useState<SheetTarget | null>(null);
  // 한 번 연 서랍은 닫아도 두어 닫힘·초점 돌려주기가 그대로 돈다
  const [opened, setOpened] = useState(false);
  if (sheet && !opened) {
    setOpened(true);
  }
  const returnFocus = useRef<HTMLElement | null>(null);
  // 목록에서 연 화살표는 단추가 아니라 화살표를 기억한다 — 적용하거나 마이그레이션이 끝나면 그 단추가 사라진다
  const returnLink = useRef<MapLink | null>(null);
  const [settings, setSettings] = useState(false);
  const [legend, setLegend] = useState(false);
  const focus = useRef<Focus | null>(null);
  const [focusRequest, setFocusRequest] = useState<{
    focus: Focus;
    seq: number;
    dom: boolean;
  } | null>(null);

  // 주소(홈은 `focus`)로 가리키기: 그 원소로 맞추고 초점을 준다(서랍은 열지 않음). 포트는 물리 관계가 와야 줄에 있으므로
  // 그것을 기다린다(못 읽으면 그 노드로). 홈은 화면 초점을 옮기지 않는다(쪽의 다른 칸에서 온 요청 — 강조와 보기 옮기기만).
  const [applied, setApplied] = useState<string | null>(null);
  /** 홈: 요청으로 맞춘 원소(화면 초점이 없어도 밝힘) */
  const [focusLit, setFocusLit] = useState<string | null>(null);
  const waitNet = wantsNet && physical.isPending && perms.has("cluster.read");
  // 요청이 사라지면(고른 것이 노드·VM·없음) 밝힘과 맞춘 기억을 지운다 — 같은 포트를 다시 고르면 다시 옮긴다(리뷰 1).
  if (!focusParam && (applied !== null || focusLit !== null)) {
    setApplied(null);
    setFocusLit(null);
  }
  const focusKey = `${focusParam}#${focusSeq}`;
  // 접힌 꺼진 VM이면 먼저 그 덩어리를 펼친다 — 다음 그리기에서 그 칸으로 맞춘다(리뷰 I11)
  const unfold =
    model && scene && focusTarget && applied !== focusKey
      ? foldedOwner(focusTarget, model, scene)
      : null;
  if (unfold) {
    setOpen(new Set(open).add(unfold));
  } else if (model && scene && focusTarget && focusParam && applied !== focusKey && !waitNet) {
    setApplied(focusKey);
    const f = focusOf(focusTarget, model, scene);
    if (f) {
      setFocusRequest((r) => ({ focus: f, seq: (r?.seq ?? 0) + 1, dom: !home }));
    }
    setFocusLit(f?.key ?? null);
    // 목록에는 포트가 없다 — 저장한 보기가 목록이어도 그림에서 보여 준다(저장은 바꾸지 않음)
    if (focusTarget.kind === "port") {
      setModeState("picture");
    }
  }

  // 레일 이름 글(계획 134): "vmbr0 · prod (VLAN 10), dev" — 네트워크가 셋 이상이면 첫 것과 "+n"
  const railTag = useCallback(
    (r: { carrier: string; kind: string; nets: MapRail["networks"] }) => {
      const nets = r.nets.map((n) => (n.vlan !== null ? `${n.name} (VLAN ${n.vlan})` : n.name));
      const text = nets.length > 2 ? `${nets[0]} +${nets.length - 1}` : nets.join(", ");
      return text ? `${railName(t, r)} · ${text}` : railName(t, r);
    },
    [t],
  );
  const slabName = useCallback(
    (slab: SlabItem) => {
      switch (slab.kind) {
        case "group":
          return t("clusterMap.slabName", { name: slab.name, count: slab.count });
        case "nogroup":
          return t("clusterMap.slabName", { name: t("clusterMap.noGroup"), count: slab.count });
        case "all":
          return t("clusterMap.slabName", {
            name: slab.name ?? t("clusterMap.cluster"),
            count: slab.count,
          });
        case "unplaced":
          return t("clusterMap.unplacedName", { count: slab.count });
      }
    },
    [t],
  );

  const targetOf = (key: string): SheetTarget | null => {
    const [kind, ...rest] = key.split(":");
    const id = rest.join(":");
    switch (kind) {
      case "node":
        return { kind: "node", id };
      case "unplaced":
        return { kind: "vms", node: null };
      case "vm":
      case "ghost":
        return { kind: "vm", id };
      case "more":
      case "hidden":
        return { kind: "vms", node: id === "unplaced" ? null : id.replace(/^node:/, "") };
      case "move":
      case "rec":
      case "op":
        return { kind: "move", key };
      case "port": {
        const port = scene?.ports.get(key);
        const node = port ? scene?.byKey.get(port.node) : undefined;
        return port && node
          ? {
              kind: "info",
              key,
              title: t("clusterMap.net.portTitle", { name: port.name, node: node.name }),
            }
          : null;
      }
      case "rail": {
        const rail = scene?.rails.get(key);
        return rail
          ? { kind: "info", key, title: t("clusterMap.net.railTitle", { name: railName(t, rail) }) }
          : null;
      }
      default:
        return null;
    }
  };
  const select = (key: string) => {
    if (onSelect && scene) {
      const s = selectionOf(key, scene);
      if (s) {
        onSelect(s);
      }
    }
  };

  const onOpen = (o: MapOpen) => {
    if (o.key.startsWith("fold:")) {
      // 꺼진 VM 덩어리: 펼치고 접기(서랍 없음 — 홈에서도)
      const owner = o.key.slice(5);
      const next = new Set(open);
      if (!next.delete(owner)) {
        next.add(owner);
      }
      setOpen(next);
      return;
    }
    select(o.key);
    if (home) {
      return;
    }
    returnFocus.current = o.owner as HTMLElement | null;
    returnLink.current = null;
    setSheet(targetOf(o.key));
  };
  /**
   * 서랍이 닫힐 때: 목록에서 연 화살표의 단추가 사라졌으면 같은 VM의 새 화살표, 없으면 "마이그레이션과 추천" 머리글,
   * 그것도 없으면 출발 노드로 초점을 돌린다(`<body>`로 떨어뜨리지 않게).
   */
  const resolveReturn = () => {
    const link = returnLink.current;
    const list = document.querySelector<HTMLElement>("[data-map-list]");
    if (!link || !list || returnFocus.current?.isConnected) {
      return;
    }
    const byKey = (key: string) =>
      [...list.querySelectorAll<HTMLElement>("[data-key]")].find((el) => el.dataset.key === key);
    returnFocus.current =
      byKey(link.key) ??
      byKey(`move:${link.vm}`) ??
      list.querySelector<HTMLElement>("[data-moves]") ??
      byKey(link.ends[0]) ??
      null;
  };
  // 닫은 바로 뒤 모은 갱신(`COALESCE_MS`)이 늦게 와서 돌려준 단추를 없애도 초점을 `<body>`에 두지 않는다 —
  // 진행 중 마이그레이션이 있으면 갱신이 늘 모여 오므로 "적용"의 추천 단추는 닫은 뒤에 사라지기 쉽다.
  const returnUntil = useRef(0);
  const beforeReturn = () => {
    returnUntil.current = returnLink.current ? Date.now() + 2 * COALESCE_MS : 0;
    resolveReturn();
  };
  useEffect(() => {
    const lost = returnFocus.current && !returnFocus.current.isConnected;
    if (lost && Date.now() < returnUntil.current && document.activeElement === document.body) {
      resolveReturn();
      returnFocus.current?.focus();
    }
  });

  const onDetail = (open: MapOpen) => {
    const target = targetOf(open.key);
    if (target?.kind === "node") {
      const n = full?.nodes.find((x) => x.id === target.id);
      if (n) {
        void navigate(`/nodes/${encodeURIComponent(n.name)}`);
      }
    } else if (target?.kind === "vm") {
      const vm = full?.vms.find((x) => x.id === target.id);
      if (vm) {
        void navigate(`/vms/${encodeURIComponent(vm.name)}`);
      }
    } else if (home) {
      select(open.key);
    } else if (target) {
      // 상세 화면이 없는 것("+N"·화살표·포트·레일)은 서랍 — 닫으면 이 원소로 초점이 돌아오게
      returnFocus.current = open.owner as HTMLElement | null;
      setSheet(target);
    }
  };

  const networkName = (id: string) => physicalData?.networks.find((n) => n.id === id)?.name ?? id;
  /** 포트·레일 카드(서랍 몸통도) — 몸통은 네트워크 조각(`netUi.netCard`) */
  const netCard = (key: string) =>
    netUi && scene
      ? netUi.netCard(key, {
          scene,
          nodesByKey,
          rails: full?.rails,
          networkName,
          speedText,
          railTitle: (rail) => t("clusterMap.net.railTitle", { name: railName(t, rail) }),
        })
      : null;

  /** 가리키기 카드 — 몸통은 카드 조각(`MapCard.mapCard`) */
  const renderCard = (key: string) =>
    cards && scene
      ? cards.mapCard(key, {
          scene,
          nodesByKey,
          vms: data.vms.data,
          model: full,
          net: netCard,
          label: (k) => labels.get(k),
        })
      : null;

  const switchMode = (m: Mode) => {
    if (m === "picture" && focus.current) {
      // 목록에서 돌아오면 그림의 초점(탭 차례 원소)을 지킨다 — 화면 초점은 전환 단추에 둔다
      setFocusRequest((r) => ({ focus: focus.current!, seq: (r?.seq ?? 0) + 1, dom: false }));
    }
    setMode(m);
  };

  const groupKeys = full ? labelKeys(full.nodes).filter((k) => k !== "zone" && k !== "rack") : [];
  // 보기 설정: 도구 띠에서는 한 줄(이름은 칸 안 — 계획 85 규칙, 85-8), 휴대폰·홈의 "보기 설정" 서랍에서는 이름표 위 칸
  const controls = (inline: boolean) => {
    const Holder = inline ? InlineField : Field;
    return (
      <>
        <Holder id="cluster-map-group" label={t("clusterMap.group")}>
          <NativeSelect
            id="cluster-map-group"
            value={groupText(group)}
            onChange={(e) => setGroup(parseGroup(e.target.value))}
          >
            <NativeSelectOption value="zone">{t("clusterMap.groupZone")}</NativeSelectOption>
            <NativeSelectOption value="rack">{t("clusterMap.groupRack")}</NativeSelectOption>
            {groupKeys.map((k) => (
              <NativeSelectOption key={k} value={`label:${k}`}>
                {t("clusterMap.groupLabel", { key: k })}
              </NativeSelectOption>
            ))}
            <NativeSelectOption value="none">{t("clusterMap.groupNone")}</NativeSelectOption>
          </NativeSelect>
        </Holder>
        {fullScene && fullScene.slabs.filter((s) => s.kind !== "unplaced").length > 1 && (
          <Holder id="cluster-map-slab" label={t("clusterMap.slab")}>
            <NativeSelect
              id="cluster-map-slab"
              value={filter.slab}
              onChange={(e) => setFilter({ ...filter, slab: e.target.value })}
            >
              <NativeSelectOption value="">{t("clusterMap.allSlabs")}</NativeSelectOption>
              {fullScene.slabs
                .filter((s) => s.kind !== "unplaced")
                .map((s) => (
                  <NativeSelectOption key={s.key} value={s.key}>
                    {slabName(s)}
                  </NativeSelectOption>
                ))}
            </NativeSelect>
          </Holder>
        )}
        <div
          role="group"
          aria-labelledby={`cluster-map-layers-${inline ? "bar" : "sheet"}`}
          className={inline ? "flex items-center gap-x-3" : "flex flex-col gap-1.5"}
        >
          <span
            id={`cluster-map-layers-${inline ? "bar" : "sheet"}`}
            className={
              inline
                ? "text-xs whitespace-nowrap text-muted-foreground"
                : "mb-1.5 text-sm font-medium"
            }
          >
            {t("clusterMap.layersLabel")}
          </span>
          <div className={inline ? "flex items-center gap-x-3" : "flex flex-wrap gap-x-4 gap-y-2"}>
            {MAP_LAYERS.map((layer) => {
              const id = `cluster-map-layer-${layer}`;
              const blocked = layer === "recommendations" ? recsReason : null;
              return (
                <div
                  key={layer}
                  title={inline && blocked ? t(blocked) : undefined}
                  className="flex items-center gap-2 whitespace-nowrap"
                >
                  <Checkbox
                    id={id}
                    checked={shown.includes(layer)}
                    disabled={blocked !== null}
                    aria-describedby={blocked ? `${id}-why` : undefined}
                    onCheckedChange={(on) => {
                      if (on !== true && layer === "network") setNetOff(focusParam);
                      setLayers(
                        on === true
                          ? MAP_LAYERS.filter((l) => l === layer || layers.includes(l))
                          : layers.filter((l) => l !== layer),
                      );
                    }}
                  />
                  <Label htmlFor={id}>{t(`clusterMap.layer.${layer}`)}</Label>
                  {blocked && (
                    // 한 줄에서는 까닭을 풍선·읽어 주기로(줄을 늘리지 않게)
                    <span
                      id={`${id}-why`}
                      className={inline ? "sr-only" : "text-xs text-muted-foreground"}
                    >
                      {t(blocked)}
                    </span>
                  )}
                </div>
              );
            })}
          </div>
        </div>
        <div className={inline ? "flex items-center gap-x-3" : "flex flex-wrap gap-x-4 gap-y-2"}>
          <div className="flex items-center gap-2 whitespace-nowrap">
            <Checkbox
              id="cluster-map-hide-stopped"
              checked={filter.hideStopped}
              onCheckedChange={(on) => setFilter({ ...filter, hideStopped: on === true })}
            />
            <Label htmlFor="cluster-map-hide-stopped">{t("clusterMap.hideStopped")}</Label>
          </div>
          <div className="flex items-center gap-2 whitespace-nowrap">
            <Checkbox
              id="cluster-map-problems"
              checked={filter.problems}
              onCheckedChange={(on) => setFilter({ ...filter, problems: on === true })}
            />
            <Label htmlFor="cluster-map-problems">{t("clusterMap.problems")}</Label>
          </div>
        </div>
      </>
    );
  };

  const folded = phone || home;
  const legacy = shown.includes("network") && full?.nodes.some((n) => n.net?.legacy);
  const selectedKey =
    (selected && scene ? keyOfSelection(selected, scene) : null) ?? (home ? focusLit : null);
  return (
    <div className={home ? "flex flex-col gap-3" : "flex flex-col gap-4"}>
      {!home && !inSheet && (
        <PageHeader
          id="cluster-map-title"
          title={t("nav.clusterMap")}
          description={t("clusterMap.hint")}
        />
      )}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <ToggleGroup
          type="single"
          variant="outline"
          spacing={0}
          value={mode}
          aria-label={t("topology.mode")}
          onValueChange={(value) => {
            if (value === "picture" || value === "list") {
              switchMode(value);
            }
          }}
        >
          <ToggleGroupItem value="picture">{t("topology.picture")}</ToggleGroupItem>
          <ToggleGroupItem value="list">{t("topology.list")}</ToggleGroupItem>
        </ToggleGroup>
        {folded ? (
          <Button variant="outline" onClick={() => setSettings(true)}>
            <SlidersHorizontal />
            {t("clusterMap.settings")}
          </Button>
        ) : (
          controls(true)
        )}
      </div>
      {full && full.nodes.length > BIG_NODES && !filter.slab && (
        <p role="status" className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg">
          {t("clusterMap.big")}
        </p>
      )}
      {data.placement.isError && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("clusterMap.loadUnknownNote")}
        </p>
      )}
      {legacy && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("clusterMap.net.legacy")}
        </p>
      )}
      {physicalData && physical.isError && (
        <p role="status" className="text-sm text-warning-fg">
          {t("clusterMap.net.stale")}
        </p>
      )}
      {home && <QuickLegend />}
      {opsUi && data.nodes.data && data.vms.data && (
        <opsUi.OpsStrip
          nodes={data.nodes.data}
          vms={data.vms.data}
          placement={data.placement.data}
          standby={data.input?.standby}
          onOps={setOps}
          nodeName={(id) => nodesByKey.get(`node:${id}`)?.name ?? id}
          onRun={(run, owner) => {
            if (run.node) {
              const focus = { kind: "node", key: `node:${run.node}` } as const;
              setFocusRequest((r) => ({ focus, seq: (r?.seq ?? 0) + 1, dom: false }));
              onOpen({ key: focus.key, owner });
            }
          }}
          onStep={(step, owner) =>
            onOpen({ key: links.find((l) => l.vm === step.vm)?.key ?? `vm:${step.vm}`, owner })
          }
        />
      )}
      <Body
        data={data}
        model={model}
        scene={scene}
        mode={mode}
        render={(m, s) =>
          mode === "picture" ? (
            <DndProvider accepts={drag.accepts} onDrop={drag.onDrop}>
              <MapScene
                selected={selectedKey}
                onBlank={onSelect ? () => onSelect(null) : undefined}
                railName={railTag}
                heightClass={
                  home
                    ? phone
                      ? "h-64"
                      : "h-[26rem]"
                    : inSheet
                      ? "h-[max(18rem,calc(100dvh-15rem))]"
                      : undefined
                }
                panY={home}
                scene={s}
                nodes={nodesByKey}
                labels={labels}
                vmNames={vmNames}
                layers={shown}
                slabName={slabName}
                problemsOnly={filter.problems}
                describedBy={keysId}
                focusRequest={focusRequest}
                onOpen={onOpen}
                onDetail={onDetail}
                onSummaryEnter={(nodeKey, owner) =>
                  onOpen({ key: nodeKey === "unplaced" ? "unplaced" : `more:${nodeKey}`, owner })
                }
                onFocusChange={(f) => {
                  focus.current = f;
                }}
                renderCard={renderCard}
                drag={noDrag ? undefined : (drag.drag ?? undefined)}
              />
              <ul
                aria-label={t("clusterMap.mouse.label")}
                className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground"
              >
                {(
                  [
                    "click",
                    // 홈은 누르면 창이 떠 두 번째 누름이 그림에 닿지 않는다. 상세 화면은 그 창에서 연다.
                    !home && "double",
                    !noDrag && s.nodes.length > 1 && perms.anywhere("vm.migrate") && "drag",
                    "pan",
                    home ? "wheelHome" : "wheel",
                  ] as const
                ).map((k) => k && <li key={k}>{t(`clusterMap.mouse.${k}`)}</li>)}
              </ul>
              <div className="flex flex-col items-start gap-1.5">
                <Button
                  variant="ghost"
                  size="sm"
                  aria-expanded={legend}
                  onClick={() => setLegend(!legend)}
                >
                  <Info />
                  {t("clusterMap.legendShow")}
                </Button>
                {legend && (
                  <Suspense fallback={null}>
                    <Legend
                      layers={shown}
                      ports={full?.rails != null}
                      rails={full?.rails?.map((r) => railTag({ ...r, nets: r.networks }))}
                    />
                  </Suspense>
                )}
                {/* 키보드 안내는 그림의 설명(aria-describedby)으로 늘 있고, 범례 아래에서 펼친다 */}
                <p id={keysId} hidden>
                  {t("clusterMap.keys")}
                </p>
                {legend && (
                  <details className="text-xs text-muted-foreground">
                    <summary className="cursor-pointer">{t("clusterMap.keysTitle")}</summary>
                    <p className="mt-1">{t("clusterMap.keys")}</p>
                  </details>
                )}
              </div>
            </DndProvider>
          ) : (
            <Suspense fallback={null}>
              <MapList
                model={m}
                scene={s}
                links={links}
                labels={labels}
                slabName={slabName}
                order={readingOrder(s)}
                onOpen={(key, owner) => {
                  onOpen({ key, owner });
                  returnLink.current = links.find((l) => l.key === key) ?? null;
                }}
              />
            </Suspense>
          )
        }
      />
      {opened && !home && (
        <Suspense fallback={null}>
          <MapSheet
            target={sheet}
            phone={phone}
            nodes={data.nodes.data ?? []}
            vms={data.vms.data ?? []}
            links={links}
            moves={data.placement.data?.recommendations ?? []}
            actions={actions}
            returnFocus={returnFocus}
            beforeReturn={beforeReturn}
            onTarget={setSheet}
            onClose={() => setSheet(null)}
            info={netCard}
          />
        </Suspense>
      )}
      {folded && (
        <Sheet open={settings} onOpenChange={setSettings}>
          <SheetContent
            side="bottom"
            className="max-h-[85vh] overflow-y-auto"
            aria-describedby={undefined}
          >
            <SheetHeader>
              <SheetTitle>{t("clusterMap.settings")}</SheetTitle>
            </SheetHeader>
            <div className="flex flex-col gap-4 px-4 pb-6">{controls(false)}</div>
          </SheetContent>
        </Sheet>
      )}
      {!home && actions.dialogs}
    </div>
  );
}

/**
 * 홈 맵의 짧은 읽는 법(늘 보임): 블록은 노드·타일은 VM, 블록 윗면 색은 부하, 빗금은 유지보수, 빨간 테두리는 끊긴 노드.
 * 전체 범례는 그림 밑 "범례·조작 안내"다.
 */
function QuickLegend() {
  const { t } = useTranslation();
  const k = (key: string) => t(`clusterMap.legend.${key}`);
  const items: [React.CSSProperties, string][] = [
    [{ background: NEUTRAL }, t("clusterMap.quick.node")],
    [{ background: TILE_COLOR.running }, t("clusterMap.quick.vm")],
    [{ background: HEAT_COLOR.cool }, k("cool")],
    [{ background: HEAT_COLOR.warm }, k("warm")],
    [{ background: HEAT_COLOR.hot }, k("hot")],
    [
      {
        background:
          "repeating-linear-gradient(45deg, var(--foreground) 0 2px, var(--warning) 2px 6px)",
      },
      t("dashboard.maintenance"),
    ],
    [
      { background: NEUTRAL, borderColor: "var(--danger)", borderWidth: 2 },
      t("dashboard.nodeOffline"),
    ],
  ];
  return (
    <ul
      aria-label={t("clusterMap.quick.label")}
      data-map-quick-legend
      className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground"
    >
      {items.map(([style, label]) => (
        <li key={label} className="flex items-center gap-1.5">
          <span aria-hidden className="size-3 rounded-sm border" style={style} />
          {label}
        </li>
      ))}
    </ul>
  );
}

/** 기다림·오류·빈 클러스터, 아니면 그림이나 목록 */
function Body({
  data,
  model,
  scene,
  render,
}: {
  data: ClusterMapData;
  model: ClusterModel | null;
  scene: Scene | null;
  mode: Mode;
  render(model: ClusterModel, scene: Scene): React.ReactNode;
}) {
  const { t } = useTranslation();
  if (!model || !scene) {
    return <ListPending error={data.error} />;
  }
  if (model.nodes.length === 0) {
    return <EmptyState icon={Server} title={t("dashboard.noNodes")} />;
  }
  return <>{render(model, scene)}</>;
}
