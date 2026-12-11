import type { TFunction } from "i18next";
import { cn } from "cn";
import {
  ChevronRight,
  Copy,
  Database,
  Ellipsis,
  Folder as FolderIcon,
  FolderOpen,
  FolderPlus,
  Globe,
  LayoutGrid,
  ListFilter,
  Monitor,
  Network,
  Plus,
  Route,
  Scale,
  Server,
  ServerCog,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Folder, FolderKind, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { EmptyState } from "@/components/EmptyState";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { MoveButton } from "@/folders/MoveButton";
import { MoveDialog, type MoveItem } from "@/folders/MoveDialog";
import { useContents, useFolderGrantCounts, useSeesNodes } from "@/inventory/api";
import { endDrag, startDrag } from "@/inventory/InventoryTree";
import {
  ancestors,
  type Chip,
  CHIPS,
  chipsOf,
  CLUSTER,
  countOf,
  type FolderCounts,
  type InventoryItem,
  type Inventory,
  ITEM_KINDS,
  type ItemKind,
  itemKind,
  kindRoot,
  memberKind,
  nodeKind,
  pathOf,
  rootKind,
  TREE_KINDS,
  visibleFolder,
} from "@/inventory/model";
import { PermissionsSheet } from "@/permissions/PermissionsSheet";
import { formatBytes, formatMib } from "@/lib/format";
import { PHASE_TONE } from "@/vms/VmPhaseBadge";

type Row =
  | { type: "folder"; id: string; name: string; folder: Folder }
  | { type: "item"; id: string; name: string; item: InventoryItem };

export const KIND_ICON = {
  vm: Monitor,
  template: Copy,
  network: Network,
  router: Route,
  "floating-ip": Globe,
  "load-balancer": Scale,
  "storage-pool": Database,
  node: Server,
  "node-group": ServerCog,
} satisfies Record<ItemKind, unknown>;

/** 노드 상태(인벤토리 요약 `state`, 계획 101)의 칩 색 */
const NODE_TONE = {
  online: "success",
  offline: "danger",
  maintenance: "warning",
  witness: "neutral",
} as const;

/** 폴더 종류 아이콘(공간은 격자·브랜드 색, 종류 폴더는 폴더 — 설계 §9) */
export function FolderGlyph({ kind, className }: { kind: FolderKind; className?: string }) {
  return kind === "workspace" ? (
    <LayoutGrid className={cn("size-4 shrink-0 text-brand", className)} aria-hidden />
  ) : (
    <FolderIcon className={cn("size-4 shrink-0 text-muted-foreground", className)} aria-hidden />
  );
}

/** 폴더 종류의 이름(공간 · VM 폴더 …) */
export function folderKindLabel(t: (key: string) => string, kind: FolderKind) {
  return t(`inventory.folderKind.${kind}`);
}

/** 자원 줄의 상태·요약 */
function Summary({ item, nodeName }: { item: InventoryItem; nodeName(id: string): string }) {
  const { t } = useTranslation();
  const s = item.summary;
  const kind = itemKind(item);
  const parts: string[] = [];
  switch (kind) {
    case "vm":
    case "template":
      if (s.node && kind === "vm") {
        parts.push(nodeName(s.node));
      }
      if (s.vcpus) {
        parts.push(`${s.vcpus} vCPU`);
      }
      if (s.memory_mib) {
        parts.push(formatMib(s.memory_mib));
      }
      break;
    case "network":
      parts.push(...[s.type, s.cidr].filter((x): x is string => Boolean(x)));
      break;
    case "storage-pool":
      if (s.type) {
        parts.push(s.type);
      }
      if (s.capacity_bytes) {
        parts.push(`${formatBytes(s.used_bytes ?? 0)} / ${formatBytes(s.capacity_bytes)}`);
      }
      break;
    case "node":
      if (s.vcpus) {
        parts.push(t("inventory.cpus", { count: s.vcpus }));
      }
      if (s.memory_mib) {
        parts.push(formatMib(s.memory_mib));
      }
      break;
    case "node-group":
      parts.push(t("inventory.members", { count: s.members ?? 0 }));
      break;
    default:
      parts.push(...[s.address, s.network].filter((x): x is string => Boolean(x)));
  }
  return (
    <span className="flex min-w-0 items-center gap-2">
      {kind === "vm" && s.phase && (
        <StatusChip tone={PHASE_TONE[s.phase as Vm["status"]["phase"]]}>
          {t(`vms.phase.${s.phase}`)}
        </StatusChip>
      )}
      {kind === "node" && s.state && s.state in NODE_TONE && (
        <StatusChip tone={NODE_TONE[s.state as keyof typeof NODE_TONE]}>
          {t(`inventory.nodeState.${s.state}`)}
        </StatusChip>
      )}
      <span className="truncate text-muted-foreground">{parts.join(" · ")}</span>
    </span>
  );
}

/** 하위 폴더의 요약: 종류별 하위 포함 수 */
function folderSummary(t: TFunction, counts: FolderCounts | undefined) {
  return ITEM_KINDS.map((k) => [k, countOf(counts?.subtree, [k])] as const)
    .filter(([, n]) => n > 0)
    .map(([k, n]) => t(`inventory.countOf.${k}`, { count: n }))
    .join(" · ");
}

/** `?folder=` 주소(지금 거르기 칩·탭은 남긴다) */
export function folderHref(id: string, params: URLSearchParams) {
  const next = new URLSearchParams(params);
  if (id === CLUSTER) {
    next.delete("folder");
  } else {
    next.set("folder", id);
  }
  for (const key of ["q", "type", "hl"]) {
    next.delete(key);
  }
  return `/inventory?${next.toString()}`;
}

/**
 * 가운데 칸(설계 §4.3): 이동 경로·이름·종류·동작, 요약 줄, 종류 칩·하위 포함·찾기, 하위 폴더가 먼저인 표(서버 페이지). 행을
 * 끌어 왼쪽 트리에 놓거나 골라서 "옮기기…". 클러스터(루트)는 묶음 넷을 보인다.
 */
export function ContentsPane({
  inv,
  counts,
  selected,
  params,
  setParam,
  actions,
  menu,
}: {
  inv: Inventory;
  counts: Record<string, FolderCounts> | undefined;
  selected: string;
  params: URLSearchParams;
  setParam(key: string, value: string | null): void;
  /** 머리 단추(자원 추가·새 폴더) */
  actions: React.ReactNode;
  /** ⋯ 메뉴 항목(없으면 메뉴가 없다) */
  menu: React.ReactNode;
}) {
  const { t } = useTranslation();
  const folder = inv.byId.get(selected);
  const kind = nodeKind(inv, selected);
  const chain = ancestors(inv, selected);
  const section = chain[0]?.spec.kind ?? rootKind(selected);
  const title =
    selected === CLUSTER
      ? t("inventory.cluster")
      : (folder?.spec.name ?? t(`inventory.section.${rootKind(selected)}`));

  return (
    <section aria-labelledby="inventory-folder-title" className="flex min-w-0 flex-col gap-3">
      <nav aria-label={t("inventory.path")} className="flex min-w-0 items-center gap-1 text-sm">
        {selected !== CLUSTER && section && (
          <Link
            to={folderHref(kindRoot(section), params)}
            className="flex shrink-0 items-center gap-1 text-muted-foreground hover:text-foreground"
          >
            {section === "workspace" && <LayoutGrid className="size-4 text-brand" aria-hidden />}
            {t(`inventory.section.${section}`)}
          </Link>
        )}
        {chain.slice(0, -1).map((f) => (
          <span key={f.id} className="flex min-w-0 items-center gap-1">
            <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            <Link
              to={folderHref(f.id, params)}
              className="truncate text-muted-foreground hover:text-foreground"
            >
              {f.spec.name}
            </Link>
          </span>
        ))}
        {folder && (
          <span className="flex min-w-0 items-center gap-1">
            <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            <span aria-current="page" className="truncate font-medium">
              {folder.spec.name}
            </span>
          </span>
        )}
      </nav>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <h2
            id="inventory-folder-title"
            className="truncate text-xl font-semibold tracking-[-0.01em]"
          >
            {title}
          </h2>
          {folder && (
            <span
              className={cn(
                "shrink-0 rounded-md px-1.5 py-0.5 text-xs font-medium",
                folder.spec.kind === "workspace"
                  ? "bg-brand-soft text-brand-fg"
                  : "bg-muted text-muted-foreground",
              )}
            >
              {folderKindLabel(t, folder.spec.kind)}
            </span>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {actions}
          {menu && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="icon" aria-label={t("inventory.moreActions")}>
                  <Ellipsis />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">{menu}</DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      </div>
      {selected === CLUSTER ? (
        <ClusterSections counts={counts} params={params} />
      ) : (
        <Contents
          key={selected}
          inv={inv}
          id={selected}
          kind={kind}
          counts={counts}
          params={params}
          setParam={setParam}
        />
      )}
    </section>
  );
}

/** 클러스터(루트): 묶음 넷과 그 수 */
function ClusterSections({
  counts,
  params,
}: {
  counts: Record<string, FolderCounts> | undefined;
  params: URLSearchParams;
}) {
  const { t } = useTranslation();
  const seesNodes = useSeesNodes();
  return (
    <>
      <p className="text-sm text-muted-foreground">{t("inventory.clusterHint")}</p>
      <ul className="grid gap-2 sm:grid-cols-2">
        {TREE_KINDS.map((kind) => {
          const id = kindRoot(kind);
          const c = counts?.[id];
          const folders = c?.subtree.folder ?? 0;
          // 빈 묶음(폴더도 자원도 없음)은 트리처럼 감춘다. 개수를 받기 전에는 모두 보인다.
          if (
            counts &&
            folders === 0 &&
            countOf(c?.subtree, ITEM_KINDS) === 0 &&
            !(kind === "host" && seesNodes)
          ) {
            return null;
          }
          return (
            <li key={kind}>
              <Link
                to={folderHref(id, params)}
                className="flex flex-col gap-1 rounded-lg border bg-card px-4 py-3 hover:bg-muted"
              >
                <span className="flex items-center gap-2 font-medium">
                  <FolderGlyph kind={kind} />
                  {t(`inventory.section.${kind}`)}
                </span>
                <span className="text-sm text-muted-foreground">
                  {[t("inventory.countOf.folder", { count: folders }), folderSummary(t, c)]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </Link>
            </li>
          );
        })}
      </ul>
    </>
  );
}

function useDebounced(value: string, ms: number) {
  const [out, setOut] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setOut(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return out;
}

/** 한 폴더(또는 종류 묶음)의 내용 표 */
function Contents({
  inv,
  id,
  kind,
  counts,
  params,
  setParam,
}: {
  inv: Inventory;
  id: string;
  kind: FolderKind | null;
  counts: Record<string, FolderCounts> | undefined;
  params: URLSearchParams;
  setParam(key: string, value: string | null): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const deep = params.get("deep") === "1";
  const chips = chipsOf(kind);
  const chip = chips.find((c) => c === params.get("type")) ?? null;
  const [text, setText] = useState(params.get("q") ?? "");
  const q = useDebounced(text.trim(), 300);
  useEffect(() => {
    if (q !== (params.get("q") ?? "")) {
      setParam("q", q || null);
    }
  }, [q, params, setParam]);
  const contents = useContents({
    id,
    kinds: chip ? CHIPS[chip] : null,
    deep,
    q,
  });
  const [moving, setMoving] = useState<{ items: MoveItem[]; clear(): void } | null>(null);
  const [peek, setPeek] = useState<InventoryItem | null>(null);
  const highlight = params.get("hl");

  const nodeName = useMemo(() => {
    const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
    return (node: string) => names.get(node) ?? "";
  }, [nodes.data]);

  const scope = deep ? "subtree" : "direct";
  const mine = counts?.[id];
  // 이 폴더에 직접 건 권한 수(grant 목록을 읽을 수 있는 사람만 — 설계 §4.3 요약 줄)
  const grantCounts = useFolderGrantCounts(perms.anywhere("permission.modify"));
  const grantsHere = grantCounts.data?.get(id) ?? 0;
  const total = (kinds: readonly ItemKind[]) => countOf(mine?.[scope], kinds);
  const all = total(chips.flatMap((c) => CHIPS[c]));

  const pages = contents.data?.pages;
  const rows: Row[] = useMemo(
    () => [
      ...(pages?.[0]?.folders ?? []).map((f) => ({
        type: "folder" as const,
        id: f.id,
        name: f.spec.name,
        folder: f,
      })),
      ...(pages ?? [])
        .flatMap((p) => p.items)
        .map((item) => ({
          type: "item" as const,
          id: item.id,
          name: item.name,
          item,
        })),
    ],
    [pages],
  );
  const toMove = (row: Row): MoveItem | null =>
    row.type === "item"
      ? {
          kind: memberKind(row.item),
          key: row.item.name,
          id: row.item.id,
          name: row.item.name,
          folder: row.item.folder ?? null,
        }
      : null;
  const movable = (row: Row) => {
    const item = toMove(row);
    return (
      item !== null &&
      perms.has(
        "inventory.move",
        objectTarget(item.kind, { id: item.id, spec: { folder: item.folder } }),
      )
    );
  };

  // 끝에 닿으면 다음 페이지
  const sentinel = useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = contents;
  useEffect(() => {
    const el = sentinel.current;
    if (!el || !hasNextPage || typeof IntersectionObserver === "undefined") {
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting) && !isFetchingNextPage) {
        void fetchNextPage();
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);

  const columns: Column<Row>[] = [
    {
      id: "name",
      header: t("common.name"),
      cell: (row) => {
        if (row.type === "folder") {
          return (
            <Link
              to={folderHref(row.id, params)}
              className="flex min-w-0 items-center gap-2 font-semibold underline-offset-4 hover:underline"
            >
              <FolderGlyph kind={row.folder.spec.kind} />
              <span className="truncate">{row.name}</span>
            </Link>
          );
        }
        const k = itemKind(row.item);
        const Icon = KIND_ICON[k];
        const label = (
          <>
            <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span className="truncate">{row.name}</span>
          </>
        );
        const page =
          row.item.kind === "vm"
            ? `/vms/${encodeURIComponent(row.name)}`
            : row.item.kind === "node"
              ? `/nodes/${encodeURIComponent(row.name)}`
              : // 노드·노드 그룹(계획 101)은 서버의 객체 권한 보기(`/permissions/…/{object}`)가 아직 받지 않는다 — 화면으로 간다
                row.item.kind === "node-group"
                ? "/node-groups"
                : null;
        return page ? (
          <Link
            to={page}
            className="flex min-w-0 items-center gap-2 font-medium underline-offset-4 hover:underline"
          >
            {label}
          </Link>
        ) : (
          <button
            type="button"
            onClick={() => setPeek(row.item)}
            className="flex min-w-0 items-center gap-2 text-left font-medium underline-offset-4 hover:underline"
          >
            {label}
          </button>
        );
      },
    },
    {
      id: "kind",
      header: t("inventory.kind"),
      cell: (row) =>
        row.type === "folder"
          ? folderKindLabel(t, row.folder.spec.kind)
          : t(`inventory.itemKind.${itemKind(row.item)}`),
      priority: 2,
    },
    {
      id: "summary",
      header: t("inventory.summary"),
      cell: (row) =>
        row.type === "folder" ? (
          <span className="text-muted-foreground">{folderSummary(t, counts?.[row.id])}</span>
        ) : (
          <Summary item={row.item} nodeName={nodeName} />
        ),
      priority: 3,
    },
    ...(deep
      ? [
          {
            id: "folder",
            header: t("inventory.folder"),
            cell: (row: Row) =>
              row.type === "item"
                ? // 볼 수 없는 폴더에 든 것은 그 종류의 맨 위로 보인다(트리와 같게)
                  rootKind(visibleFolder(inv, row.item.folder, row.item.kind))
                  ? t("inventory.top")
                  : pathOf(inv, row.item.folder!)
                : "",
            priority: 3 as const,
          },
        ]
      : []),
  ];

  const chipButton = (value: Chip | null, label: string, n: number) => (
    <Button
      key={value ?? "all"}
      size="sm"
      variant={chip === value ? "secondary" : "outline"}
      aria-pressed={chip === value}
      aria-label={`${label} ${n}`}
      className={cn("rounded-full", chip === value && "bg-brand-soft text-brand-fg")}
      onClick={() => setParam("type", value)}
    >
      {label}
      <span className="tabular-nums">{n}</span>
    </Button>
  );

  return (
    <>
      <p className="flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted-foreground">
        {chips.map((c) => {
          const n = countOf(mine?.subtree, CHIPS[c]);
          return n > 0 ? (
            <span key={c}>
              <span className="font-semibold text-foreground tabular-nums">{n}</span>{" "}
              {t(`inventory.chip.${c}`)}
            </span>
          ) : null;
        })}
        {(mine?.direct.folder ?? 0) > 0 && (
          <span>
            <span className="font-semibold text-foreground tabular-nums">
              {mine?.direct.folder}
            </span>{" "}
            {t("inventory.subfolders")}
          </span>
        )}
        {grantsHere > 0 && (
          <span>
            <span className="font-semibold text-foreground tabular-nums">{grantsHere}</span>{" "}
            {t("inventory.grantsHere", { count: grantsHere })}
          </span>
        )}
      </p>
      <div
        role="group"
        aria-label={t("inventory.kindFilter")}
        className="flex flex-wrap items-center gap-1.5"
      >
        {chipButton(null, t("inventory.all"), all)}
        {chips.map((c) => {
          const n = total(CHIPS[c]);
          return n > 0 || chip === c ? chipButton(c, t(`inventory.chip.${c}`), n) : null;
        })}
        <Button
          size="sm"
          variant="outline"
          aria-pressed={deep}
          className={cn("ml-auto rounded-full", deep && "bg-brand-soft text-brand-fg")}
          onClick={() => setParam("deep", deep ? null : "1")}
        >
          <ListFilter />
          {t("inventory.includeSubfolders")}
        </Button>
      </div>
      <Input
        type="search"
        aria-label={t("inventory.searchHere")}
        placeholder={t("inventory.searchHere")}
        value={text}
        onChange={(e) => setText(e.target.value)}
        className="max-w-xs"
      />
      <DataTable
        id="inventory-contents"
        rows={rows}
        columns={columns}
        rowId={(row) => row.id}
        rowName={(row) => row.name}
        query={contents}
        labelledBy="inventory-folder-title"
        columnMenu={false}
        phoneCard={(row) =>
          row.type === "folder" ? (
            <span className="text-sm text-muted-foreground">
              {[folderKindLabel(t, row.folder.spec.kind), folderSummary(t, counts?.[row.id])]
                .filter(Boolean)
                .join(" · ")}
            </span>
          ) : (
            <span className="flex min-w-0 items-center gap-2 text-sm">
              <span className="shrink-0">{t(`inventory.itemKind.${itemKind(row.item)}`)}</span>
              <Summary item={row.item} nodeName={nodeName} />
            </span>
          )
        }
        empty={t("inventory.empty")}
        emptyState={
          <EmptyState
            icon={FolderOpen}
            title={q ? t("inventory.noMatch") : t("inventory.empty")}
            description={q ? undefined : t("inventory.emptyHint")}
          />
        }
        bulk={(chosen, clear) => {
          const first = chosen.length === 1 && chosen[0]!.type === "item" ? chosen[0]!.item : null;
          const one = first && first.kind !== "node" && first.kind !== "node-group" ? first : null;
          return (
            <>
              <MoveButton
                items={chosen}
                allowed={movable}
                onClick={() =>
                  setMoving({
                    items: chosen
                      .filter(movable)
                      .map(toMove)
                      .filter((x): x is MoveItem => x !== null),
                    clear,
                  })
                }
              />
              {one && (
                <Button size="sm" variant="outline" onClick={() => setPeek(one)}>
                  <ShieldCheck />
                  {t("inventory.viewPermissions")}
                </Button>
              )}
            </>
          );
        }}
        rowProps={(row, chosen) => {
          const props: React.HTMLAttributes<HTMLTableRowElement> = {};
          if (row.id === highlight) {
            Object.assign(props, {
              className: "bg-brand-soft",
              "data-highlight": "true",
            });
          }
          if (!movable(row)) {
            return props;
          }
          // 고른 행을 끌면 고른 자원 모두(옮길 수 있는 것), 아니면 그 행 하나
          const dragged = chosen.some((c) => c.id === row.id) ? chosen.filter(movable) : [row];
          return {
            ...props,
            draggable: true,
            "aria-roledescription": t("inventory.draggable"),
            onDragStart: (e) =>
              startDrag(e, {
                items: dragged.map(toMove).filter((x): x is MoveItem => x !== null),
              }),
            onDragEnd: endDrag,
          };
        }}
      />
      <div
        ref={sentinel}
        className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground"
      >
        <span className="hidden md:inline">{t("inventory.dragHint")}</span>
        {hasNextPage && (
          <Button
            size="sm"
            variant="outline"
            disabled={isFetchingNextPage}
            onClick={() => void fetchNextPage()}
          >
            {t("inventory.loadMore")}
          </Button>
        )}
      </div>
      {moving && (
        <MoveDialog items={moving.items} onClose={() => setMoving(null)} onDone={moving.clear} />
      )}
      {peek && (
        <PermissionsSheet
          target={objectTarget(memberKind(peek), { id: peek.id, spec: { folder: peek.folder } })}
          label={peek.name}
          onClose={() => setPeek(null)}
        />
      )}
    </>
  );
}

/** 머리 단추: 자원 추가 · 새 폴더 */
export function HeadActions({
  canAdd,
  canFolder,
  onAdd,
  onFolder,
}: {
  canAdd: boolean;
  canFolder: boolean;
  onAdd(): void;
  onFolder(): void;
}) {
  const { t } = useTranslation();
  return (
    <>
      {canAdd && (
        <Button variant="outline" onClick={onAdd}>
          <Plus />
          {t("inventory.addResources")}
        </Button>
      )}
      {canFolder && (
        <Button variant="outline" onClick={onFolder}>
          <FolderPlus />
          {t("inventory.newFolder")}
        </Button>
      )}
    </>
  );
}
