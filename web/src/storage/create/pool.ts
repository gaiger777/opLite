// 풀 만들기의 값·검사·요청(만들기 개편 CX-3): 옛 서랍(`PoolsPage`의 `CreatePoolDialog`)의 상태와 `submit`을 순수 함수로 옮겼다 —
// 같은 값이면 요청 바이트가 같다(`pool.test.ts` 고정물). 작성기(`PoolComposer`)는 이 값 위의 보기일 뿐이다.
import type { components } from "@/api/schema";
import type { StoragePool } from "@/api/types";
import { uniqueName } from "@/composer/suggest";
import {
  cephfsPathError,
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
  holdsFiles,
  type PoolKind,
} from "@/storage/pools";
import {
  type ChapInput,
  chapBody,
  chapErrors,
  EMPTY_CHAP,
  nqnError,
  nvmeAuthBody,
  nvmeKeyErrors,
} from "@/storage/san";
import { poolWipe, type WipeMode } from "@/storage/wipe";
import { validName } from "@/vms/form";

export type { PoolKind };

export const POOL_KINDS: readonly PoolKind[] = [
  "dir",
  "nfs",
  "lvm-thin",
  "zfs",
  "rbd",
  "cephfs",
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
  /** CephFS 파일 시스템 이름과 그 안의 폴더(비면 맨 위) */
  cephFs: string;
  cephfsPath: string;
  cephUser: string;
  cephConf: string;
  iscsi: boolean;
  portal: string;
  target: string;
  /** 더 로그인할 포털(계획 91 — 모든 노드가 `iscsi-chap`을 알 때만 보냄) */
  portals: string[];
  /** CHAP 인증을 씀(계획 91 — 위와 같음) */
  chapOn: boolean;
  /** CHAP 사용자·비밀. 비밀은 이 값(메모리)에만 있다 — 초안·비슷하게·프리셋에 남기지 않고 요청 보기는 가린다. */
  chap: ChapInput;
  /** NVMe/TCP로 붙음(계획 181 — `iscsi`와 함께 켜지 않는다) */
  nvme: boolean;
  nvmePortals: string[];
  nqn: string;
  /** DH-HMAC-CHAP 인증을 씀. 키는 CHAP 비밀처럼 이 값(메모리)에만 있다. */
  nvmeAuth: boolean;
  nvmeKey: string;
  /** 배열의 키(비우면 배열은 증명하지 않음) */
  nvmeMutualKey: string;
  /** 고른 노드 id(비면 모든 노드) */
  nodes: string[];
  /** 폴더 id(루트는 "") */
  folder: string;
  /** 지울 때 데이터 지우기(계획 127-5 — `none`이면 보내지 않음) */
  wipe: WipeMode;
}

/** 종류별 첫 이름 */
const KIND_NAME: Record<PoolKind, string> = {
  dir: "local",
  nfs: "nfs",
  "lvm-thin": "thin",
  zfs: "zfs",
  rbd: "ceph",
  cephfs: "cephfs",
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
    cephFs: "",
    cephfsPath: "",
    cephUser: "",
    cephConf: "",
    iscsi: false,
    portal: "",
    target: "",
    portals: [],
    chapOn: false,
    chap: EMPTY_CHAP,
    nvme: false,
    nvmePortals: [],
    nqn: "",
    nvmeAuth: false,
    nvmeKey: "",
    nvmeMutualKey: "",
    nodes: [],
    folder,
    wipe: "none",
  };
}

/** 공유 LVM의 접속 */
export type SanLink = "none" | "iscsi" | "nvme";
export const sanLink = (f: PoolForm): SanLink => (f.nvme ? "nvme" : f.iscsi ? "iscsi" : "none");

/** 종류 바꾸기: 이름이 자동이면 그 종류의 이름으로(다른 칸은 남김 — 옛 폼처럼 되돌아오면 그대로) */
export function withKind(form: PoolForm, kind: PoolKind, taken: Iterable<string>): PoolForm {
  return {
    ...form,
    kind,
    ...(form.nameAuto && { name: autoPoolName(kind, taken) }),
  };
}

/** CHAP 칸 → 오류 칸 이름(`chap.user` 꼴) */
const CHAP_FIELDS: readonly (keyof ChapInput)[] = ["user", "secret", "mutualUser", "mutualSecret"];

/** 접속 칸만의 오류(LUN 찾기는 볼륨 그룹 이름 없이 한다) */
export function sanLinkErrors(form: PoolForm, san: boolean): Record<string, string> {
  const found: Record<string, string> = {};
  const add = (field: string, error: string | undefined) => {
    if (error) {
      found[field] = error;
    }
  };
  // 고르지 않은 접속의 칸은 보지 않고 보내지도 않는다.
  if (sanLink(form) === "iscsi") {
    add("portal", iscsiPortalError(form.portal));
    add("target", iscsiTargetError(form.target));
    if (san && form.chapOn) {
      const chap = chapErrors(form.chap);
      for (const field of CHAP_FIELDS) {
        add(`chap.${field}`, chap[field]);
      }
    }
  }
  if (sanLink(form) === "nvme") {
    add("nvmePortals", form.nvmePortals.length === 0 ? "san.errors.nvmePortalNone" : undefined);
    add("nqn", nqnError(form.nqn));
    if (form.nvmeAuth) {
      const keys = nvmeKeyErrors(form.nvmeKey, form.nvmeMutualKey);
      add("nvmeKey", keys.key);
      add("nvmeMutualKey", keys.mutual);
    }
  }
  return found;
}

/** 접속 요청 조각(`iscsi`나 `nvme` — 풀 만들기와 LUN 찾기가 같은 꼴을 보낸다) */
export function sanLinkBody(form: PoolForm, san: boolean) {
  switch (sanLink(form)) {
    case "iscsi":
      return {
        iscsi: {
          portal: form.portal,
          target: form.target,
          ...(san && form.portals.length > 0 && { portals: form.portals }),
          ...(san && form.chapOn && { chap: chapBody(form.chap) }),
        },
      };
    case "nvme":
      return {
        nvme: {
          portals: form.nvmePortals,
          nqn: form.nqn,
          ...(form.nvmeAuth && { auth: nvmeAuthBody(form.nvmeKey, form.nvmeMutualKey) }),
        },
      };
    default:
      return {};
  }
}

/**
 * 칸 → 오류 번역 키(옛 `submit`의 검사 그대로). `known`은 지금 있는 노드 id다. `san`은 모든 노드가 `iscsi-chap`을 아는지 —
 * 아니면 CHAP·추가 포털 칸을 보지도 보내지도 않는다(계획 91).
 */
export function poolErrors(
  form: PoolForm,
  known: readonly string[],
  san = false,
): Record<string, string> {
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
    Object.assign(found, sanLinkErrors(form, san));
  }
  if (kind === "zfs") {
    add("dataset", zfsDatasetError(form.dataset));
  }
  if (kind === "rbd") {
    add("cephPool", cephNameError(form.cephPool));
    // 네임스페이스·폴더·사용자·conf는 비우면 보내지 않는다(Ceph 기본값).
    add("namespace", form.namespace === "" ? undefined : cephNameError(form.namespace));
  }
  if (kind === "cephfs") {
    add("cephFs", cephNameError(form.cephFs));
    add("cephfsPath", form.cephfsPath === "" ? undefined : cephfsPathError(form.cephfsPath));
  }
  if (kind === "rbd" || kind === "cephfs") {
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

/**
 * 검사한 값의 만들기 본문(옛 `submit` 그대로). 고른 뒤 목록에서 빠진 노드는 보내지 않는다. 추가 포털·CHAP은 `san`이고 쓸 때만
 * 보낸다(옛 꼴 그대로 — 계획 91 완료 기준 1).
 */
export function poolRequest(
  form: PoolForm,
  known: readonly string[],
  san = false,
): CreatePoolRequest {
  const { kind } = form;
  // NFS·RBD·CephFS·공유 LVM 풀의 `shared`는 보내지 않는다(서버가 늘 공유로 둔다). 빈 옵션은 커널 기본값이다.
  // LVM-thin·ZFS 풀은 노드 로컬이라 `shared`를 보내지 않는다.
  const sharedDir = kind === "dir" && form.shared;
  const cephClient = {
    ...(form.cephUser !== "" && { user: form.cephUser }),
    ...(form.cephConf !== "" && { conf: form.cephConf }),
  };
  const backend =
    kind === "dir"
      ? { kind, path: form.path }
      : kind === "lvm-thin"
        ? { kind, vg: form.vg, thinpool: form.thinpool }
        : kind === "zfs"
          ? { kind, dataset: form.dataset }
          : kind === "lvm-shared"
            ? { kind, vg: form.vg, ...sanLinkBody(form, san) }
            : kind === "rbd"
              ? {
                  kind,
                  pool: form.cephPool,
                  ...(form.namespace !== "" && { namespace: form.namespace }),
                  ...cephClient,
                }
              : kind === "cephfs"
                ? {
                    kind,
                    fs: form.cephFs,
                    ...(form.cephfsPath !== "" && { path: form.cephfsPath }),
                    ...cephClient,
                  }
                : {
                    kind,
                    server: form.nfsServer,
                    export: form.nfsExport,
                    ...(form.nfsOptions !== "" && { options: form.nfsOptions }),
                  };
  // 파일을 두는 풀만 백업을 담는다. 끈 풀은 보내지 않는다.
  const backupPool = holdsFiles(kind) && form.backups;
  const spec = {
    backend,
    nodes: form.nodes.filter((id) => known.includes(id)),
    ...(sharedDir && { shared: true }),
    ...(backupPool && { backups: true }),
    ...(form.wipe !== "none" && { wipe_on_delete: form.wipe }),
  };
  return { name: form.name, spec: { ...spec, ...(form.folder && { folder: form.folder }) } };
}

/** 요청의 CHAP 비밀과 NVMe 키를 가린 사본(요청 보기) */
export function maskChap(req: CreatePoolRequest): CreatePoolRequest {
  const b = req.spec.backend;
  if (b.kind === "lvm-shared" && b.nvme?.auth) {
    const auth = { key: "***", ...(b.nvme.auth.mutual && { mutual: { key: "***" } }) };
    return { ...req, spec: { ...req.spec, backend: { ...b, nvme: { ...b.nvme, auth } } } };
  }
  const chap = b.kind === "lvm-shared" ? b.iscsi?.chap : undefined;
  if (b.kind !== "lvm-shared" || !b.iscsi || !chap) {
    return req;
  }
  return {
    ...req,
    spec: {
      ...req.spec,
      backend: {
        ...b,
        iscsi: {
          ...b.iscsi,
          chap: {
            ...chap,
            secret: "***",
            ...(chap.mutual && { mutual: { ...chap.mutual, secret: "***" } }),
          },
        },
      },
    },
  };
}

/**
 * 비슷하게 만들기(설계 §7): 종류·연결·노드·쓰임·폴더를 베끼고 이름은 겹치지 않게. 같은 자리를 두 풀이 나눠 쓰지 않게 그 자리의
 * 마지막 칸(디렉터리 경로·NFS 내보내기·thin pool·데이터셋·RBD 네임스페이스·CephFS 폴더·공유 VG)은 비운다 — 사람이 새 자리를 넣는다.
 * CHAP은 켜짐·사용자만 베끼고 비밀은 비운다(보기에 없고, 베끼지도 않는다 — 다시 넣는다).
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
    wipe: poolWipe(pool),
  };
  switch (b.kind) {
    case "nfs":
      return { ...form, nfsServer: b.server, nfsOptions: b.options ?? "" };
    case "lvm-thin":
      return { ...form, vg: b.vg };
    case "rbd":
      return { ...form, cephPool: b.pool, cephUser: b.user ?? "", cephConf: b.conf ?? "" };
    case "cephfs":
      return { ...form, cephFs: b.fs, cephUser: b.user ?? "", cephConf: b.conf ?? "" };
    case "lvm-shared":
      return {
        ...form,
        iscsi: b.iscsi !== undefined && b.iscsi !== null,
        portal: b.iscsi?.portal ?? "",
        target: b.iscsi?.target ?? "",
        portals: [...(b.iscsi?.portals ?? [])],
        chapOn: !!b.iscsi?.chap,
        chap: {
          ...EMPTY_CHAP,
          user: b.iscsi?.chap?.user ?? "",
          mutual: !!b.iscsi?.chap?.mutual,
          mutualUser: b.iscsi?.chap?.mutual?.user ?? "",
        },
        nvme: !!b.nvme,
        nvmePortals: [...(b.nvme?.portals ?? [])],
        nqn: b.nvme?.nqn ?? "",
        nvmeAuth: !!b.nvme?.auth,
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
