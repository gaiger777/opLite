// 풀 만들기의 값·검사·요청(만들기 개편 CX-3): 옛 서랍(`PoolsPage`의 `CreatePoolDialog`)의 상태와 `submit`을 순수 함수로 옮겼다 —
// 같은 값이면 요청 바이트가 같다(`pool.test.ts` 고정물). 작성기(`PoolComposer`)는 이 값 위의 보기일 뿐이다.
import type { components } from "@/api/schema";
import type { StoragePool } from "@/api/types";
import { uniqueName } from "@/composer/suggest";
import {
  cephNameError,
  cephUserError,
  iscsiPortalError,
  iscsiTargetError,
  lvmNameError,
  nfsExportError,
  nfsOptionsError,
  nfsServerError,
  rbdConfError,
  zfsDatasetError,
} from "@/storage/pools";
import { validName } from "@/vms/form";

export type PoolKind = StoragePool["spec"]["backend"]["kind"];
export const POOL_KINDS: readonly PoolKind[] = [
  "dir",
  "nfs",
  "lvm-thin",
  "zfs",
  "rbd",
  "lvm-shared",
];

export interface PoolForm {
  name: string;
  /** 이름을 사람이 고치기 전(종류를 바꾸면 이름도 따라 바뀜) */
  nameAuto: boolean;
  kind: PoolKind;
  path: string;
  shared: boolean;
  backups: boolean;
  nfsServer: string;
  nfsExport: string;
  nfsOptions: string;
  vg: string;
  thinpool: string;
  dataset: string;
  cephPool: string;
  namespace: string;
  cephUser: string;
  cephConf: string;
  iscsi: boolean;
  portal: string;
  target: string;
  /** 고른 노드 id(비면 모든 노드) */
  nodes: string[];
  /** 폴더 id(루트는 "") */
  folder: string;
}

/** 종류별 첫 이름 */
const KIND_NAME: Record<PoolKind, string> = {
  dir: "local",
  nfs: "nfs",
  "lvm-thin": "thin",
  zfs: "zfs",
  rbd: "ceph",
  "lvm-shared": "san",
};

export const autoPoolName = (kind: PoolKind, taken: Iterable<string>) =>
  uniqueName(KIND_NAME[kind], taken);

export function emptyPoolForm(taken: Iterable<string> = [], folder = ""): PoolForm {
  return {
    name: autoPoolName("dir", taken),
    nameAuto: true,
    kind: "dir",
    path: "",
    shared: false,
    backups: false,
    nfsServer: "",
    nfsExport: "",
    nfsOptions: "",
    vg: "",
    thinpool: "",
    dataset: "",
    cephPool: "",
    namespace: "",
    cephUser: "",
    cephConf: "",
    iscsi: false,
    portal: "",
    target: "",
    nodes: [],
    folder,
  };
}

/** 종류 바꾸기: 이름이 자동이면 그 종류의 이름으로(다른 칸은 남김 — 옛 폼처럼 되돌아오면 그대로) */
export function withKind(form: PoolForm, kind: PoolKind, taken: Iterable<string>): PoolForm {
  return {
    ...form,
    kind,
    ...(form.nameAuto && { name: autoPoolName(kind, taken) }),
  };
}

/** 디렉터리·NFS 풀만 백업·ISO를 담는다 */
export const holdsFiles = (kind: PoolKind) => kind === "dir" || kind === "nfs";

/** 칸 → 오류 번역 키(옛 `submit`의 검사 그대로). `known`은 지금 있는 노드 id다. */
export function poolErrors(form: PoolForm, known: readonly string[]): Record<string, string> {
  const found: Record<string, string> = {};
  const { kind } = form;
  if (!validName(form.name)) {
    found.name = "forms.name";
  }
  if (kind === "dir" && !form.path.startsWith("/")) {
    found.path = "storageCreate.pools.errors.path";
  }
  const add = (field: string, error: string | undefined) => {
    if (error) {
      found[field] = error;
    }
  };
  if (kind === "nfs") {
    add("server", nfsServerError(form.nfsServer));
    add("export", nfsExportError(form.nfsExport));
    add("options", form.nfsOptions === "" ? undefined : nfsOptionsError(form.nfsOptions));
  }
  if (kind === "lvm-thin") {
    add("vg", lvmNameError(form.vg));
    add("thinpool", lvmNameError(form.thinpool));
  }
  if (kind === "lvm-shared") {
    add("vg", lvmNameError(form.vg));
    // iSCSI를 고르지 않았으면 포털·타깃은 보지 않고 보내지도 않는다.
    add("portal", form.iscsi ? iscsiPortalError(form.portal) : undefined);
    add("target", form.iscsi ? iscsiTargetError(form.target) : undefined);
  }
  if (kind === "zfs") {
    add("dataset", zfsDatasetError(form.dataset));
  }
  if (kind === "rbd") {
    add("cephPool", cephNameError(form.cephPool));
    // 네임스페이스·사용자·conf는 비우면 보내지 않는다(Ceph 기본값).
    add("namespace", form.namespace === "" ? undefined : cephNameError(form.namespace));
    add("cephUser", form.cephUser === "" ? undefined : cephUserError(form.cephUser));
    add("cephConf", form.cephConf === "" ? undefined : rbdConfError(form.cephConf));
  }
  // 고른 노드가 모두 목록에서 빠졌으면 빈 목록(모든 노드)으로 보내지 않는다.
  if (form.nodes.length > 0 && !form.nodes.some((id) => known.includes(id))) {
    found.nodes = "storageCreate.pools.errors.nodesGone";
  }
  return found;
}

export type CreatePoolRequest = components["schemas"]["CreateRequest_StoragePoolSpec"];

/** 검사한 값의 만들기 본문(옛 `submit` 그대로). 고른 뒤 목록에서 빠진 노드는 보내지 않는다. */
export function poolRequest(form: PoolForm, known: readonly string[]): CreatePoolRequest {
  const { kind } = form;
  // NFS·RBD·공유 LVM 풀의 `shared`는 보내지 않는다(서버가 늘 공유로 둔다). 빈 옵션은 커널 기본값이다.
  // LVM-thin·ZFS 풀은 노드 로컬이라 `shared`를 보내지 않는다.
  const sharedDir = kind === "dir" && form.shared;
  const backend =
    kind === "dir"
      ? { kind, path: form.path }
      : kind === "lvm-thin"
        ? { kind, vg: form.vg, thinpool: form.thinpool }
        : kind === "zfs"
          ? { kind, dataset: form.dataset }
          : kind === "lvm-shared"
            ? {
                kind,
                vg: form.vg,
                ...(form.iscsi && { iscsi: { portal: form.portal, target: form.target } }),
              }
            : kind === "rbd"
              ? {
                  kind,
                  pool: form.cephPool,
                  ...(form.namespace !== "" && { namespace: form.namespace }),
                  ...(form.cephUser !== "" && { user: form.cephUser }),
                  ...(form.cephConf !== "" && { conf: form.cephConf }),
                }
              : {
                  kind,
                  server: form.nfsServer,
                  export: form.nfsExport,
                  ...(form.nfsOptions !== "" && { options: form.nfsOptions }),
                };
  // 디렉터리·NFS 풀만 백업을 담는다. 끈 풀은 보내지 않는다.
  const backupPool = holdsFiles(kind) && form.backups;
  const spec = {
    backend,
    nodes: form.nodes.filter((id) => known.includes(id)),
    ...(sharedDir && { shared: true }),
    ...(backupPool && { backups: true }),
  };
  return { name: form.name, spec: { ...spec, ...(form.folder && { folder: form.folder }) } };
}

/**
 * 비슷하게 만들기(설계 §7): 종류·연결·노드·쓰임·폴더를 베끼고 이름은 겹치지 않게. 같은 자리를 두 풀이 나눠 쓰지 않게 그 자리의
 * 마지막 칸(디렉터리 경로·NFS 내보내기·thin pool·데이터셋·RBD 네임스페이스·공유 VG)은 비운다 — 사람이 새 자리를 넣는다.
 */
export function poolFormFrom(pool: StoragePool, taken: Iterable<string>): PoolForm {
  const b = pool.spec.backend;
  const form: PoolForm = {
    ...emptyPoolForm(),
    name: uniqueName(pool.name, taken),
    nameAuto: false,
    kind: b.kind,
    shared: pool.spec.shared === true,
    backups: pool.spec.backups === true,
    nodes: [...(pool.spec.nodes ?? [])],
    folder: pool.spec.folder ?? "",
  };
  switch (b.kind) {
    case "nfs":
      return { ...form, nfsServer: b.server, nfsOptions: b.options ?? "" };
    case "lvm-thin":
      return { ...form, vg: b.vg };
    case "rbd":
      return { ...form, cephPool: b.pool, cephUser: b.user ?? "", cephConf: b.conf ?? "" };
    case "lvm-shared":
      return {
        ...form,
        iscsi: b.iscsi !== undefined && b.iscsi !== null,
        portal: b.iscsi?.portal ?? "",
        target: b.iscsi?.target ?? "",
      };
    default:
      return form;
  }
}

/** 내장 프리셋 셋(설계 §7): 노드 로컬 디렉터리, NFS 공유(디스크·ISO·백업), Ceph RBD — 값만 채운다 */
export const POOL_PRESETS: readonly {
  id: string;
  apply(form: PoolForm, taken: Iterable<string>): PoolForm;
}[] = [
  {
    id: "local-dir",
    apply: (f, taken) => ({
      ...withKind(f, "dir", taken),
      path: f.path || "/var/lib/orbivisor/pool",
      shared: false,
    }),
  },
  {
    id: "nfs-share",
    apply: (f, taken) => ({ ...withKind(f, "nfs", taken), backups: true }),
  },
  {
    id: "ceph-rbd",
    apply: (f, taken) => ({ ...withKind(f, "rbd", taken), cephPool: f.cephPool || "rbd" }),
  },
];
