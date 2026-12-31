// 인벤토리 폴더(계획 62 설계 §5·§13 웹): 종류별 트리 셋, 경로, 하위 트리, 옮기기 API.
import { api, type ApiClient, call } from "@/api/client";
import type { Folder, FolderKind } from "@/api/types";
import type { MemberKind } from "@/auth/permissions";

/** 통합 폴더 화면(계획 83 `/inventory`)에서 이 폴더를 연 주소 */
export function inventoryHref(id: string): string {
  return `/inventory?folder=${encodeURIComponent(id)}`;
}

/** 트리의 객체 종류(서버 `FolderKind::member_kind`) */
export const MEMBER_KIND: Record<FolderKind, MemberKind> = {
  vm: "vm",
  network: "network",
  storage: "storage-pool",
  workspace: "vm",
  host: "node",
};

/** 루트(폴더 없음)를 가리키는 트리 노드 id. 주소 `?folder=`에도 쓴다. */
export const ROOT_ID = "root";

/** 폴더가 있는 객체 */
export interface Foldered {
  id: string;
  name: string;
  spec: { folder?: string | null };
}

export interface FolderTree {
  /** 이 종류의 폴더(이름순) */
  folders: Folder[];
  byId: Map<string, Folder>;
  /** 부모 id(루트는 `ROOT_ID`) → 자식. 부모를 볼 수 없는 폴더는 루트 아래에 둔다(CLI와 같다). */
  children: Map<string, Folder[]>;
}

/**
 * 트리 `kind`의 폴더. 종류 트리에는 공간(계획 83 — 모든 종류를 담는다)도 든다: VM은 VM 폴더나 공간에 들고, 종류 폴더는
 * 공간 아래에 둘 수 있다. 공간 트리는 공간만이다.
 */
export function folderTree(all: readonly Folder[] | undefined, kind: FolderKind): FolderTree {
  const folders = (all ?? [])
    .filter((f) => f.spec.kind === kind || f.spec.kind === "workspace")
    .sort((a, b) => a.spec.name.localeCompare(b.spec.name));
  const byId = new Map(folders.map((f) => [f.id, f]));
  const children = new Map<string, Folder[]>();
  for (const f of folders) {
    const parent = f.spec.parent && byId.has(f.spec.parent) ? f.spec.parent : ROOT_ID;
    children.set(parent, [...(children.get(parent) ?? []), f]);
  }
  return { folders, byId, children };
}

/** 폴더의 경로 `/teamA/prod`(루트는 `/`). 볼 수 없는 조상에서 끊는다. */
export function folderPath(tree: FolderTree, id: string | null | undefined): string {
  const names: string[] = [];
  const seen = new Set<string>();
  let at = id ? tree.byId.get(id) : undefined;
  while (at && !seen.has(at.id)) {
    seen.add(at.id);
    names.unshift(at.spec.name);
    at = at.spec.parent ? tree.byId.get(at.spec.parent) : undefined;
  }
  return `/${names.join("/")}`;
}

/** 화면에 보일 폴더 이름: 경로, 어느 공간에도 들지 않은 것은 "공용" */
export function folderLabel(
  t: (key: string) => string,
  tree: FolderTree,
  id: string | null | undefined,
): string {
  const path = folderPath(tree, id);
  return path === "/" ? t("folders.root") : path;
}

/** 이 폴더와 그 아래 모든 폴더의 id */
export function subtree(tree: FolderTree, id: string): Set<string> {
  const out = new Set<string>();
  const walk = (at: string) => {
    if (out.has(at)) {
      return;
    }
    out.add(at);
    for (const child of tree.children.get(at) ?? []) {
      walk(child.id);
    }
  };
  walk(id);
  return out;
}

/**
 * 폴더(`ROOT_ID`면 루트)에 바로 든 객체, `deep`이면 하위 폴더의 것까지. 루트의 하위 포함은 모두다. 볼 수 없는
 * 폴더에 든 객체(객체 grant만 받은 것)는 루트에 있는 것으로 보인다.
 */
export function membersOf<T extends Foldered>(
  tree: FolderTree,
  items: readonly T[],
  folder: string,
  deep: boolean,
): T[] {
  const where = (item: T) =>
    item.spec.folder && tree.byId.has(item.spec.folder) ? item.spec.folder : ROOT_ID;
  if (folder === ROOT_ID) {
    return deep ? [...items] : items.filter((item) => where(item) === ROOT_ID);
  }
  const inside = deep ? subtree(tree, folder) : new Set([folder]);
  return items.filter((item) => inside.has(where(item)));
}

/** 객체들을 폴더(`null`이면 그 트리의 루트)로 옮긴다(종류 섞어). 항목마다 결과(`ok`, 실패면 `error`)다. */
export async function moveItems(
  folder: string | null,
  items: readonly { kind: MemberKind; key: string }[],
  client: ApiClient = api,
) {
  const result = await call(
    client.POST("/folders/{id}/members", {
      params: { path: { id: folder ?? ROOT_ID } },
      body: { items: [...items] },
    }),
  );
  return result.items;
}
