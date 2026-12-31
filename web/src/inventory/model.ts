// 통합 폴더 화면(계획 83 설계 §4): 네 종류 트리를 한 트리로, 노드 id, 개수, 자원 종류와 칩.
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";
import type { Folder, FolderKind } from "@/api/types";
import type { MemberKind, Target } from "@/auth/permissions";

export type InventoryCounts = components["schemas"]["InventoryCounts"];
export type FolderCounts = components["schemas"]["FolderCounts"];
export type InventoryItem = components["schemas"]["InventoryItem"];
export type SearchItem = components["schemas"]["SearchItem"];

/**
 * 트리 맨 위 "공용"(계획 102-4) — 주소에 `folder`가 없을 때. 어느 공간에도 들지 않은 모든 종류의 자원이고, 권한 대상은
 * 루트다. 서버 자리는 [`SHARED_PLACE`].
 */
export const CLUSTER = "cluster";

/** 공용의 서버 자리(`/folders/root-shared/contents`, 개수 열쇠) */
export const SHARED_PLACE = "root-shared";

/** 노드 id → 서버 내용·개수의 자리 */
export function placeOf(id: string): string {
  return id === CLUSTER ? SHARED_PLACE : id;
}

/** 트리 묶음의 차례(설계 §4.2 — 공간 · VM·템플릿 · 네트워크 · 스토리지 풀 · 호스트(계획 101)) */
export const TREE_KINDS: readonly FolderKind[] = ["workspace", "vm", "network", "storage", "host"];

/** 종류 트리의 맨 위 노드 id(서버 `root-<kind>`와 같다) */
export function kindRoot(kind: FolderKind): string {
  return `root-${kind}`;
}

/** `root-vm` → `vm`, 폴더 id면 null */
export function rootKind(id: string): FolderKind | null {
  const kind = id.startsWith("root-") ? id.slice(5) : "";
  return (TREE_KINDS as readonly string[]).includes(kind) ? (kind as FolderKind) : null;
}

/** 자원 종류(서버 `InventoryItem.kind`, 템플릿은 `template`로 따로 센다) */
export const ITEM_KINDS = [
  "vm",
  "template",
  "network",
  "router",
  "floating-ip",
  "load-balancer",
  "storage-pool",
  // 호스트 폴더(계획 101)
  "node",
  "node-group",
  // 계획 102-3
  "security-group",
  // 계획 194
  "shared-folder",
  // 계획 195
  "s3-bucket",
] as const;
export type ItemKind = (typeof ITEM_KINDS)[number];

/** 내용 표의 종류 칩: 라우터·유동 IP·부하 분산기는 한 칩이다(시안 "라우터·유동 IP·LB") */
export const CHIPS = {
  vm: ["vm"],
  template: ["template"],
  network: ["network"],
  routing: ["router", "floating-ip", "load-balancer"],
  "storage-pool": ["storage-pool"],
  "shared-folder": ["shared-folder"],
  "s3-bucket": ["s3-bucket"],
  node: ["node"],
  "node-group": ["node-group"],
  "security-group": ["security-group"],
} as const satisfies Record<string, readonly ItemKind[]>;
export type Chip = keyof typeof CHIPS;

/** 그 종류의 폴더가 받는 자원 칩(공간은 전부) */
export function chipsOf(kind: FolderKind | null): Chip[] {
  switch (kind) {
    case "vm":
      return ["vm", "template"];
    case "network":
      return ["network", "routing", "security-group"];
    case "storage":
      return ["storage-pool", "shared-folder", "s3-bucket"];
    case "host":
      return ["node", "node-group"];
    default:
      return [
        "vm",
        "template",
        "network",
        "routing",
        "security-group",
        "storage-pool",
        "shared-folder",
        "s3-bucket",
        "node",
        "node-group",
      ];
  }
}

/** 개수의 칸. 노드·노드 그룹(계획 101)은 서버가 아직 세지 않으면 칸이 없다(0). */
const COUNT_KEY: Record<ItemKind, string> = {
  vm: "vm",
  template: "template",
  network: "network",
  router: "router",
  "floating-ip": "floating_ip",
  "load-balancer": "load_balancer",
  "storage-pool": "storage_pool",
  node: "node",
  "node-group": "node_group",
  "security-group": "security_group",
  "shared-folder": "shared_folder",
  "s3-bucket": "s3_bucket",
};

/** 개수 안의 이 종류들의 합 */
export function countOf(counts: InventoryCounts | undefined, kinds: readonly ItemKind[]): number {
  const by = counts as Record<string, number | undefined> | undefined;
  return kinds.reduce((sum, kind) => sum + (by?.[COUNT_KEY[kind]] ?? 0), 0);
}

/** 자원 줄의 종류(VM이 템플릿이면 `template`) */
export function itemKind(item: InventoryItem): ItemKind {
  if (item.kind === "vm" && item.summary.template) {
    return "template";
  }
  return item.kind as ItemKind;
}

/** 자원 줄의 옮기기·권한 종류 */
export function memberKind(item: InventoryItem): MemberKind {
  return item.kind as MemberKind;
}

/** 자원 종류가 드는 종류 트리 */
export function treeOf(kind: string): FolderKind {
  switch (kind) {
    case "vm":
    case "template":
      return "vm";
    case "storage-pool":
    case "shared-folder":
    case "s3-bucket":
      return "storage";
    case "node":
    case "node-group":
      return "host";
    default:
      return "network";
  }
}

/** 이 폴더 종류가 이 자원을 받는지(공간은 모두) */
export function accepts(folder: FolderKind, kind: string): boolean {
  return folder === "workspace" || treeOf(kind) === folder;
}

export interface Inventory {
  byId: Map<string, Folder>;
  /** 부모 id(종류 트리의 맨 위는 `root-<kind>`) → 자식(이름순) */
  children: Map<string, Folder[]>;
}

/**
 * 모든 폴더를 한 트리로(설계 §4.2): 폴더는 보이는 부모 아래에, 부모가 없거나 볼 수 없으면 자기 종류의 묶음(`root-<kind>`)
 * 아래에 든다. 공간 아래의 VM 폴더는 공간 아래에 보인다(종류 트리가 섞이지 않게 서버가 공간 → 종류 폴더만 허락한다).
 */
export function buildInventory(all: readonly Folder[] | undefined): Inventory {
  const folders = [...(all ?? [])].sort(
    (a, b) => a.spec.name.localeCompare(b.spec.name) || a.id.localeCompare(b.id),
  );
  const byId = new Map(folders.map((f) => [f.id, f]));
  const children = new Map<string, Folder[]>();
  for (const f of folders) {
    const parent = f.spec.parent && byId.has(f.spec.parent) ? f.spec.parent : kindRoot(f.spec.kind);
    const list = children.get(parent);
    if (list) {
      list.push(f);
    } else {
      children.set(parent, [f]);
    }
  }
  return { byId, children };
}

/** 이 폴더(없으면 공용)에 있는 VM이 폴더 때문에 신뢰된 호스트를 요구하는지(계획 205) */
export function requiresTrust(inv: Inventory, id: string | null | undefined): boolean {
  return id != null && ancestors(inv, id).some((f) => f.spec.trusted_hosts === true);
}

/** 폴더 id → 조상(맨 위부터, 자기 포함). 볼 수 없는 조상에서 끊는다. */
export function ancestors(inv: Inventory, id: string): Folder[] {
  const out: Folder[] = [];
  const seen = new Set<string>();
  let at = inv.byId.get(id);
  while (at && !seen.has(at.id)) {
    seen.add(at.id);
    out.unshift(at);
    at = at.spec.parent ? inv.byId.get(at.spec.parent) : undefined;
  }
  return out;
}

/** 폴더 경로 `/team-a/prod` */
export function pathOf(inv: Inventory, id: string): string {
  return `/${ancestors(inv, id)
    .map((f) => f.spec.name)
    .join("/")}`;
}

/** 폴더가 드는 묶음(맨 위 조상의 종류) */
export function sectionOf(inv: Inventory, id: string): FolderKind | null {
  const top = ancestors(inv, id)[0];
  return top ? top.spec.kind : rootKind(id);
}

/** 노드의 권한 대상: 폴더는 그 폴더, 클러스터·종류 묶음은 루트 */
export function nodeTarget(id: string): Target {
  return id === CLUSTER || rootKind(id) ? { type: "root" } : { type: "folder", id };
}

/** 옮기기 API의 폴더 id(루트 묶음은 `root`) */
export function moveId(id: string): string {
  return id === CLUSTER || rootKind(id) ? "root" : id;
}

/** 이 노드의 폴더 종류(클러스터는 null) */
export function nodeKind(inv: Inventory, id: string): FolderKind | null {
  return inv.byId.get(id)?.spec.kind ?? rootKind(id);
}

/** 이 노드에 이 자원 종류를 옮길 수 있는지(공용은 모두 — 서버가 그 자원 트리의 루트로 옮긴다) */
export function nodeAccepts(inv: Inventory, id: string, kind: string): boolean {
  if (id === CLUSTER) {
    return true;
  }
  const folder = nodeKind(inv, id);
  if (folder === null) {
    return false;
  }
  // 공간 트리의 맨 위는 "공간에 들지 않음"이 아니라 공간들만 담는 자리다.
  if (id === kindRoot("workspace")) {
    return false;
  }
  return rootKind(id) ? treeOf(kind) === folder : accepts(folder, kind);
}

/** 자원이 든 폴더를 트리에서 고를 노드로: 볼 수 없는 폴더(목록에 없음)나 폴더 없음은 공용(서버 `root-shared`와 같다) */
export function visibleFolder(inv: Inventory, folder: string | null | undefined) {
  return folder && inv.byId.has(folder) ? folder : CLUSTER;
}

/**
 * 끌어 놓을 수 없는 까닭(권한 말고 자리·종류만). 공간 묶음 맨 위는 공간만 담는 자리다. 여러 종류가 섞였으면 들 수 없는
 * 종류만 모아 말한다. 놓을 수 있으면 null.
 */
export function dropRefusal(
  t: TFunction,
  inv: Inventory,
  id: string,
  items: readonly { kind: string }[],
): string | null {
  if (id === kindRoot("workspace")) {
    return t("inventory.reason.workspaceTop");
  }
  const refused = items.filter((item) => !nodeAccepts(inv, id, item.kind));
  if (refused.length === 0) {
    return null;
  }
  const root = rootKind(id);
  const folder = root
    ? t(`inventory.topOf.${root}`)
    : t(`inventory.folderKind.${nodeKind(inv, id) ?? "workspace"}`);
  const kinds = [...new Set(refused.map((item) => item.kind))];
  // 종류 트리 맨 위는 묶음 이름이라 관사 없는 문구(`…Top`)
  const top = root ? "Top" : "";
  if (kinds.length === 1 && refused.length === items.length) {
    return t(`inventory.reason.kind${top}`, { kind: t(`inventory.itemKind.${kinds[0]}`), folder });
  }
  return t(`inventory.reason.kinds${top}`, {
    kinds: kinds.map((k) => t(`inventory.itemKind.${k}`)).join(", "),
    folder,
  });
}

/** 고른 것이 모두 이미 거기 있으면 그 까닭, 아니면 null */
export function alreadyThere(
  t: TFunction,
  id: string,
  items: readonly { folder: string | null }[],
): string | null {
  const here = (folder: string | null) =>
    folder === id || (folder === null && (id === CLUSTER || rootKind(id) !== null));
  return items.every((item) => here(item.folder)) ? t("folders.reason.already") : null;
}

/** 폴더(와 조상) 가운데 가장 가까운 공간. 없으면 null */
export function nearestWorkspace(
  folders: readonly Folder[],
  id: string | null | undefined,
): string | null {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const seen = new Set<string>();
  let at = id ? byId.get(id) : undefined;
  while (at && !seen.has(at.id)) {
    if (at.spec.kind === "workspace") {
      return at.id;
    }
    seen.add(at.id);
    at = at.spec.parent ? byId.get(at.spec.parent) : undefined;
  }
  return null;
}

/**
 * 같은 공간의 것을 앞으로(설계 §5 "VM 만들기의 네트워크·풀 고르기는 같은 공간의 것을 먼저"). 공간 밖이면 차례 그대로다.
 */
export function sameSpaceFirst<T extends { spec: { folder?: string | null } }>(
  items: readonly T[],
  folders: readonly Folder[],
  folder: string | null | undefined,
): T[] {
  const space = nearestWorkspace(folders, folder);
  if (space === null) {
    return [...items];
  }
  const byId = new Map(folders.map((f) => [f.id, f]));
  const inside = (item: T) => {
    let at = item.spec.folder;
    for (let depth = 0; at && depth < 17; depth++) {
      if (at === space) {
        return true;
      }
      at = byId.get(at)?.spec.parent;
    }
    return false;
  };
  return [...items.filter(inside), ...items.filter((item) => !inside(item))];
}
