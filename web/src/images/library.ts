// 이미지 라이브러리(계획 116 — 설계 §2): 이미지는 풀의 디스크 볼륨에 레이블 `orbivisor.io/role=image`를 붙인 것이다. VM은 이미지를
// 붙이지 않고 같은 풀에 복사해 쓰고, 복사본에 `orbivisor.io/image=<이미지>`를 남겨 "이 이미지로 만든 VM"을 센다.
import type { Node, StoragePool, Vm, Volume } from "@/api/types";
import { isShared, usableOn } from "@/storage/pools";

/** 서버 `orbivisor_types::storage::ROLE_LABEL` */
export const ROLE_LABEL = "orbivisor.io/role";
/** VM 디스크로 복사할 때 남기는 원본 이미지 이름 */
export const FROM_IMAGE_LABEL = "orbivisor.io/image";

/** 이미지 볼륨인지(디스크이고 이미지 표시) */
export function isImage(volume: Pick<Volume, "labels" | "spec">): boolean {
  return volume.spec.content !== "iso" && volume.labels?.[ROLE_LABEL] === "image";
}

/** 이미지 볼륨만, 이름 순 */
export function imageVolumes(volumes: readonly Volume[]): Volume[] {
  return volumes.filter(isImage).sort((a, b) => a.name.localeCompare(b.name));
}

/** 이미지 저장소 추천 차례: 공유 파일(NFS·공유 디렉터리) → 공유 블록(Ceph RBD·공유 LVM) → 로컬 */
export type StoreRank = "sharedFile" | "sharedBlock" | "local";

export function storeRank(pool: StoragePool): StoreRank {
  const kind = pool.spec.backend.kind;
  if (kind === "nfs" || (kind === "dir" && pool.spec.shared === true)) {
    return "sharedFile";
  }
  return isShared(pool) ? "sharedBlock" : "local";
}

const RANKS: StoreRank[] = ["sharedFile", "sharedBlock", "local"];

/**
 * 이미지 저장소로 권할 풀: 백업 풀이 아닌 풀을 차례(공유 파일 → 공유 블록 → 로컬), 같은 차례면 여유가 큰 것, 이름 순으로. 이미지는
 * 읽기만 하고 여러 VM이 되풀이해 쓰므로 공유 위치가 맞고, 블록 풀은 형식 변환이 필요해 첫 선택이 아니다(설계 §2 이유).
 */
export function recommendStore(pools: readonly StoragePool[]): StoragePool | undefined {
  const candidates = pools.filter((p) => p.spec.backups !== true);
  const list = candidates.length > 0 ? candidates : [...pools];
  return [...list].sort(
    (a, b) =>
      RANKS.indexOf(storeRank(a)) - RANKS.indexOf(storeRank(b)) ||
      (b.status.available_bytes ?? -1) - (a.status.available_bytes ?? -1) ||
      a.name.localeCompare(b.name),
  )[0];
}

/** 이미지 저장소: 설정 값이 있는 풀이면 그것, 아니면 추천 */
export function imageStore(
  pools: readonly StoragePool[],
  configured: string | undefined,
): { pool: StoragePool; configured: boolean } | undefined {
  const set = configured ? pools.find((p) => p.name === configured) : undefined;
  if (set) {
    return { pool: set, configured: true };
  }
  const best = recommendStore(pools);
  return best && { pool: best, configured: false };
}

/** 이미지가 있는 곳: 공유 풀이면 모든 노드(`shared`), 로컬 풀이면 그 노드 이름(모르면 null) */
export type Where = { shared: true } | { shared: false; node: string | null };

export function whereOf(
  volume: Pick<Volume, "spec" | "status">,
  pools: readonly StoragePool[],
  nodes: readonly Node[],
): Where {
  const pool = pools.find((p) => p.name === volume.spec.pool);
  if (!pool || isShared(pool)) {
    return { shared: true };
  }
  const node = nodes.find((n) => n.id === volume.status.node);
  return { shared: false, node: node?.name ?? null };
}

/** 이 이미지로 만든 VM 이름(복사본 레이블 `orbivisor.io/image`가 이 이미지인 볼륨을 디스크로 가진 VM), 이름 순 */
export function vmsFromImage(
  image: string,
  vms: readonly Vm[],
  volumes: readonly Volume[],
): string[] {
  const copies = new Set(
    volumes.filter((v) => v.labels?.[FROM_IMAGE_LABEL] === image).map((v) => v.name),
  );
  return vms
    .filter((vm) => (vm.spec.disks ?? []).some((d) => copies.has(d.volume)))
    .map((vm) => vm.name)
    .sort((a, b) => a.localeCompare(b));
}

/** 이 이미지의 복사본을 둘 수 있는 노드(로컬 풀이면 이미지가 있는 노드만) — VM이 놓일 곳 */
export function nodesForImage(
  volume: Pick<Volume, "spec" | "status">,
  pools: readonly StoragePool[],
  nodes: readonly Node[],
): Node[] {
  const pool = pools.find((p) => p.name === volume.spec.pool);
  if (!pool) {
    return [];
  }
  return nodes.filter((n) => usableOn(pool, n) && (isShared(pool) || n.id === volume.status.node));
}

/**
 * 파일 이름이 OS 이미지처럼 보이는지(데이터 디스크 올리기에서 이미지 화면을 권할 때): 배포판 이름이나 `cloud`·`generic`·
 * `server` 같은 낱말이 있다.
 */
export function looksLikeOsImage(file: string): boolean {
  return /(ubuntu|debian|rocky|alma|centos|rhel|fedora|suse|oracle|windows|win(10|11|20\d\d)|alpine|arch|freebsd|cloud|generic|server)/i.test(
    file,
  );
}
