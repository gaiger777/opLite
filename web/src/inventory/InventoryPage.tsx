import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { FolderTree as TreeIcon, LayoutGrid, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Link, useNavigate, useSearchParams } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { FolderKind } from "@/api/types";
import type { MemberKind } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  CreateFolderDialog,
  DeleteFolderDialog,
  NetworkQuotaDialog,
  QuotaDialog,
  RenameFolderDialog,
} from "@/folders/FolderDialogs";
import { MoveDialog, type MoveItem } from "@/folders/MoveDialog";
import { AddResourcesDialog } from "@/inventory/AddResourcesDialog";
import { useFolderCounts, useInventorySearch } from "@/inventory/api";
import { ContentsPane, folderHref, HeadActions, KIND_ICON } from "@/inventory/ContentsPane";
import { ConvertFolderDialog, MoveFolderDialog } from "@/inventory/FolderActions";
import { type DragItems, InventoryTree } from "@/inventory/InventoryTree";
import {
  accepts,
  buildInventory,
  CLUSTER,
  type Inventory,
  itemKind,
  kindRoot,
  nodeAccepts,
  nodeKind,
  nodeTarget,
  pathOf,
  rootKind,
  TREE_KINDS,
  treeOf,
} from "@/inventory/model";
import { type SideTab, SidePanel } from "@/inventory/SidePanel";
import { useAccessRoles } from "@/permissions/grants";
import { createRecommended, missingRecommended } from "@/permissions/human";

const FILTERS: readonly (FolderKind | null)[] = [null, ...TREE_KINDS];

/** grant가 직접 걸린 폴더(트리의 방패). `permission.modify`가 어디든 있는 사람만 grant 목록을 읽는다. */
function useShields(enabled: boolean): ReadonlySet<string> {
  const grants = useQuery({
    queryKey: ["permissions", "grants-on-folders"],
    queryFn: () => call(api.GET("/grants")),
    enabled,
    staleTime: 30_000,
  });
  return useMemo(
    () =>
      new Set(
        (grants.data?.items ?? []).flatMap((g) =>
          g.spec.target.type === "folder" ? [g.spec.target.id] : [],
        ),
      ),
    [grants.data],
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

/** 왼쪽 칸: 찾기(폴더 이름 + "자원:" 줄), 거르기 칩, 트리 */
function TreePane({
  inv,
  selected,
  params,
  onSelect,
  onDrop,
  className,
}: {
  inv: Inventory;
  selected: string;
  params: URLSearchParams;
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
  const filter = (FILTERS.find((f) => f === params.get("kind")) ?? null) as FolderKind | null;
  const setFilter = (value: FolderKind | null) => {
    const next = new URLSearchParams(params);
    if (value) {
      next.set("kind", value);
    } else {
      next.delete("kind");
    }
    return next;
  };
  const navigate = useNavigate();

  const canDrop = (id: string, payload: DragItems) => {
    if (!payload.items.every((item) => nodeAccepts(inv, id, item.kind))) {
      return t("inventory.reason.kind", {
        kind: t(`inventory.itemKind.${payload.items[0]?.kind ?? "vm"}`),
        folder: t(`inventory.folderKind.${nodeKind(inv, id) ?? "workspace"}`),
      });
    }
    if (!perms.has("inventory.move", nodeTarget(id))) {
      return t("inventory.reason.denied", {
        name: inv.byId.get(id)?.spec.name ?? t("inventory.topLevel"),
      });
    }
    const here = (folder: string | null) =>
      folder === id || (folder === null && rootKind(id) !== null);
    return payload.items.every((item) => here(item.folder)) ? t("folders.reason.already") : null;
  };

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
      <div role="group" aria-label={t("inventory.treeFilter")} className="flex flex-wrap gap-1">
        {FILTERS.map((f) => (
          <Button
            key={f ?? "all"}
            size="xs"
            variant="outline"
            aria-pressed={filter === f}
            className={cn("rounded-full", filter === f && "bg-brand-soft text-brand-fg")}
            onClick={() =>
              void navigate(`/inventory?${setFilter(f).toString()}`, { replace: true })
            }
          >
            {f ? t(`inventory.filter.${f}`) : t("inventory.all")}
          </Button>
        ))}
      </div>
      {hits.data && hits.data.length > 0 && [...q].length >= 2 && (
        <ul aria-label={t("inventory.resourceHits")} className="flex flex-col gap-0.5 text-sm">
          {hits.data.map((hit) => {
            const Icon = KIND_ICON[itemKind(hit)];
            const where = hit.folder ?? kindRoot(treeOf(hit.kind));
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
        filter={filter}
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

type Dialog =
  "add" | "folder" | "workspace" | "rename" | "convert" | "moveFolder" | "quota" | "delete" | null;

/**
 * 통합 폴더 화면 `/inventory`(계획 83 설계 §4): 왼쪽 트리(네 종류, 거르기·찾기·개수), 가운데 고른 폴더의 하위 폴더 +
 * 섞인 자원(서버 페이지), 옆 칸 요약·권한·할당량·기록. 주소 `?folder=&kind=&deep=1&tab=&q=`.
 */
export function InventoryPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const folders = useList("folder");
  const inv = useMemo(() => buildInventory(folders.data), [folders.data]);
  const counts = useFolderCounts();
  const roles = useAccessRoles();
  const queryClient = useQueryClient();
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
        ...(accepts(folder.spec.kind, "storage-pool") &&
        perms.has("storage.config", here("storage-pool"))
          ? [{ key: "pool", to: `/storage-pools?create=1&folder=${folder.id}` }]
          : []),
      ]
    : [];
  const subKinds: FolderKind[] =
    kind === "workspace"
      ? folder
        ? ["workspace", "vm", "network", "storage"]
        : ["workspace"]
      : kind
        ? [kind]
        : ["workspace"];
  // 종류 폴더는 부모가 루트·공간일 때만 공간으로 바꾼다(서버 규칙 — 위에서부터 하나씩).
  const parentKind = folder?.spec.parent ? inv.byId.get(folder.spec.parent)?.spec.kind : undefined;
  const canConvert =
    canFolder &&
    (folder.spec.kind === "workspace" || parentKind === undefined || parentKind === "workspace");
  const canQuota =
    folder !== undefined &&
    folder.spec.kind !== "storage" &&
    perms.has("inventory.quota", parentTarget);

  const menu = folder && (canFolder || canQuota || createHere.length > 0) && (
    <>
      {createHere.map((c) => (
        <DropdownMenuItem key={c.key} asChild>
          <Link to={c.to}>{t(`inventory.createHere.${c.key}`)}</Link>
        </DropdownMenuItem>
      ))}
      {createHere.length > 0 && (canFolder || canQuota) && <DropdownMenuSeparator />}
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
          {folder.spec.kind === "workspace" ? t("inventory.revert") : t("inventory.convert")}
        </DropdownMenuItem>
      )}
      {canQuota && (
        <DropdownMenuItem onSelect={() => setDialog("quota")}>
          {t("folders.setQuota")}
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
      params={params}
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
        title={t("inventory.title")}
        help="folders"
        description={t("inventory.description")}
        actions={
          canWorkspace && (
            <Button variant="outline" onClick={() => setDialog("workspace")}>
              <LayoutGrid />
              {t("inventory.newWorkspace")}
            </Button>
          )
        }
      />
      <div className="grid min-w-0 overflow-hidden rounded-xl border bg-card md:grid-cols-[15rem_minmax(0,1fr)] xl:grid-cols-[16.5rem_minmax(0,1fr)_22rem]">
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
              <HeadActions
                canAdd={canAdd}
                canFolder={canSubfolder}
                onAdd={() => setDialog("add")}
                onFolder={() => setDialog("folder")}
              />
            }
            menu={menu}
          />
        </div>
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
          <SheetContent side="left" className="w-full max-w-sm p-3" aria-describedby={undefined}>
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
      {(dialog === "folder" || dialog === "workspace") && (
        <CreateFolderDialog
          kind={dialog === "workspace" ? "workspace" : subKinds[0]!}
          kinds={dialog === "workspace" ? undefined : subKinds}
          parent={dialog === "workspace" ? null : (folder?.id ?? null)}
          parentPath={dialog === "workspace" ? "/" : path}
          title={dialog === "workspace" ? t("inventory.newWorkspaceTitle") : undefined}
          onClose={() => setDialog(null)}
          onCreated={(f) => {
            select(f.id);
            // 처음 공간을 만든 admin에게 추천 역할을 한 번 제안한다(설계 §6.2).
            const missing = missingRecommended(roles.data);
            if (f.spec.kind === "workspace" && perms.has("cluster.admin") && missing.length > 0) {
              toast(t("inventory.recommended.offer"), {
                action: {
                  label: t("inventory.recommended.create"),
                  onClick: () =>
                    void createRecommended(t, roles.data)
                      .then(() => queryClient.invalidateQueries({ queryKey: ["access-roles"] }))
                      .then(() => toast.success(t("inventory.recommended.created"))),
                },
              });
            }
          }}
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
        onDeleted={() => select(folder?.spec.parent ?? kindRoot(folder?.spec.kind ?? "vm"))}
      />
      {dropped && (
        <MoveDialog items={dropped.items} initial={dropped.to} onClose={() => setDropped(null)} />
      )}
    </div>
  );
}
