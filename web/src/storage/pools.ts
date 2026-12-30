import type { components } from "@/api/schema";
import type { Node, StoragePool } from "@/api/types";

export type PoolKind = StoragePool["spec"]["backend"]["kind"];
export type PoolState = components["schemas"]["PoolState"];
type ImageFormat = components["schemas"]["ImageFormat"];

/**
 * 디렉터리 풀은 경로, NFS 풀은 `server:/export`(IPv6는 `[addr]:/export`), LVM-thin 풀은 `VG/THINPOOL`,
 * ZFS 풀은 데이터셋, RBD 풀은 `POOL[/NAMESPACE]`, CephFS 풀은 `FS[:/경로]`, 공유 LVM 풀은 `VG`(iSCSI면 `VG @ PORTAL TARGET`)
 */
export function poolLocation(pool: StoragePool): string {
  const b = pool.spec.backend;
  if (b.kind === "dir") {
    return b.path;
  }
  if (b.kind === "lvm-thin") {
    return `${b.vg}/${b.thinpool}`;
  }
  if (b.kind === "zfs") {
    return b.dataset;
  }
  if (b.kind === "rbd") {
    return b.namespace ? `${b.pool}/${b.namespace}` : b.pool;
  }
  if (b.kind === "cephfs") {
    return b.path ? `${b.fs}:${b.path}` : b.fs;
  }
  if (b.kind === "lvm-shared") {
    return b.iscsi ? `${b.vg} @ ${b.iscsi.portal} ${b.iscsi.target}` : b.vg;
  }
  return b.server.includes(":") ? `[${b.server}]:${b.export}` : `${b.server}:${b.export}`;
}

/** 모든 노드가 같은 데이터를 보는 풀인지. NFS·RBD·CephFS·공유 LVM 풀은 늘 공유다(서버의 `is_shared`). */
export function isShared(pool: StoragePool): boolean {
  const kind = pool.spec.backend.kind;
  return pool.spec.shared === true || SHARED_KINDS.includes(kind);
}

/** 늘 공유인 종류 */
export const SHARED_KINDS: readonly PoolKind[] = ["nfs", "rbd", "cephfs", "lvm-shared"];

/** 파일을 두는 종류(디렉터리·NFS·CephFS — 서버의 `file_root`가 있는 풀): ISO·백업·내보내기와 가져오기 폴더를 담는다. */
export const holdsFiles = (kind: PoolKind) => kind === "dir" || kind === "nfs" || kind === "cephfs";

/**
 * NFS 서버 입력 오류(번역 키). 서버처럼 공백·`,`·`/`·`[`·`]`가 없고 `-`로 시작하지 않아야 한다.
 * `:`는 IPv6 주소에 쓰므로 여기서 막지 않는다(나머지는 서버가 본다).
 */
export function nfsServerError(server: string): string | undefined {
  return server === "" || server.startsWith("-") || /[\s,/[\]]/.test(server)
    ? "pools.errors.server"
    : undefined;
}

/** LVM이 내부 LV 이름에 쓰므로 이름에 담을 수 없는 문자열(서버의 `LVM_RESERVED`) */
const LVM_RESERVED = [
  "_cdata",
  "_cmeta",
  "_corig",
  "_mimage",
  "_mlog",
  "_pmspare",
  "_rimage",
  "_rmeta",
  "_tdata",
  "_tmeta",
  "_vorigin",
  "_vdata",
];

/**
 * LVM 이름(VG, thin pool) 입력 오류(번역 키). 서버처럼 `A-Za-z0-9+_.-`의 1–127자이고 `-`로
 * 시작하지 않아야 한다. LVM이 받지 않는 이름(`.`·`..`, `snapshot`·`pvmove`로 시작, 예약어를 담은
 * 것)도 안 된다.
 */
export function lvmNameError(name: string): string | undefined {
  const ok =
    /^[A-Za-z0-9+_.][A-Za-z0-9+_.-]{0,126}$/.test(name) &&
    name !== "." &&
    name !== ".." &&
    !name.startsWith("snapshot") &&
    !name.startsWith("pvmove") &&
    !LVM_RESERVED.some((r) => name.includes(r));
  return ok ? undefined : "pools.errors.lvmName";
}

/**
 * ZFS 데이터셋 입력 오류(번역 키). 서버처럼 177자 이하이고 `/`로 나뉜 구성 요소가 비지 않으며,
 * 구성 요소는 `A-Za-z0-9_.:-`로만 되고 `-`로 시작하지 않으며 `.`·`..`이 아니다. 첫 구성 요소(풀
 * 이름)는 문자로 시작한다.
 */
export function zfsDatasetError(dataset: string): string | undefined {
  const ok =
    dataset.length <= 177 &&
    /^[A-Za-z]/.test(dataset) &&
    dataset
      .split("/")
      .every(
        (part) => /^[A-Za-z0-9_.:][A-Za-z0-9_.:-]*$/.test(part) && part !== "." && part !== "..",
      );
  return ok ? undefined : "pools.errors.zfsDataset";
}

/**
 * Ceph 이름(풀, 네임스페이스, 사용자) 입력 오류(번역 키). 서버처럼 `A-Za-z0-9_.-`의 1–63자이고
 * `-`로 시작하지 않아야 한다.
 */
export function cephNameError(name: string): string | undefined {
  return /^[A-Za-z0-9_.][A-Za-z0-9_.-]{0,62}$/.test(name) ? undefined : "pools.errors.rbdName";
}

/**
 * Ceph 사용자 입력 오류(번역 키). 이름 규칙([`cephNameError`])에 더해, 서버처럼 `client.` 없이 써야
 * 한다(`rbd --id`와 QEMU가 접두어 없는 id를 받는다).
 */
export function cephUserError(user: string): string | undefined {
  return cephNameError(user) ?? (user.startsWith("client.") ? "pools.errors.cephUser" : undefined);
}

/**
 * ceph.conf 경로 입력 오류(번역 키). 서버처럼 절대 경로이고 제어 문자와 `,`·`:`·`=`가 없어야
 * 한다(QEMU 옵션 문자열에 들어간다).
 */
export function rbdConfError(conf: string): string | undefined {
  return !conf.startsWith("/") || hasControl(conf) || /[,:=]/.test(conf)
    ? "pools.errors.rbdConf"
    : undefined;
}

/** CephFS 안 폴더 입력 오류(번역 키). 서버처럼 절대 경로이고 `..`·쉼표·제어 문자가 없어야 한다. */
export function cephfsPathError(path: string): string | undefined {
  return !path.startsWith("/") ||
    path.split("/").includes("..") ||
    path.includes(",") ||
    hasControl(path)
    ? "pools.errors.cephfsPath"
    : undefined;
}

/** 포트(`:` 없이)가 서버처럼 숫자만으로 된 1–65535인지 */
function validPort(port: string): boolean {
  return /^[0-9]+$/.test(port) && Number(port) >= 1 && Number(port) <= 65535;
}

/** 대괄호 없는 IPv6 주소인지(서버의 `Ipv6Addr`처럼 브라우저의 URL 파서로 읽어 본다) */
export function validIpv6(addr: string): boolean {
  if (!/^[0-9A-Fa-f:.]+$/.test(addr)) return false;
  try {
    new URL(`http://[${addr}]/`);
    return true;
  } catch {
    return false;
  }
}

/**
 * iSCSI 포털 입력 오류(번역 키). 서버처럼 `호스트[:포트]` 또는 `[IPv6][:포트]`이고 포트는 1–65535다.
 * 호스트는 `-`로 시작하지 않고 공백·`:`·`,`·`/`·`[`·`]` 없는 ASCII다.
 */
export function iscsiPortalError(portal: string): string | undefined {
  let hostOk: boolean;
  let port: string;
  if (portal.startsWith("[")) {
    const end = portal.indexOf("]");
    const addr = end < 0 ? "" : portal.slice(1, end);
    hostOk = end >= 0 && validIpv6(addr);
    port = end < 0 ? "" : portal.slice(end + 1);
  } else {
    const colon = portal.indexOf(":");
    const host = colon < 0 ? portal : portal.slice(0, colon);
    hostOk = host !== "" && !host.startsWith("-") && /^[!-~]+$/.test(host) && !/[,/[\]]/.test(host);
    port = colon < 0 ? "" : portal.slice(colon);
  }
  const portOk = port === "" || (port.startsWith(":") && validPort(port.slice(1)));
  return hostOk && portOk ? undefined : "pools.errors.portal";
}

/**
 * iSCSI 타깃 이름 입력 오류(번역 키). 서버처럼 `iqn.`·`eui.`·`naa.`로 시작하고 소문자·숫자·`.`·`:`·`-`로만
 * 된 223자 이하여야 한다.
 */
export function iscsiTargetError(target: string): string | undefined {
  return target.length <= 223 && /^(iqn|eui|naa)\.[a-z0-9.:-]+$/.test(target)
    ? undefined
    : "pools.errors.target";
}

/** 디스크 스냅샷을 블록 스냅샷으로 두는 풀(LVM-thin, ZFS, RBD)의 종류. 아니면(파일 풀, 모름) `undefined`. */
export function blockSnapshotKind(
  pool: StoragePool | undefined,
): "lvm-thin" | "zfs" | "rbd" | undefined {
  const kind = pool?.spec.backend.kind;
  return kind === "lvm-thin" || kind === "zfs" || kind === "rbd" ? kind : undefined;
}

/**
 * 풀에 둘 수 있는 볼륨 형식. 첫 값이 기본값이고 스냅샷을 담는 형식이다(서버의
 * `pool_formats`·`pool_kind_supports_snapshots`). 블록 풀(LVM-thin, ZFS, RBD)은 raw만 둔다. 공유 LVM 풀은 모든 노드가
 * LV 위 qcow2를 알면(`sharedQcow2` — 기능 `lvm-shared-qcow2`, 계획 91) qcow2(기본)·raw, 아니면 raw만. 풀을 모르면 파일 풀처럼 본다.
 */
export function poolFormats(
  pool: StoragePool | undefined,
  sharedQcow2 = false,
): [ImageFormat, ...ImageFormat[]] {
  if (pool?.spec.backend.kind === "lvm-shared") {
    return sharedQcow2 ? ["qcow2", "raw"] : ["raw"];
  }
  return blockSnapshotKind(pool) ? ["raw"] : ["qcow2", "raw"];
}

/** 서버의 `char::is_control`처럼 C0·C1 제어 문자와 DEL */
function hasControl(text: string): boolean {
  return [...text].some((c) => {
    const code = c.charCodeAt(0);
    return code < 0x20 || (code >= 0x7f && code <= 0x9f);
  });
}

/** NFS 내보내기 입력 오류(번역 키). 서버처럼 절대 경로이고 제어 문자가 없어야 한다. */
export function nfsExportError(path: string): string | undefined {
  return !path.startsWith("/") || hasControl(path) ? "pools.errors.export" : undefined;
}

/** 서버가 받지 않는 마운트 옵션(`=` 앞 이름, 대소문자 무시). 서버의 `denied_option`과 같다. */
const DENIED_OPTIONS = ["bind", "rbind", "remount", "move", "suid", "dev", "exec", "helper", "bg"];

/**
 * NFS 마운트 옵션 입력 오류(번역 키). 서버처럼 비어 있지 않은 쉼표 목록이고, 공백·제어 문자와
 * 마운트의 성격을 바꾸는 옵션(`bind`, `remount`, `exec`, `x-*` 등)이 없어야 한다.
 */
export function nfsOptionsError(options: string): string | undefined {
  const denied = options.split(",").some((option) => {
    const [name = ""] = option.toLowerCase().split("=");
    return DENIED_OPTIONS.includes(name) || name.startsWith("x-");
  });
  return options === "" || /\s/.test(options) || hasControl(options) || denied
    ? "pools.errors.options"
    : undefined;
}

/** 노드가 알린 이 풀의 상태. 같은 이름의 다른 풀(`pool_id`가 다름)의 상태는 없는 것으로 본다. */
function poolStateOn(pool: StoragePool, node: Node): PoolState | undefined {
  const state = node.status.pools[pool.name];
  return state?.pool_id === pool.id ? state : undefined;
}

/**
 * 이 노드에서 풀을 쓸 수 있는지. 서버의 `pool_usable_on`(위트니스가 아니고 노드 목록이 허용하고
 * 준비됐다고 알림 — 디렉터리 풀은 알리지 않았어도 됨)에 노드가 온라인일 것을 더한다.
 */
export function usableOn(pool: StoragePool, node: Node): boolean {
  const listed = pool.spec.nodes ?? [];
  if (
    node.spec.witness ||
    !node.status.online ||
    (listed.length > 0 && !listed.includes(node.id))
  ) {
    return false;
  }
  const state = poolStateOn(pool, node);
  return state === undefined ? pool.spec.backend.kind === "dir" : state.ready;
}

/** 노드 `nodeId`에서 쓸 수 있는 풀들. 노드를 아직 모르면(읽는 중) 없다. */
export function poolsUsableOn(
  pools: StoragePool[],
  nodes: Node[],
  nodeId: string | undefined,
): StoragePool[] {
  const node = nodes.find((n) => n.id === nodeId);
  return node === undefined ? [] : pools.filter((p) => usableOn(p, node));
}

/** 온라인 노드 가운데 하나에서라도 풀을 쓸 수 있는지(서버가 볼륨을 만들 노드를 고를 수 있는지) */
export function poolUsableSomewhere(pool: StoragePool, nodes: Node[]): boolean {
  return nodes.some((n) => usableOn(pool, n));
}

/**
 * 노드 `nodeId`에서 고를 수 있는 풀. 노드를 읽지 못하는 사용자(루트 `cluster.read`가 없는 폴더 사용자)는 `nodes`가
 * null이다: 노드 상태로 거르지 않고 보이는 풀을 모두 내고, 쓸 수 없는 풀은 서버가 `pool_not_on_node`·
 * `pool_unavailable`로 막는다.
 */
export function choosablePoolsOn(
  pools: StoragePool[],
  nodes: Node[] | null,
  nodeId: string | undefined,
): StoragePool[] {
  return nodes === null ? pools : poolsUsableOn(pools, nodes, nodeId);
}

/** 어느 노드에서라도 고를 수 있는 풀. `nodes`가 null이면 `choosablePoolsOn`처럼 모두다. */
export function choosablePools(pools: StoragePool[], nodes: Node[] | null): StoragePool[] {
  return nodes === null ? pools : pools.filter((p) => poolUsableSomewhere(p, nodes));
}

/**
 * 풀을 쓸 수 있는 노드와 그 노드가 알린 풀 상태. 노드 목록이 비었으면 위트니스가 아닌 모든 노드다.
 * 꺼진 노드는 `offline`이다.
 */
export function poolNodes(
  pool: StoragePool,
  nodes: Node[],
): { id: string; name: string; state: PoolState | undefined; offline: boolean }[] {
  const listed = pool.spec.nodes ?? [];
  const ids = listed.length === 0 ? nodes.filter((n) => !n.spec.witness).map((n) => n.id) : listed;
  return ids.map((id) => {
    const node = nodes.find((n) => n.id === id);
    return {
      id,
      // 목록에 없는 노드는 id 끝자리로 보인다.
      name: node?.name ?? id.slice(-8),
      state: node && poolStateOn(pool, node),
      offline: node !== undefined && !node.status.online,
    };
  });
}

/**
 * 노드가 알린 풀 용량. 공유 풀은 첫 준비된 온라인 노드의 값 하나(`node`는 null), 로컬 풀은 준비된
 * 온라인 노드마다. 전체·남은 공간은 풀이 놓인 파일시스템의 값이다 — 같은 장치(`device`)에 있는 그 노드의 다른 준비된 풀
 * (`sharedWith`, 이름 순)과 같은 디스크를 나눠 쓴다. `data`는 풀 자체가 쓴 바이트(노드가 알렸으면).
 */
export function poolCapacity(
  pool: StoragePool,
  nodes: Node[],
): {
  node: string | null;
  free: number;
  total: number;
  data?: number;
  device?: string;
  sharedWith: string[];
}[] {
  const ready = poolNodes(pool, nodes).flatMap(({ id, name, state, offline }) => {
    if (offline || !state?.ready) return [];
    const device = state.device;
    const others = nodes.find((n) => n.id === id)?.status.pools ?? {};
    const sharedWith = device
      ? Object.entries(others)
          .filter(([other, s]) => other !== pool.name && s.ready && s.device === device)
          .map(([other]) => other)
          .sort()
      : [];
    return [
      {
        node: name,
        free: state.available_bytes,
        total: state.total_bytes,
        data: state.data_bytes,
        device,
        sharedWith,
      },
    ];
  });
  return isShared(pool) ? ready.slice(0, 1).map((c) => ({ ...c, node: null })) : ready;
}

/** 풀 줄의 상태(노드마다의 상태를 하나로): 모두 준비됨 · 일부 · 준비 안 됨 · 모두 꺼짐 · 알린 상태 없음 */
export type PoolHealth = "ready" | "partial" | "notReady" | "offline" | "unknown";
export const POOL_HEALTHS: readonly PoolHealth[] = [
  "ready",
  "partial",
  "notReady",
  "offline",
  "unknown",
];

export function poolHealth(nodes: ReturnType<typeof poolNodes>): {
  health: PoolHealth;
  ready: number;
  total: number;
} {
  const total = nodes.length;
  const ready = nodes.filter((n) => !n.offline && n.state?.ready).length;
  const health: PoolHealth =
    total === 0
      ? "unknown"
      : ready === total
        ? "ready"
        : ready > 0
          ? "partial"
          : nodes.some((n) => !n.offline && n.state && !n.state.ready)
            ? "notReady"
            : nodes.every((n) => n.offline)
              ? "offline"
              : "unknown";
  return { health, ready, total };
}

/** `poolCapacity`의 값 가운데 가장 찬 것(사용 비율) — 노드마다 다른 로컬 풀의 목록 칸 */
export function fullestCapacity<C extends { free: number; total: number }>(
  caps: readonly C[],
): C | undefined {
  const ratio = (c: C) => (c.total > 0 ? (c.total - c.free) / c.total : -1);
  return caps.reduce<C | undefined>(
    (a, c) => (a === undefined || ratio(c) > ratio(a) ? c : a),
    undefined,
  );
}
