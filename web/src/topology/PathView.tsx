// 통신 경로 보기: 외부 → 라우터 → 네트워크(안에 로드 밸런서 → 대상 VM). 자리는 CSS가 정하고, 선은 놓인 카드의 자리를 재어 그린다.
// 좁은 화면에서는 위에서 아래로 쌓이고 선이 없다.
import { cn } from "cn";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Fragment, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  type Away,
  byNode,
  countPower,
  type Inside,
  insides,
  isDown,
  isMany,
  keyOf,
  networkDetail,
  type Member,
  type Outside,
  pathBands,
  type PowerGroup,
  powerGroup,
  routerBetween,
  type Selection,
  type SelKind,
  type TargetGroup,
  vmsByNetwork,
} from "@/topology/model";
import {
  Card,
  gatewayText,
  healthText,
  membersText,
  KIND_ICON,
  LB_COLOR,
  LIT,
  networkText,
  VmCard,
  vipText,
} from "@/topology/parts";
import type { Topology, TopoLb, TopoNetwork, TopoVm } from "@/topology/topology";

/** 한 묶음에 먼저 보이는 VM 수 */
const SHOWN_VMS = 6;
/** 한 묶음의 VM이 이보다 많으면 카드 대신 요약(상태·노드마다의 수)을 보인다 */
const SUMMARY_VMS = 12;
/** 요약에서 연 목록의 한 쪽 */
const PAGE_VMS = 24;
/** 요약에 먼저 보이는 노드 수 */
const SHOWN_NODES = 8;
/** 한 줄로 줄인 네트워크의 VM 칸 수 */
const SQUARES = 40;

interface Edge {
  from: string;
  to: string;
  color: string;
  dashed?: boolean;
  /** 로드 밸런서의 선이면 그 열쇠(그것을 강조할 때 함께 강조한다) */
  lb?: string;
}

interface Shared {
  selection: Selection | null;
  related: Set<string> | null;
  onSelect(kind: SelKind, id: string): void;
}

export function PathView({ graph, ...shared }: { graph: Topology } & Shared) {
  const { t } = useTranslation();
  const bands = useMemo(() => pathBands(graph), [graph]);
  const vms = useMemo(() => vmsByNetwork(graph), [graph]);
  const inside = useMemo(() => insides(graph), [graph]);
  const nets = useMemo(() => new Map(graph.networks.map((n) => [n.id, n])), [graph]);
  /** "web의 로드 밸런서 · r1 경유" — 두 네트워크 사이의 길 */
  const via = (a: string, b: string) => {
    const router = routerBetween(graph, a, b);
    return router && t("topology.path.via", { router: router.name });
  };
  const floating = useMemo(
    () =>
      new Map(graph.floating_ips.flatMap((f) => (f.vm && f.address ? [[f.vm, f.address]] : []))),
    [graph],
  );
  const many = isMany(graph);
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const toggle = (id: string) =>
    setOpen((was) => {
      const next = new Set(was);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  /** 줄인 줄 안의 것을 골랐으면(찾기·확인할 것에서) 그 네트워크를 펼친다 */
  const holdsSelection = (id: string) => {
    const sel = shared.selection;
    if (sel?.kind === "lb") {
      const { lbs, incoming } = inside.get(id)!;
      return [...lbs, ...incoming].some((l) => l.id === sel.id);
    }
    return sel?.kind === "vm" && (vms.get(id) ?? []).some((v) => v.id === sel.id);
  };
  const isOpen = (id: string) => !many || open.has(id) || holdsSelection(id);

  const edges: Edge[] = [];
  bands.forEach((band) => {
    const outside = outsideKey(band.outside);
    const color = band.outside.kind === "provider" ? "var(--chart-2)" : "var(--muted-foreground)";
    for (const { router, networks } of band.groups) {
      if (router) {
        const dashed = band.outside.kind === "none";
        edges.push({ from: outside, to: keyOf("router", router.id), color, dashed });
        for (const id of router.interfaces) {
          edges.push({
            from: keyOf("router", router.id),
            to: keyOf("network", id),
            color: "var(--brand)",
          });
        }
      } else if (band.outside.kind !== "isolated") {
        for (const n of networks) edges.push({ from: outside, to: keyOf("network", n.id), color });
      }
    }
  });
  for (const [id, { groups, away }] of inside) {
    if (!isOpen(id)) continue;
    const add = (from: string, to: string, lb: TopoLb) =>
      edges.push({ from, to, color: LB_COLOR, lb: keyOf("lb", lb.id) });
    for (const g of groups) {
      for (const lb of g.lbs) {
        // 다른 네트워크의 로드 밸런서는 바로 잇지 않는다: 길은 라우터를 거친다(그 길은 고르면 강조된다)
        add(lb.network === id ? keyOf("lb", lb.id) : refKey(id, lb), groupKey(id, g), lb);
      }
    }
    for (const a of away) {
      for (const lb of a.lbs) add(keyOf("lb", lb.id), awayKey(id, a), lb);
    }
  }
  const lit = (key: string) => !!shared.related?.has(key);
  const litEdge = (e: Edge) => (e.lb ? lit(e.lb) : lit(e.from) && lit(e.to));

  return (
    <div className="@container">
      <Wires edges={edges} lit={litEdge}>
        <div
          aria-hidden
          className="hidden pb-3 text-xs font-medium text-muted-foreground @min-[760px]:flex"
        >
          <span className="w-36 shrink-0">{t("topology.path.outside")}</span>
          <span className="ml-14 w-40 shrink-0">{t("topology.caption.routers")}</span>
          <span className="ml-14">{t("topology.networkFilter")}</span>
        </div>
        <ul aria-label={t("topology.pictureLabel")} className="flex flex-col gap-6">
          {bands.map((band) => (
            <li
              key={outsideKey(band.outside)}
              className="flex flex-col gap-3 @min-[760px]:flex-row @min-[760px]:items-center @min-[760px]:gap-14"
            >
              <div className="shrink-0 empty:hidden @min-[760px]:w-36 @min-[760px]:empty:block">
                <OutsideBox outside={band.outside} dataKey={outsideKey(band.outside)} {...shared} />
              </div>
              <ul className="flex min-w-0 flex-1 flex-col gap-4">
                {band.groups.map(({ router, networks }) => (
                  <li
                    key={router?.id ?? "direct"}
                    className="flex flex-col gap-3 @min-[760px]:flex-row @min-[760px]:items-center @min-[760px]:gap-14"
                  >
                    <div className="shrink-0 empty:hidden @min-[760px]:w-40 @min-[760px]:empty:block">
                      {router && (
                        <Card
                          dataKey={keyOf("router", router.id)}
                          icon={<KIND_ICON.router className="text-brand" />}
                          title={router.name}
                          text={
                            router.gateway.state === "no-candidate"
                              ? gatewayText(t, router.gateway)
                              : t("topology.v.nets", { count: router.interfaces.length })
                          }
                          selected={is(shared.selection, "router", router.id)}
                          lit={lit(keyOf("router", router.id))}
                          onSelect={() => shared.onSelect("router", router.id)}
                          className={
                            router.gateway.state === "no-candidate" ? "border-danger" : undefined
                          }
                        />
                      )}
                    </div>
                    <ul className="flex min-w-0 flex-1 flex-col gap-3">
                      {networks.map((n) => (
                        <li key={n.id} className="min-w-0">
                          {isOpen(n.id) ? (
                            <NetworkBlock
                              net={n}
                              inside={inside.get(n.id)!}
                              nameOf={(id) => nets.get(id)?.name ?? ""}
                              via={(id) => via(n.id, id)}
                              floating={floating}
                              onFold={many ? () => toggle(n.id) : undefined}
                              {...shared}
                            />
                          ) : (
                            <NetworkLine
                              net={n}
                              inside={inside.get(n.id)!}
                              vms={vms.get(n.id) ?? []}
                              onOpen={() => toggle(n.id)}
                              {...shared}
                            />
                          )}
                        </li>
                      ))}
                    </ul>
                  </li>
                ))}
              </ul>
            </li>
          ))}
        </ul>
      </Wires>
    </div>
  );
}

const is = (sel: Selection | null, kind: SelKind, id: string) =>
  sel?.kind === kind && sel.id === id;
const outsideKey = (o: Outside) =>
  o.kind === "provider" ? keyOf("external", o.net.id) : keyOf("outside", o.kind);
/** 상자 안의 단추를 상자 전체로 넓힌다. 상자는 `relative`, 그 위에서 따로 눌리는 것도 `relative`다. */
const STRETCH = "after:absolute after:inset-0";
const groupKey = (network: string, g: TargetGroup) => `group:${network}:${g.key}`;
const downOf = (members: Member[]) => new Set(members.filter(isDown).map((m) => m.vm));
const awayKey = (network: string, a: Away) => `away:${network}:${a.net.id}`;
/** 다른 네트워크에 있는 로드 밸런서를 가리키는 카드 */
const refKey = (network: string, lb: TopoLb) => `ref:${network}:${lb.id}`;

function OutsideBox({
  outside,
  dataKey,
  selection,
  related,
  onSelect,
}: { outside: Outside; dataKey: string } & Shared) {
  const { t } = useTranslation();
  if (outside.kind === "isolated") return null;
  if (outside.kind === "provider") {
    const { net } = outside;
    return (
      <Card
        dataKey={dataKey}
        icon={<KIND_ICON.outside style={{ color: "var(--chart-2)" }} />}
        title={net.name}
        text={networkDetail(net) ?? t("topology.kind.provider")}
        selected={is(selection, "external", net.id)}
        lit={!!related?.has(dataKey)}
        onSelect={() => onSelect("external", net.id)}
      />
    );
  }
  const selected = is(selection, "outside", outside.kind);
  return (
    <button
      type="button"
      data-key={dataKey}
      aria-pressed={selected}
      onClick={() => onSelect("outside", outside.kind)}
      className={cn(
        "w-full rounded-lg border px-3 py-3 text-center text-xs text-muted-foreground transition-colors outline-none hover:border-foreground/40 focus-visible:ring-2 focus-visible:ring-ring",
        outside.kind === "none" && "border-dashed",
        related?.has(dataKey) && cn(LIT, "text-foreground"),
        selected && "ring-2 ring-brand",
      )}
    >
      {t(`topology.path.${outside.kind}`)}
    </button>
  );
}

function NetworkBlock({
  net,
  inside: { lbs, incoming, groups, away, direct },
  nameOf,
  via,
  floating,
  onFold,
  selection,
  related,
  onSelect,
}: {
  net: TopoNetwork;
  inside: Inside;
  nameOf(network: string): string;
  /** 이 네트워크와 `network`를 잇는 라우터("r1 경유") */
  via(network: string): string | undefined;
  floating: Map<string, string>;
  onFold?: () => void;
} & Shared) {
  const { t } = useTranslation();
  const key = keyOf("network", net.id);
  const lit = (k: string) => !!related?.has(k);
  const selected = is(selection, "network", net.id);
  const list = (vms: TopoVm[], members: Member[] = []) => (
    <VmList
      vms={vms}
      pinned={selection?.kind === "vm" ? selection.id : undefined}
      down={downOf(members)}
      card={(vm) => (
        <VmCard
          vm={vm}
          network={net.id}
          floating={floating.get(vm.id)}
          down={downOf(members).has(vm.id)}
          selected={is(selection, "vm", vm.id)}
          lit={lit(keyOf("vm", vm.id))}
          onSelect={() => onSelect("vm", vm.id)}
        />
      )}
    />
  );
  return (
    <section
      data-key={key}
      aria-label={net.name}
      className={cn(
        "@container/net relative rounded-xl border p-3 transition-colors hover:border-brand",
        lit(key) ? "border-brand bg-brand/10" : "border-brand/40 bg-brand/5",
        selected && "ring-2 ring-brand",
      )}
    >
      <div className="flex items-center gap-2">
        <button
          type="button"
          aria-pressed={selected}
          onClick={() => onSelect("network", net.id)}
          className={cn(
            "flex min-w-0 flex-1 items-center gap-2 rounded text-left outline-none focus-visible:ring-2 focus-visible:ring-ring",
            STRETCH,
          )}
        >
          <KIND_ICON.network aria-hidden className="size-4 shrink-0 text-brand" />
          <span className="truncate font-medium">{net.name}</span>
          <span className="truncate text-xs text-muted-foreground tabular-nums">
            {networkText(t, net)}
          </span>
        </button>
        {onFold && (
          <Button variant="ghost" size="sm" className="relative" onClick={onFold}>
            <ChevronDown aria-hidden />
            {t("topology.v.collapse")}
          </Button>
        )}
      </div>
      {net.migration && (
        <p className="pt-1 text-xs text-info-fg">
          {t("topology.migrating", { moved: net.migration.moved, total: net.migration.total })}
        </p>
      )}
      {lbs.length + incoming.length > 0 && (
        <div className="flex flex-col gap-3 pt-3 @min-[420px]/net:flex-row @min-[420px]/net:items-center @min-[420px]/net:gap-12">
          <ul className="flex min-w-0 flex-1 flex-col gap-3">
            {lbs.map((lb) => (
              <li key={lb.id}>
                <Card
                  dataKey={keyOf("lb", lb.id)}
                  icon={<KIND_ICON.lb style={{ color: LB_COLOR }} />}
                  title={lb.name}
                  text={vipText(lb)}
                  selected={is(selection, "lb", lb.id)}
                  lit={lit(keyOf("lb", lb.id))}
                  onSelect={() => onSelect("lb", lb.id)}
                  className={lb.members.some(isDown) ? "border-danger" : undefined}
                />
              </li>
            ))}
            {incoming.map((lb) => (
              <li key={lb.id}>
                <Card
                  dataKey={refKey(net.id, lb)}
                  icon={<KIND_ICON.lb style={{ color: LB_COLOR }} />}
                  title={lb.name}
                  text={[t("topology.path.lbIn", { network: nameOf(lb.network) }), via(lb.network)]
                    .filter(Boolean)
                    .join(" · ")}
                  selected={is(selection, "lb", lb.id)}
                  lit={lit(keyOf("lb", lb.id))}
                  onSelect={() => onSelect("lb", lb.id)}
                  className="border-dashed"
                />
              </li>
            ))}
          </ul>
          <ul className="flex min-w-0 flex-1 flex-col gap-3">
            {groups.map((g) => (
              <li
                key={g.key}
                data-key={groupKey(net.id, g)}
                className="rounded-lg border bg-card p-2"
                style={{
                  borderColor: g.lbs.some((l) => lit(keyOf("lb", l.id)))
                    ? LB_COLOR
                    : `color-mix(in oklab, ${LB_COLOR} 45%, transparent)`,
                }}
              >
                <p
                  className={cn(
                    "px-1 pb-1.5 text-xs",
                    g.members.some(isDown) ? "font-medium text-danger-fg" : "text-muted-foreground",
                  )}
                >
                  {membersText(t, g.members)}
                </p>
                {g.vms.length > 0 && list(g.vms, g.members)}
                {g.others.map((m, i) => (
                  <p
                    key={m.ip ?? i}
                    className="px-1 pt-1 text-xs text-muted-foreground tabular-nums"
                  >
                    {m.ip ?? t(`topology.path.${m.vm ? "filteredTarget" : "hiddenTarget"}`)}
                  </p>
                ))}
              </li>
            ))}
            {away.map((a) => (
              <li key={a.net.id}>
                <Card
                  dataKey={awayKey(net.id, a)}
                  icon={<KIND_ICON.network className="text-brand" />}
                  title={t("topology.path.away", { network: a.net.name })}
                  text={[membersText(t, a.members), via(a.net.id)].filter(Boolean).join(" · ")}
                  selected={false}
                  lit={a.lbs.some((l) => lit(keyOf("lb", l.id)))}
                  onSelect={() => onSelect("network", a.net.id)}
                  className={cn("border-dashed", a.members.some(isDown) && "border-danger")}
                />
              </li>
            ))}
          </ul>
        </div>
      )}
      {direct.length > 0 && (
        <div className="pt-3">
          {lbs.length + incoming.length > 0 && (
            <p className="pb-1.5 text-xs text-muted-foreground">{t("topology.path.direct")}</p>
          )}
          {list(direct)}
        </div>
      )}
      {lbs.length + incoming.length === 0 && direct.length === 0 && (
        <p className="pt-2 text-xs text-muted-foreground">{t("topology.path.noVms")}</p>
      )}
    </section>
  );
}

interface VmListProps {
  vms: TopoVm[];
  pinned?: string;
  /** 응답하지 않는 대상 */
  down: ReadonlySet<string | undefined>;
  card(vm: TopoVm): React.ReactNode;
}

function VmCards({ vms, card }: Pick<VmListProps, "vms" | "card">) {
  return (
    <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,13rem),1fr))] gap-2">
      {vms.map((vm) => (
        <li key={vm.id} className="min-w-0">
          {card(vm)}
        </li>
      ))}
    </ul>
  );
}

/** VM 카드들. 많으면 앞의 몇 대와 "더 보기"(고른 VM은 접혀 있어도 보인다), 아주 많으면 요약. */
function VmList(props: VmListProps) {
  const { vms, pinned, card } = props;
  const { t } = useTranslation();
  const [all, setAll] = useState(false);
  if (vms.length > SUMMARY_VMS) return <VmSummary {...props} />;
  const shown = all ? vms : vms.filter((v, i) => i < SHOWN_VMS || v.id === pinned);
  return (
    <>
      <VmCards vms={shown} card={card} />
      {vms.length > SHOWN_VMS && (
        <Button variant="ghost" size="sm" className="relative mt-1" onClick={() => setAll(!all)}>
          {all ? t("topology.v.fold") : t("topology.v.more", { count: vms.length - shown.length })}
        </Button>
      )}
    </>
  );
}

/**
 * VM이 많은 묶음: 상태마다의 수, 확인할 VM(실패·응답 없는 대상·고른 것)의 카드, 노드마다의 막대. 노드를 누르면 그 노드의 VM을 쪽으로
 * 나눠 보인다 — 몇천 대여도 그림의 크기가 같다.
 */
function VmSummary({ vms, pinned, down, card }: VmListProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState<string | null>(null);
  const [page, setPage] = useState(0);
  const [every, setEvery] = useState(false);
  const nodes = useMemo(() => byNode(vms), [vms]);
  const most = Math.max(...nodes.map((n) => n.vms.length));
  const troubled = vms.filter((v) => v.power === "failed" || down.has(v.id));
  const cards = troubled.slice(0, SHOWN_VMS);
  const picked = vms.find((v) => v.id === pinned);
  if (picked && !cards.includes(picked)) cards.unshift(picked);
  const rest = troubled.filter((v) => !cards.includes(v)).length;
  const counts = countPower(vms);
  return (
    <div className="flex flex-col gap-2">
      <p className="flex flex-wrap gap-x-3 px-1 text-xs text-muted-foreground tabular-nums">
        <span className="font-medium text-foreground">
          {t("topology.v.vms", { count: vms.length })}
        </span>
        {STATES.filter((s) => counts[s] > 0).map((s) => (
          <span key={s} className="flex items-center gap-1">
            <span aria-hidden className={cn("size-2 rounded-[2px] bg-current", SQUARE[s])} />
            <span className={s === "failed" ? "font-medium text-danger-fg" : undefined}>
              {t(`topology.state.${s}`)} {counts[s]}
            </span>
          </span>
        ))}
      </p>
      {cards.length > 0 && <VmCards vms={cards} card={card} />}
      {rest > 0 && (
        <p className="px-1 text-xs text-danger-fg">
          {t("topology.path.troubledRest", { count: rest })}
        </p>
      )}
      <ul aria-label={t("topology.path.byNode")} className="flex flex-col">
        {nodes.slice(0, every ? undefined : SHOWN_NODES).map((n) => {
          const on = open === n.node;
          const pages = Math.ceil(n.vms.length / PAGE_VMS);
          // 보는 사이에 VM이 줄면 마지막 쪽으로
          const at = Math.min(page, pages - 1);
          const from = at * PAGE_VMS;
          return (
            <li key={n.node}>
              <button
                type="button"
                aria-expanded={on}
                onClick={() => {
                  setOpen(on ? null : n.node);
                  setPage(0);
                }}
                className="relative flex w-full items-center gap-2 rounded px-1 py-1 text-left text-xs outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <ChevronRight
                  aria-hidden
                  className={cn("size-3.5 shrink-0 text-muted-foreground", on && "rotate-90")}
                />
                <span className="w-24 shrink-0 truncate" title={n.node || undefined}>
                  {n.node || t("topology.path.noNode")}
                </span>
                <span aria-hidden className="flex h-2.5 min-w-0 flex-1 gap-px">
                  {STATES.filter((s) => n.counts[s] > 0).map((s) => (
                    <span
                      key={s}
                      className={cn("rounded-[2px] bg-current", SQUARE[s])}
                      style={{ width: `${(n.counts[s] / most) * 100}%` }}
                    />
                  ))}
                </span>
                <span className="whitespace-nowrap text-muted-foreground tabular-nums">
                  {t("topology.v.vms", { count: n.vms.length })}
                </span>
              </button>
              {on && (
                <div className="flex flex-col gap-2 py-2 pl-5">
                  <VmCards vms={n.vms.slice(from, from + PAGE_VMS)} card={card} />
                  {pages > 1 && (
                    <div className="relative flex items-center gap-2 text-xs text-muted-foreground tabular-nums">
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={at === 0}
                        onClick={() => setPage(at - 1)}
                      >
                        {t("topology.path.previous")}
                      </Button>
                      <span>
                        {from + 1}–{Math.min(from + PAGE_VMS, n.vms.length)} / {n.vms.length}
                      </span>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={at >= pages - 1}
                        onClick={() => setPage(at + 1)}
                      >
                        {t("topology.path.next")}
                      </Button>
                    </div>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ul>
      {nodes.length > SHOWN_NODES && (
        <Button
          variant="ghost"
          size="sm"
          className="relative self-start"
          onClick={() => setEvery(!every)}
        >
          {every
            ? t("topology.v.fold")
            : t("topology.path.moreNodes", { count: nodes.length - SHOWN_NODES })}
        </Button>
      )}
    </div>
  );
}

/** 네트워크가 많을 때의 한 줄: 이름, 로드 밸런서 수, VM마다 한 칸, 문제가 있는 것만 이름 */
function NetworkLine({
  net,
  inside: { lbs, incoming },
  vms,
  onOpen,
  selection,
  related,
  onSelect,
}: { net: TopoNetwork; inside: Inside; vms: TopoVm[]; onOpen(): void } & Shared) {
  const { t } = useTranslation();
  const key = keyOf("network", net.id);
  const failed = vms.filter((v) => v.power === "failed");
  const down = lbs.filter((l) => l.members.some(isDown));
  const selected = is(selection, "network", net.id);
  const squares = [...failed, ...vms.filter((v) => v.power !== "failed")].slice(0, SQUARES);
  const problems = [
    ...failed.map((v) => [v.id, t("topology.path.failed", { name: v.name })] as const),
    ...down.map((l) => [l.id, `${l.name} · ${healthText(t, l)}`] as const),
  ];
  return (
    <div
      data-key={key}
      className={cn(
        "relative flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border bg-card px-3 py-1.5 transition-colors hover:border-brand",
        related?.has(key) && LIT,
        problems.length > 0 && "border-danger bg-danger-soft",
        selected && "ring-2 ring-brand",
      )}
    >
      <button
        type="button"
        aria-pressed={selected}
        onClick={() => onSelect("network", net.id)}
        className={cn(
          "flex min-w-0 items-baseline gap-2 rounded text-left outline-none focus-visible:ring-2 focus-visible:ring-ring",
          STRETCH,
        )}
      >
        <span className="truncate text-sm font-medium">{net.name}</span>
        <span className="truncate text-xs text-muted-foreground tabular-nums">
          {networkDetail(net) ?? t(`topology.kind.${net.kind}`)}
        </span>
      </button>
      {lbs.length > 0 && (
        <span
          className="flex items-center gap-1 text-xs"
          title={t("topology.v.lbs", { count: lbs.length })}
        >
          <KIND_ICON.lb aria-hidden className="size-3.5" style={{ color: LB_COLOR }} />
          <span aria-hidden>{lbs.length}</span>
          <span className="sr-only">{t("topology.v.lbs", { count: lbs.length })}</span>
        </span>
      )}
      {incoming.length > 0 && (
        <span className="max-w-48 truncate text-xs text-muted-foreground">
          {t("topology.path.targetOf", { name: incoming.map((l) => l.name).join(", ") })}
        </span>
      )}
      <span aria-hidden className="flex min-w-0 flex-1 flex-wrap gap-[3px]">
        {squares.map((v) => (
          <span
            key={v.id}
            className={cn("h-3 w-2 rounded-[2px] bg-current", SQUARE[powerGroup(v.power)])}
          />
        ))}
        {vms.length > SQUARES && (
          <span className="text-[11px] leading-3 text-muted-foreground tabular-nums">
            +{vms.length - SQUARES}
          </span>
        )}
      </span>
      {problems.slice(0, 2).map(([id, text]) => (
        <span key={id} className="text-xs font-medium text-danger-fg">
          {text}
        </span>
      ))}
      <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums">
        {t("topology.v.vms", { count: vms.length })}
      </span>
      <Button
        variant="ghost"
        size="sm"
        className="relative"
        aria-label={t("topology.path.expand", { name: net.name })}
        onClick={onOpen}
      >
        <ChevronRight aria-hidden />
      </Button>
    </div>
  );
}

const STATES: PowerGroup[] = ["failed", "busy", "running", "stopped"];
const SQUARE = {
  running: "text-success/70",
  stopped: "text-muted-foreground/40",
  failed: "text-danger",
  busy: "text-info",
} as const;

/** 카드 뒤의 선. `from`의 오른쪽에서 `to`의 왼쪽으로 꺾어 잇는다 — 옆으로 놓이지 않은(좁은 화면) 짝은 그리지 않는다. */
function Wires({
  edges,
  lit,
  children,
}: {
  edges: Edge[];
  lit(e: Edge): boolean;
  children: React.ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [spots, setSpots] = useState<Map<string, DOMRect>>(new Map());
  useLayoutEffect(() => {
    const el = box.current!;
    const measure = () => {
      const base = el.getBoundingClientRect();
      const next = new Map<string, DOMRect>();
      for (const node of el.querySelectorAll<HTMLElement>("[data-key]")) {
        const r = node.getBoundingClientRect();
        next.set(node.dataset.key!, new DOMRect(r.x - base.x, r.y - base.y, r.width, r.height));
      }
      setSpots((was) => (same(was, next) ? was : next));
    };
    measure();
    const seen = new ResizeObserver(measure);
    seen.observe(el);
    return () => seen.disconnect();
  }, [children]);
  // 강조한 선을 나중에 그려 위에 오게 한다
  const drawn = edges.map((e) => ({ e, on: lit(e) })).sort((a, b) => Number(a.on) - Number(b.on));
  return (
    <div ref={box} className="relative">
      <svg aria-hidden className="pointer-events-none absolute inset-0 size-full overflow-visible">
        {drawn.map(({ e, on }) => {
          const a = spots.get(e.from);
          const b = spots.get(e.to);
          if (!a || !b || b.x - a.right < 16) return <Fragment key={`${e.from}>${e.to}`} />;
          const y1 = a.y + a.height / 2;
          const y2 = b.y + b.height / 2;
          const mid = a.right + 24;
          return (
            <g key={`${e.from}>${e.to}`} fill={e.color} stroke={e.color}>
              <path
                d={`M${a.right} ${y1}H${mid}V${y2}H${b.x - 6}`}
                fill="none"
                strokeWidth={on ? 3.5 : 1.75}
                strokeDasharray={e.dashed ? "5 4" : undefined}
              />
              {!e.dashed && <path d={`M${b.x} ${y2}l-8 -4.5v9z`} stroke="none" />}
            </g>
          );
        })}
      </svg>
      <div className="relative">{children}</div>
    </div>
  );
}

function same(a: Map<string, DOMRect>, b: Map<string, DOMRect>): boolean {
  if (a.size !== b.size) return false;
  for (const [key, r] of a) {
    const s = b.get(key);
    if (!s || s.x !== r.x || s.y !== r.y || s.width !== r.width || s.height !== r.height)
      return false;
  }
  return true;
}
