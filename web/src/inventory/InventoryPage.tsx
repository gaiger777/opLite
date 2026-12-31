import { cn } from "cn";
import { FolderPlus, FolderTree as TreeIcon, LayoutGrid, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import type { FolderKind } from "@/api/types";
import type { MemberKind } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useSideColumn } from "@/components/resize";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { FolderButton } from "@/folders/create/FolderButton";
import {
  DeleteFolderDialog,
  NetworkQuotaDialog,
  QuotaDialog,
  RenameFolderDialog,
} from "@/folders/FolderDialogs";
import { MoveDialog, type MoveItem } from "@/folders/MoveDialog";
import { AddResourcesDialog } from "@/inventory/AddResourcesDialog";
import { useFolderCounts, useFolderGrantCounts, useInventorySearch } from "@/inventory/api";
import { ContentsPane, folderHref, HeadActions, KIND_ICON } from "@/inventory/ContentsPane";
import {
  ConvertFolderDialog,
  MoveFolderDialog,
  TrustFolderDialog,
} from "@/inventory/FolderActions";
import { type DragItems, InventoryTree } from "@/inventory/InventoryTree";
import {
  accepts,
  alreadyThere,
  buildInventory,
  dropRefusal,
  CLUSTER,
  type Inventory,
  itemKind,
  nodeKind,
  nodeTarget,
  pathOf,
  rootKind,
  visibleFolder,
} from "@/inventory/model";
import { hasQuota, type SideTab, SidePanel } from "@/inventory/SidePanel";
import { TRUST_PLACEMENT } from "@/nodes/trust";
import { clusterHas } from "@/storage/san";

/** grant가 직접 걸린 폴더(트리의 방패). `permission.modify`가 어디든 있는 사람만 grant 목록을 읽는다. */
function useShields(enabled: boolean): ReadonlySet<string> {
  const grants = useFolderGrantCounts(enabled);
  return useMemo(() => new Set(grants.data?.keys()), [grants.data]);
}

function useDebounced(value: string, ms: number) {
  const [out, setOut] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setOut(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return out;
}

/** 왼쪽 칸: 찾기(공간 이름 + "자원:" 줄), 트리 */
function TreePane({
  inv,
  selected,
  onSelect,
  onDrop,
  className,
}: {
  inv: Inventory;
  selected: string;
  onSelect(id: string, highlight?: string): void;
  onDrop(id: string, payload: DragItems): void;
  className?: string;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const counts = useFolderCounts();
  const shields = useShields(perms.anywhere("permission.modify"));
  const [query, setQuery] = useState("");
  const q = useDebounced(query.trim(), 250);
  const hits = useInventorySearch(q, { limit: 8 }, [...q].length >= 2);
  const canDrop = (id: string, payload: DragItems) =>
    dropRefusal(t, inv, id, payload.items) ??
    (perms.has("inventory.move", nodeTarget(id))
      ? alreadyThere(t, id, payload.items)
      : t("inventory.reason.denied", {
          name: inv.byId.get(id)?.spec.name ?? t("folders.root"),
        }));

  return (
    <div className={cn("flex min-h-0 flex-col gap-2", className)}>
      <div className="relative">
        <Search
          className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
          aria-hidden
        />
        <Input
          type="search"
          data-list-search
          aria-label={t("inventory.treeSearch")}
          placeholder={t("inventory.treeSearch")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          className="pl-8"
        />
      </div>
      {hits.data && hits.data.length > 0 && [...q].length >= 2 && (
        <ul aria-label={t("inventory.resourceHits")} className="flex flex-col gap-0.5 text-sm">
          {hits.data.map((hit) => {
            const Icon = KIND_ICON[itemKind(hit)];
            const where = visibleFolder(inv, hit.folder);
            return (
              <li key={`${hit.kind}/${hit.id}`}>
                <button
                  type="button"
                  className="flex w-full min-w-0 items-center gap-1.5 rounded-md px-2 py-1 text-left hover:bg-muted"
                  onClick={() => onSelect(where, hit.id)}
                >
                  <Icon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                  <span className="sr-only">{t("inventory.resourceHit")}</span>
                  <span className="truncate font-medium">{hit.name}</span>
                  <span className="ml-auto truncate text-xs text-muted-foreground">
                    {hit.folder_path}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      <InventoryTree
        inv={inv}
        counts={counts.data}
        query={q}
        shields={shields}
        selected={selected}
        label={t("inventory.treeLabel")}
        onSelect={(id) => onSelect(id)}
        canDrop={canDrop}
        onDrop={onDrop}
        className="min-h-0 flex-1"
      />
      <p className="text-xs text-muted-foreground">
        {t("inventory.folderCount", { count: inv.byId.size })}
      </p>
    </div>
  );
}

type Dialog = "add" | "rename" | "convert" | "moveFolder" | "quota" | "trust" | "delete" | null;

/**
 * 통합 폴더 화면 `/inventory`(계획 83 설계 §4): 왼쪽 트리(네 종류, 거르기·찾기·개수), 가운데 고른 폴더의 하위 폴더 +
 * 섞인 자원(서버 페이지), 옆 칸 요약·권한·할당량·기록. 주소 `?folder=&kind=&deep=1&tab=&q=`.
 */
export function InventoryPage() {
  const { t } = useTranslation();
  const side = useSideColumn("inventory", { gap: 0, className: "hidden xl:flex" });
  const perms = usePermissions();
  const navigate = useNavigate();
  const folders = useList("folder");
  const trustPlacement = clusterHas(useList("node").data, TRUST_PLACEMENT);
  const inv = useMemo(() => buildInventory(folders.data), [folders.data]);
  const counts = useFolderCounts();
  const [params, setParams] = useSearchParams();
  const asked = params.get("folder") ?? CLUSTER;
  // 지운 폴더를 가리키는 주소는 클러스터를 보인다.
  const selected = asked === CLUSTER || rootKind(asked) || inv.byId.has(asked) ? asked : CLUSTER;
  const folder = inv.byId.get(selected);
  const kind = nodeKind(inv, selected);
  const target = nodeTarget(selected);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [drawer, setDrawer] = useState(false);
  const [dropped, setDropped] = useState<{ to: string; items: MoveItem[] } | null>(null);

  const setParam = useCallback(
    (key: string, value: string | null) =>
      setParams(
        (p) => {
          if (value === null) {
            p.delete(key);
          } else {
            p.set(key, value);
          }
          return p;
        },
        { replace: true },
      ),
    [setParams],
  );
  const select = (id: string, highlight?: string) => {
    const next = new URLSearchParams(folderHref(id, params).split("?")[1]);
    if (highlight) {
      next.set("hl", highlight);
    }
    setDrawer(false);
    void navigate(`/inventory?${next.toString()}`);
  };

  if (!folders.data) {
    return <ListPending error={folders.error} />;
  }

  const path = folder ? pathOf(inv, folder.id) : "/";
  const parentTarget = folder?.spec.parent ? nodeTarget(folder.spec.parent) : nodeTarget(CLUSTER);
  const canFolder = folder !== undefined && perms.has("inventory.folder", target);
  // 새 하위 폴더: 폴더 안(그 폴더의 `inventory.folder`)이나 종류 묶음의 맨 위(루트의 `inventory.folder`)
  const canSubfolder = selected !== CLUSTER && perms.has("inventory.folder", target);
  const canWorkspace = perms.has("inventory.folder");
  // 자원 추가: 폴더 쪽 `inventory.move`(원본 쪽은 줄마다 서버가 본다)
  const canAdd = folder !== undefined && perms.has("inventory.move", target);
  // 여기에 만들기(설계 §5 "만들 때 바로 넣기"): 이 폴더가 받는 종류이고 그 만들기 권한이 있을 때
  const here = (k: MemberKind) => ({
    type: "object" as const,
    kind: k,
    folder: folder?.id ?? null,
  });
  const createHere = folder
    ? [
        ...(accepts(folder.spec.kind, "vm") && perms.has("vm.create", here("vm"))
          ? [{ key: "vm", to: `/vms/-new?folder=${folder.id}` }]
          : []),
        ...(accepts(folder.spec.kind, "network") && perms.has("network.config", here("network"))
          ? [{ key: "network", to: `/networks?create=1&folder=${folder.id}` }]
          : []),
        // 풀 만들기는 클러스터 관리자만(서버 `POST /storage-pools` — 폴더 위임으로는 만들지 못한다)
        ...(accepts(folder.spec.kind, "storage-pool") && perms.has("cluster.admin")
          ? [{ key: "pool", to: `/storage-pools?create=1&folder=${folder.id}` }]
          : []),
      ]
    : [];
  // 공간 안에는 공간만 만든다(계획 102). 아직 바뀌지 않은 종류 폴더 안은 그 종류.
  const subKinds: FolderKind[] = kind && kind !== "workspace" ? [kind] : ["workspace"];
  // 종류 폴더는 부모가 루트·공간일 때만 공간으로 바꾼다(서버 규칙 — 위에서부터 하나씩). 공간을 종류 폴더로 되돌리기는
  // 없다(계획 102 — 서버가 거절한다).
  const parentKind = folder?.spec.parent ? inv.byId.get(folder.spec.parent)?.spec.kind : undefined;
  const canConvert =
    canFolder &&
    folder.spec.kind !== "workspace" &&
    (parentKind === undefined || parentKind === "workspace");
  const canQuota =
    folder !== undefined &&
    hasQuota(folder.spec.kind) &&
    perms.has("inventory.quota", parentTarget);
  // 신뢰된 호스트 요구(계획 205)는 VM을 담는 폴더에만, 부모 쪽의 권한으로 바꾼다.
  const canTrust =
    folder !== undefined &&
    (folder.spec.kind === "vm" || folder.spec.kind === "workspace") &&
    perms.has("inventory.folder", parentTarget) &&
    (trustPlacement || folder.spec.trusted_hosts === true);

  const menu = folder && (canFolder || canQuota || canTrust || createHere.length > 0) && (
    <>
      {createHere.map((c) => (
        <DropdownMenuItem key={c.key} asChild>
          <Link to={c.to}>{t(`inventory.createHere.${c.key}`)}</Link>
        </DropdownMenuItem>
      ))}
      {createHere.length > 0 && (canFolder || canQuota || canTrust) && <DropdownMenuSeparator />}
      {canFolder && (
        <DropdownMenuItem onSelect={() => setDialog("rename")}>
          {t("folders.rename")}
        </DropdownMenuItem>
      )}
      {canFolder && (
        <DropdownMenuItem onSelect={() => setDialog("moveFolder")}>
          {t("inventory.moveFolder")}
        </DropdownMenuItem>
      )}
      {canConvert && (
        <DropdownMenuItem onSelect={() => setDialog("convert")}>
          {t("inventory.convert")}
        </DropdownMenuItem>
      )}
      {canQuota && (
        <DropdownMenuItem onSelect={() => setDialog("quota")}>
          {t("folders.setQuota")}
        </DropdownMenuItem>
      )}
      {canTrust && (
        <DropdownMenuItem onSelect={() => setDialog("trust")}>
          {t(folder.spec.trusted_hosts ? "inventory.trustOff" : "inventory.trustOn")}
        </DropdownMenuItem>
      )}
      {canFolder && (
        <>
          <DropdownMenuSeparator />
          <DropdownMenuItem variant="destructive" onSelect={() => setDialog("delete")}>
            {t("common.delete")}
          </DropdownMenuItem>
        </>
      )}
    </>
  );

  const tree = (className?: string) => (
    <TreePane
      inv={inv}
      selected={selected}
      onSelect={select}
      onDrop={(id, payload) =>
        setDropped({
          to: id,
          items: payload.items.map((i) => ({
            kind: i.kind as MoveItem["kind"],
            key: i.key,
            id: i.id,
            name: i.key,
            folder: i.folder,
          })),
        })
      }
      className={className}
    />
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="inventory-title"
        nav="/inventory"
        description={t("inventory.description")}
        actions={
          canWorkspace && (
            <FolderButton
              label={t("inventory.newWorkspace")}
              icon={<LayoutGrid />}
              title={t("inventory.newWorkspaceTitle")}
              kind="workspace"
              parent={null}
              parentPath="/"
              onOpenFolder={(f) => select(f.id)}
            />
          )
        }
      />
      <div
        className="relative grid min-w-0 overflow-hidden rounded-xl border bg-card [--side:22rem] md:grid-cols-[15rem_minmax(0,1fr)] xl:grid-cols-[16.5rem_minmax(0,1fr)_var(--side-w,var(--side))]"
        style={side.style}
      >
        <aside
          aria-label={t("inventory.treeLabel")}
          className="hidden border-r p-2 md:row-span-2 md:flex md:h-[calc(100svh-11rem)] md:min-h-96 xl:row-span-1"
        >
          {tree("w-full")}
        </aside>
        <div className="flex min-w-0 flex-col gap-3 p-4">
          <Button
            variant="outline"
            className="self-start md:hidden"
            aria-haspopup="dialog"
            onClick={() => setDrawer(true)}
          >
            <TreeIcon />
            {t("inventory.chooseFolder")}
          </Button>
          <ContentsPane
            inv={inv}
            counts={counts.data}
            selected={selected}
            params={params}
            setParam={setParam}
            actions={
              <>
                <HeadActions
                  canAdd={canAdd}
                  canFolder={false}
                  onAdd={() => setDialog("add")}
                  onFolder={() => {}}
                />
                {canSubfolder && (
                  <FolderButton
                    // 고른 폴더가 바뀌면 카드도 새로(부모가 지금 자리)
                    key={selected}
                    label={t("inventory.newFolder")}
                    icon={<FolderPlus />}
                    title={t("folders.createTitle")}
                    kind={subKinds[0]!}
                    kinds={subKinds}
                    parent={folder?.id ?? null}
                    parentPath={path}
                    onOpenFolder={(f) => select(f.id)}
                  />
                )}
              </>
            }
            menu={menu}
          />
        </div>
        {side.edge}
        <aside
          aria-label={t("inventory.sidePanel")}
          className="min-w-0 border-t p-4 md:col-start-2 xl:col-start-3 xl:border-t-0 xl:border-l"
        >
          <SidePanel
            inv={inv}
            id={selected}
            counts={counts.data}
            tab={(params.get("tab") as SideTab | null) ?? null}
            onTab={(tab) => setParam("tab", tab)}
            onEditQuota={() => setDialog("quota")}
          />
        </aside>
      </div>
      {drawer && (
        <Sheet open onOpenChange={setDrawer}>
          <SheetContent side="left" size="sm" className="p-3" aria-describedby={undefined}>
            <SheetTitle className="px-1 pt-1 text-base">{t("inventory.chooseFolder")}</SheetTitle>
            {tree("h-full min-h-0")}
          </SheetContent>
        </Sheet>
      )}
      {dialog === "add" && folder && (
        <AddResourcesDialog
          folder={folder.id}
          name={folder.spec.name}
          kind={folder.spec.kind}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "rename" && folder && (
        <RenameFolderDialog folder={folder} onClose={() => setDialog(null)} />
      )}
      {dialog === "convert" && folder && (
        <ConvertFolderDialog folder={folder} path={path} onClose={() => setDialog(null)} />
      )}
      {dialog === "moveFolder" && folder && (
        <MoveFolderDialog inv={inv} folder={folder} onClose={() => setDialog(null)} />
      )}
      {dialog === "trust" && folder && (
        <TrustFolderDialog inv={inv} folder={folder} onClose={() => setDialog(null)} />
      )}
      {dialog === "quota" &&
        folder &&
        (folder.spec.kind === "network" ? (
          <NetworkQuotaDialog folder={folder} onClose={() => setDialog(null)} />
        ) : (
          <QuotaDialog folder={folder} onClose={() => setDialog(null)} />
        ))}
      <DeleteFolderDialog
        folder={folder ?? null}
        path={path}
        open={dialog === "delete"}
        onOpenChange={(open) => !open && setDialog(null)}
        onDeleted={() => select(folder?.spec.parent ?? CLUSTER)}
      />
      {dropped && (
        <MoveDialog items={dropped.items} initial={dropped.to} onClose={() => setDropped(null)} />
      )}
    </div>
  );
}
