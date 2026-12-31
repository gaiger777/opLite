// 통합 폴더 화면(계획 83)의 가짜 서버: 폴더·자원·grant를 메모리에 두고 서버 끝점(`counts`·`contents`·`search`·옮기기
// 미리 보기·`principals`·`who`·`effective`·`audit`)을 셈한다. 시험(msw)과 스크린샷(Playwright `page.route`)이 함께 쓰므로
// 다른 모듈을 읽지 않는다(타입만).
import type { components } from "@/api/schema";

type S = components["schemas"];
type Folder = S["Resource_FolderSpec_FolderStatus"];
type Grant = S["Resource_GrantSpec_GrantStatus"];
type Counts = S["InventoryCounts"];

export interface FakeItem {
  kind:
    | "vm"
    | "network"
    | "router"
    | "floating-ip"
    | "load-balancer"
    | "storage-pool"
    | "node"
    | "node-group"
    | "security-group"
    | "shared-folder"
    | "s3-bucket";
  id: string;
  name: string;
  folder?: string;
  summary?: S["InventorySummary"];
}

export interface FakeUser {
  id: string;
  name: string;
  role?: S["Role"];
  groups?: string[];
}

export interface FakeWorld {
  folders: Folder[];
  items: FakeItem[];
  grants?: Grant[];
  roles?: S["AccessRoleView"][];
  users?: FakeUser[];
  groups?: { id: string; name: string; members?: number; external?: boolean }[];
  audit?: S["AuditEntry"][];
  /** 옮기기 미리 보기에서 잃는 주체(항목 key → 주체) */
  loses?: Record<string, S["LostAccess"][]>;
}

export interface FakeResponse {
  status: number;
  body: unknown;
}

const COUNT_KEY: Record<string, keyof Counts> = {
  vm: "vm",
  template: "template",
  network: "network",
  router: "router",
  "floating-ip": "floating_ip",
  "load-balancer": "load_balancer",
  "storage-pool": "storage_pool",
  "security-group": "security_group",
};

function treeOf(kind: string) {
  return kind === "vm"
    ? "vm"
    : kind === "storage-pool"
      ? "storage"
      : kind === "node" || kind === "node-group"
        ? "host"
        : "network";
}

function itemKind(item: FakeItem) {
  return item.kind === "vm" && item.summary?.template ? "template" : item.kind;
}

/** 내장 역할 셋(서버 `GET /access-roles`의 builtin 줄과 같은 권한) */
export const BUILTIN_ROLES: S["AccessRoleView"][] = [
  {
    name: "admin",
    builtin: true,
    privileges: [],
  } as unknown as S["AccessRoleView"],
  {
    name: "operator",
    builtin: true,
    privileges: [
      "system.read",
      "cluster.read",
      "alert.read",
      "vm.create",
      "vm.delete",
      "vm.config",
      "vm.power",
      "vm.console",
      "vm.snapshot",
      "vm.migrate",
      "vm.clone",
      "backup.create",
      "backup.restore",
      "backup.delete",
      "backup.job",
      "storage.allocate",
      "network.assign",
    ],
  } as unknown as S["AccessRoleView"],
  {
    name: "viewer",
    builtin: true,
    privileges: ["system.read", "cluster.read", "alert.read"],
  } as unknown as S["AccessRoleView"],
];

/** 가짜 서버 하나. 요청 하나에 답이 없으면(이 가짜가 모르는 경로) null이다. */
export function fakeInventory(world: FakeWorld) {
  const byId = () => new Map(world.folders.map((f) => [f.id, f]));
  // grant 주체의 이름(서버 `principals` — 위임자도 이름을 받는다)
  const principalsOf = (grants: readonly Grant[]): S["PrincipalName"][] => {
    const out = new Map<string, S["PrincipalName"]>();
    for (const g of grants) {
      const p = g.spec.principal;
      const name =
        p.type === "user"
          ? world.users?.find((u) => u.id === p.id)?.name
          : world.groups?.find((x) => x.id === p.id)?.name;
      if (name) {
        out.set(p.id, { type: p.type, id: p.id, name });
      }
    }
    return [...out.values()];
  };
  const kindOfFolder = (id: string | undefined) => (id ? byId().get(id)?.spec.kind : undefined);
  const descendants = (id: string): Set<string> => {
    const out = new Set([id]);
    let grew = true;
    while (grew) {
      grew = false;
      for (const f of world.folders) {
        if (f.spec.parent && out.has(f.spec.parent) && !out.has(f.id)) {
          out.add(f.id);
          grew = true;
        }
      }
    }
    return out;
  };
  const rootOf = (kind: string) => `root-${kind}`;
  const inside = (id: string, deep: boolean) => {
    // 공용(계획 102-4): 보는 사람에게 폴더 없음 — 볼 수 없는 폴더에 든 것도
    if (id === "root-shared") {
      return (item: FakeItem) => !item.folder || !byId().has(item.folder);
    }
    if (id.startsWith("root-")) {
      const kind = id.slice(5);
      if (kind === "workspace") {
        const spaces = new Set(
          world.folders
            .filter((f) => f.spec.kind === "workspace")
            .flatMap((f) => [...descendants(f.id)]),
        );
        return (item: FakeItem) => deep && item.folder !== undefined && spaces.has(item.folder);
      }
      return (item: FakeItem) => treeOf(item.kind) === kind && (deep || item.folder === undefined);
    }
    const set = deep ? descendants(id) : new Set([id]);
    return (item: FakeItem) => item.folder !== undefined && set.has(item.folder);
  };
  const add = (c: Counts, key: keyof Counts, n = 1) => {
    c[key] = (c[key] ?? 0) + n;
  };
  const counts = () => {
    const items: Record<string, S["FolderCounts"]> = {};
    const ids = [
      ...world.folders.map((f) => f.id),
      ...["vm", "network", "storage", "host", "workspace", "shared"].map(rootOf),
    ];
    for (const id of ids) {
      const direct: Counts = {};
      const subtree: Counts = {};
      for (const item of world.items) {
        // 노드·노드 그룹(계획 101)은 서버 개수가 아직 세지 않는다
        const key = COUNT_KEY[itemKind(item)];
        if (!key) {
          continue;
        }
        if (inside(id, false)(item)) {
          add(direct, key);
        }
        if (inside(id, true)(item)) {
          add(subtree, key);
        }
      }
      const kids = world.folders.filter((f) =>
        id.startsWith("root-")
          ? !f.spec.parent && f.spec.kind === id.slice(5)
          : f.spec.parent === id,
      );
      if (kids.length > 0) {
        direct.folder = kids.length;
        subtree.folder = id.startsWith("root-")
          ? world.folders.filter((f) => f.spec.kind === id.slice(5)).length
          : descendants(id).size - 1;
      }
      if (Object.keys(direct).length + Object.keys(subtree).length > 0) {
        items[id] = { direct, subtree };
      }
    }
    return { revision: 1, items };
  };
  const row = (item: FakeItem) => ({
    kind: item.kind,
    id: item.id,
    name: item.name,
    ...(item.folder && { folder: item.folder }),
    summary: item.summary ?? {},
  });
  const pathOf = (id: string | undefined): string => {
    const names: string[] = [];
    let at = id ? byId().get(id) : undefined;
    while (at) {
      names.unshift(at.spec.name);
      at = at.spec.parent ? byId().get(at.spec.parent) : undefined;
    }
    return `/${names.join("/")}`;
  };
  const accepts = (dest: string, kind: string) => {
    if (dest === "root") {
      return true;
    }
    const k = kindOfFolder(dest);
    return k === "workspace" || k === treeOf(kind);
  };
  const kindsOf = (q: URLSearchParams) => {
    const kinds = q.get("kinds");
    return kinds ? new Set(kinds.split(",")) : null;
  };
  return function handle(
    method: string,
    path: string,
    q: URLSearchParams,
    body?: unknown,
  ): FakeResponse | null {
    const ok = (b: unknown) => ({ status: 200, body: b });
    let m: RegExpExecArray | null;
    if (method === "GET" && path === "/folders") {
      return ok({ revision: 1, items: world.folders });
    }
    if (method === "GET" && path === "/folders/counts") {
      return ok(counts());
    }
    if (method === "GET" && (m = /^\/folders\/([^/]+)\/contents$/.exec(path))) {
      const id = decodeURIComponent(m[1]!);
      const deep = q.get("deep") === "true";
      const kinds = kindsOf(q);
      const text = (q.get("q") ?? "").toLowerCase();
      const limit = Number(q.get("limit") ?? 100);
      const after = q.get("after");
      const folders = after
        ? []
        : world.folders
            .filter((f) =>
              id.startsWith("root-")
                ? !f.spec.parent && f.spec.kind === id.slice(5)
                : f.spec.parent === id,
            )
            .sort((a, b) => a.spec.name.localeCompare(b.spec.name));
      const all = world.items
        .filter(inside(id, deep))
        .filter((i) => !kinds || kinds.has(itemKind(i)))
        .filter((i) => !text || i.name.toLowerCase().includes(text))
        .sort((a, b) => a.name.localeCompare(b.name));
      const start = after ? all.findIndex((i) => i.name === after) + 1 : 0;
      const page = all.slice(start, start + limit);
      const next = start + limit < all.length ? page.at(-1)!.name : undefined;
      return ok({ revision: 1, folders, items: page.map(row), ...(next && { next }) });
    }
    if (method === "GET" && path === "/inventory/search") {
      const text = (q.get("q") ?? "").toLowerCase();
      const kinds = kindsOf(q);
      const to = q.get("movable_to");
      const items = world.items
        .filter((i) => !text || i.name.toLowerCase().includes(text))
        .filter((i) => !kinds || kinds.has(itemKind(i)))
        // `folder=root`: 보는 사람에게 맨 위(폴더 없음·볼 수 없는 폴더)
        .filter((i) => q.get("folder") !== "root" || !i.folder || !byId().has(i.folder))
        .sort((a, b) => a.name.localeCompare(b.name))
        .slice(0, Number(q.get("limit") ?? 50))
        .map((i) => ({
          ...row(i),
          folder_path: pathOf(i.folder),
          ...(to && {
            movable:
              (i.folder ?? "root") === to
                ? { code: "already_here", message: "already in this folder" }
                : !accepts(to, i.kind)
                  ? { code: "wrong_kind", message: "that folder does not take this kind" }
                  : i.name.startsWith("locked")
                    ? { code: "forbidden", message: "no inventory.move on it" }
                    : true,
          }),
        }));
      return ok({ revision: 1, items });
    }
    if (method === "POST" && (m = /^\/folders\/([^/]+)\/members$/.exec(path))) {
      const dest = decodeURIComponent(m[1]!);
      const req = body as S["MoveMembersRequest"];
      const results = req.items.map((it) => {
        const item = world.items.find((i) => i.name === it.key && i.kind === it.kind);
        if (!item) {
          return {
            kind: it.kind,
            key: it.key,
            ok: false,
            error: { code: "not_found", message: "not found" },
          };
        }
        if (!accepts(dest, item.kind)) {
          return {
            kind: it.kind,
            key: it.key,
            ok: false,
            error: { code: "bad_request", message: `${item.kind} cannot go in that folder` },
          };
        }
        return { kind: it.kind, key: it.key, ok: true };
      });
      if (q.get("dry_run") === "true") {
        const folder = byId().get(dest);
        const vcpus = req.items.reduce(
          (n, it) => n + (world.items.find((i) => i.name === it.key)?.summary?.vcpus ?? 0),
          0,
        );
        const used = world.items
          .filter(inside(dest, true))
          .reduce((n, i) => n + (i.summary?.vcpus ?? 0), 0);
        const usage = (v: number) => ({ vcpus: v, memory_mib: 0, disk_bytes: 0, vms: 0 });
        return ok({
          items: results,
          ...(folder && {
            quota: {
              folder: folder.id,
              before: usage(used),
              after: usage(used + vcpus),
              limits: folder.spec.quota
                ? [
                    {
                      folder: folder.id,
                      path: pathOf(folder.id),
                      quota: folder.spec.quota,
                      before: usage(used),
                      after: usage(used + vcpus),
                    },
                  ]
                : [],
            },
          }),
          access: req.items
            .filter((it) => world.loses?.[it.key])
            .map((it) => ({ kind: it.kind, key: it.key, loses: world.loses![it.key], hidden: 0 })),
        });
      }
      for (const r of results) {
        const item = world.items.find((i) => i.name === r.key && i.kind === r.kind);
        if (r.ok && item) {
          item.folder = dest === "root" ? undefined : dest;
        }
      }
      return ok({ items: results });
    }
    if (method === "GET" && (m = /^\/folders\/([^/]+)\/usage$/.exec(path))) {
      const id = decodeURIComponent(m[1]!);
      const f = byId().get(id);
      const vcpus = world.items
        .filter(inside(id, true))
        .reduce((n, i) => n + (i.summary?.vcpus ?? 0), 0);
      const usage = { vcpus, memory_mib: 0, disk_bytes: 0, vms: 0 };
      return ok({
        folder: id,
        usage,
        limits: f?.spec.quota ? [{ folder: id, path: pathOf(id), quota: f.spec.quota, usage }] : [],
        binding: f?.spec.quota
          ? Object.fromEntries(Object.keys(f.spec.quota).map((k) => [k, id]))
          : {},
      });
    }
    if (method === "GET" && path === "/users") {
      return ok({
        revision: 1,
        items: (world.users ?? []).map((u) => ({
          id: u.id,
          name: u.name,
          revision: 1,
          spec: { role: u.role ?? "none" },
          status: {},
        })),
      });
    }
    if (method === "GET" && path === "/groups") {
      return ok({
        revision: 1,
        items: (world.groups ?? []).map((g) => ({
          id: g.id,
          name: g.name,
          revision: 1,
          spec: { members: [] },
          status: {},
        })),
      });
    }
    if (method === "GET" && path === "/grants") {
      return ok({ revision: 1, items: world.grants ?? [] });
    }
    if (method === "GET" && path === "/access-roles") {
      return ok({ revision: 1, items: [...BUILTIN_ROLES, ...(world.roles ?? [])] });
    }
    if (method === "GET" && path === "/principals") {
      const text = (q.get("q") ?? "").toLowerCase();
      if ([...text].length < 2) {
        return { status: 400, body: { code: "bad_request", message: "q needs 2 characters" } };
      }
      const groups = (world.groups ?? [])
        .filter((g) => g.name.toLowerCase().includes(text))
        .map((g) => ({
          type: "group",
          id: g.id,
          name: g.name,
          members: g.members ?? 0,
          ...(g.external && { external: true }),
        }));
      const users = (world.users ?? [])
        .filter((u) => u.name.toLowerCase().includes(text))
        .map((u) => ({ type: "user", id: u.id, name: u.name }));
      return ok({ items: [...groups, ...users].slice(0, 20) });
    }
    if (method === "GET" && path === "/permissions/who") {
      const object = q.get("object") ?? "";
      const id = object.startsWith("folder/") ? object.slice(7) : null;
      const chain = new Set<string>();
      let at = id ? byId().get(id) : undefined;
      while (at) {
        chain.add(at.id);
        at = at.spec.parent ? byId().get(at.spec.parent) : undefined;
      }
      const whoGrants = (world.grants ?? []).filter(
        (g) =>
          g.spec.target.type === "root" ||
          (g.spec.target.type === "folder" && chain.has(g.spec.target.id)),
      );
      return ok({
        object,
        grants: whoGrants,
        principals: principalsOf(whoGrants),
        users: (world.users ?? [])
          .filter((u) => u.role && u.role !== "none")
          .map((u) => ({ id: u.id, name: u.name, role: u.role })),
      });
    }
    if (method === "GET" && path === "/permissions/effective") {
      const name = q.get("user");
      const user =
        (world.users ?? []).find((u) => u.name === name || u.id === name) ?? world.users?.[0];
      // 대상 폴더와 그 조상에 건 grant만 닿는다(루트 grant는 늘).
      const object = q.get("object") ?? "";
      const chain = new Set<string>();
      let at = object.startsWith("folder/") ? byId().get(object.slice(7)) : undefined;
      while (at) {
        chain.add(at.id);
        at = at.spec.parent ? byId().get(at.spec.parent) : undefined;
      }
      const mine = (world.grants ?? []).filter(
        (g) =>
          ((g.spec.principal.type === "user" && g.spec.principal.id === user?.id) ||
            (g.spec.principal.type === "group" &&
              (user?.groups ?? []).includes(g.spec.principal.id))) &&
          (g.spec.target.type === "root" ||
            (g.spec.target.type === "folder" && chain.has(g.spec.target.id))),
      );
      const sources: Record<string, S["PrivilegeSource"][]> = {};
      for (const g of mine) {
        const role =
          g.spec.role.type === "builtin"
            ? BUILTIN_ROLES.find((r) => r.name === (g.spec.role as { role: string }).role)
            : (world.roles ?? []).find((r) => r.id === (g.spec.role as { id: string }).id);
        for (const p of role?.privileges ?? []) {
          (sources[p] ??= []).push({ type: "grant", id: g.id });
        }
      }
      return ok({
        user: user?.id ?? "",
        name: user?.name ?? "",
        object: q.get("object"),
        role: user?.role ?? "none",
        privileges: Object.keys(sources).sort(),
        grants: mine,
        principals: principalsOf(mine),
        sources,
      });
    }
    if (method === "GET" && path === "/audit") {
      return ok({ entries: world.audit ?? [], truncated: false, unreachable: [], disabled: [] });
    }
    if (method === "POST" && path === "/grants") {
      const req = body as S["CreateGrantRequest"];
      const grant = {
        id: `019a0f3c-0000-7000-800a-${String((world.grants ?? []).length + 1).padStart(12, "0")}`,
        name: "",
        revision: q.get("dry_run") === "true" ? 0 : 1,
        labels: {},
        spec: { ...req, propagate: req.propagate ?? true },
        status: {},
      } as unknown as Grant;
      if (q.get("dry_run") !== "true") {
        (world.grants ??= []).push(grant);
        return { status: 201, body: grant };
      }
      return ok(grant);
    }
    if (method === "POST" && path === "/access-roles") {
      const req = body as { name: string; privileges: string[] };
      const role = {
        id: `019a0f3c-0000-7000-800b-${String((world.roles ?? []).length + 1).padStart(12, "0")}`,
        name: req.name,
        builtin: false,
        privileges: req.privileges,
      } as unknown as S["AccessRoleView"];
      (world.roles ??= []).push(role);
      return { status: 201, body: role };
    }
    return null;
  };
}
