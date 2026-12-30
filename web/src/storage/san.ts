// 계획 91(SAN 개선)의 웹 쪽 순수 함수: 기능 판정, CHAP·추가 포털 검사와 보내기 꼴, 공유 VG host_id 겹침, 공유 LVM 디스크 판정.
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";
import type { Node, StoragePool, Vm, Volume } from "@/api/types";
import { formatBytes } from "@/lib/format";
import { iscsiPortalError, type PoolState } from "@/storage/pools";

type IscsiChap = components["schemas"]["IscsiChap"];

/** 계획 91의 기능 상수(서버 `FEATURES`) — 옛 서버(모르는 노드가 있음)면 새 칸을 숨긴다 */
export const ISCSI_CHAP = "iscsi-chap";
export const LVM_SHARED_QCOW2 = "lvm-shared-qcow2";

/** 계획 194의 기능 상수: CephFS 파일 시스템과 풀 */
export const CEPH_FS = "ceph-fs";

/** 계획 181의 기능 상수: NVMe/TCP 접속, 잠금 준비, LUN 훑어보기 */
export const SAN_CONNECT = "san-connect";

/** 서버 `MAX_EXTRA_PORTALS` */
export const MAX_EXTRA_PORTALS = 7;

/**
 * 모든 노드(위트니스 포함 — 서버 `require_feature`와 같음)가 기능을 아는지. 노드를 모르거나(읽는 중·권한 없음) 비었으면 거짓 —
 * 새 칸을 숨기고 서버의 지금 길을 따른다.
 */
export function clusterHas(nodes: readonly Node[] | null | undefined, feature: string): boolean {
  return (
    !!nodes && nodes.length > 0 && nodes.every((n) => (n.status.features ?? []).includes(feature))
  );
}

/** 서버처럼 보이는 ASCII(0x21~0x7e)만인지 */
const visible = (s: string) => /^[!-~]+$/.test(s);

/** CHAP 사용자 입력 오류(번역 키): 1~255바이트 보이는 ASCII */
export function chapUserError(user: string): string | undefined {
  return user.length >= 1 && user.length <= 255 && visible(user) ? undefined : "san.errors.user";
}

/** CHAP 비밀 입력 오류(번역 키): 12~255바이트 보이는 ASCII(RFC 3720 권고 하한) */
export function chapSecretError(secret: string): string | undefined {
  return secret.length >= 12 && secret.length <= 255 && visible(secret)
    ? undefined
    : "san.errors.secret";
}

/** CHAP 입력(폼 값). 상호 칸은 `mutual`일 때만 본다. */
export interface ChapInput {
  user: string;
  secret: string;
  mutual: boolean;
  mutualUser: string;
  mutualSecret: string;
}

export const EMPTY_CHAP: ChapInput = {
  user: "",
  secret: "",
  mutual: false,
  mutualUser: "",
  mutualSecret: "",
};

/** CHAP 칸마다의 오류(번역 키). 상호 비밀은 단방향 비밀과 달라야 한다(서버 400과 같음). */
export function chapErrors(chap: ChapInput): Partial<Record<keyof ChapInput, string>> {
  const found: Partial<Record<keyof ChapInput, string>> = {};
  const user = chapUserError(chap.user);
  if (user) found.user = user;
  const secret = chapSecretError(chap.secret);
  if (secret) found.secret = secret;
  if (chap.mutual) {
    const mutualUser = chapUserError(chap.mutualUser);
    if (mutualUser) found.mutualUser = mutualUser;
    const mutualSecret =
      chapSecretError(chap.mutualSecret) ??
      (chap.mutualSecret === chap.secret ? "san.errors.sameSecret" : undefined);
    if (mutualSecret) found.mutualSecret = mutualSecret;
  }
  return found;
}

/** 보낼 `chap`(만들기 `iscsi.chap`·PATCH `iscsi_chap`) — 상호를 고르지 않았으면 `mutual`을 보내지 않는다 */
export function chapBody(chap: ChapInput): IscsiChap {
  return {
    user: chap.user,
    secret: chap.secret,
    ...(chap.mutual && { mutual: { user: chap.mutualUser, secret: chap.mutualSecret } }),
  };
}

/**
 * 추가 포털 하나를 목록에 더할 때의 오류(번역 키): 포털 꼴, 주 포털과 같음, 겹침, 7개 넘음(서버 400과 같음).
 */
export function extraPortalError(
  portal: string,
  portals: readonly string[],
  primary: string,
): string | undefined {
  return (
    iscsiPortalError(portal) ??
    (portal === primary
      ? "san.errors.portalPrimary"
      : portals.includes(portal)
        ? "san.errors.portalTaken"
        : portals.length >= MAX_EXTRA_PORTALS
          ? "san.errors.portalMax"
          : undefined)
  );
}

/** 노드 하나의 SAN 상태(풀 서랍 노드 표의 한 줄) */
export interface SanNode {
  name: string;
  state: PoolState | undefined;
}

/**
 * 같은 VG(UUID)를 보는 노드 가운데 host_id가 같은 묶음(계획 91 §9.6 — 서버 경보 `pool_lock_host_conflict`와 같은 판단).
 * 묶음마다 host_id와 노드 이름(차례 그대로).
 */
export function lockHostClashes(nodes: readonly SanNode[]): { hostId: number; nodes: string[] }[] {
  const groups = new Map<string, { hostId: number; nodes: string[] }>();
  for (const n of nodes) {
    const vg = n.state?.shared_vg;
    if (!vg || vg.host_id === undefined) continue;
    const key = `${vg.uuid}\n${vg.host_id}`;
    const group = groups.get(key) ?? { hostId: vg.host_id, nodes: [] };
    group.nodes.push(n.name);
    groups.set(key, group);
  }
  return [...groups.values()].filter((g) => g.nodes.length > 1);
}

/** 공유 LVM 풀의 볼륨인지 */
export function onSharedLvm(volume: Volume, pools: readonly StoragePool[]): boolean {
  return pools.find((p) => p.name === volume.spec.pool)?.spec.backend.kind === "lvm-shared";
}

/**
 * `allocated_bytes`가 쓴 양이 아니라 LV의 크기인 볼륨인지. 풀을 볼 수 없으면(권한, 목록을 받기 전) 크기로 짐작한다: LV는 디스크보다
 * 작지 않다.
 */
export function sizedByLv(volume: Volume, pools: readonly StoragePool[]): boolean {
  return pools.some((p) => p.name === volume.spec.pool)
    ? onSharedLvm(volume, pools)
    : (volume.status.allocated_bytes ?? 0) >= volume.spec.size_bytes;
}

/**
 * 공유 LVM 볼륨이 풀에서 차지한 공간. 이 풀의 `allocated_bytes`는 쓴 양이 아니라 LV의 크기다(서버 `volume_info`). 스냅샷을 만들면
 * LV가 디스크 크기만큼씩 늘고(서버 `snapshot_reserve`) 지운 뒤에도 회수(계획 190)하기 전에는 그대로이므로, 스냅샷이 없을 때의 크기를
 * 뺀 나머지를 스냅샷 몫으로 적는다.
 */
export function reservedText(t: TFunction, volume: Volume, lv: number): string {
  const size = volume.spec.size_bytes;
  const snapshots = lv - size - Math.max(64 * 1024 ** 2, size / 200);
  return snapshots > size / 2
    ? t("disk.reservedSnapshots", {
        size: formatBytes(lv),
        snapshots: formatBytes(snapshots),
      })
    : t("disk.reserved", { size: formatBytes(lv) });
}

/** VM 디스크 가운데 공유 LVM 풀의 볼륨(목록에 있는 것만) */
function sharedLvmDisks(
  vm: Vm,
  volumes: readonly Volume[],
  pools: readonly StoragePool[],
): Volume[] {
  return (vm.spec.disks ?? []).flatMap((d) => {
    const volume = volumes.find((v) => v.name === d.volume);
    return volume && onSharedLvm(volume, pools) ? [volume] : [];
  });
}

/** 스냅샷이 VG에서 공간을 더 잡을 수 있는 VM인지(공유 LVM qcow2 디스크가 있음 — 미리 보기를 묻는다) */
export function hasSharedLvmQcow2(
  vm: Vm,
  volumes: readonly Volume[],
  pools: readonly StoragePool[],
): boolean {
  return sharedLvmDisks(vm, volumes, pools).some((v) => v.spec.format === "qcow2");
}

/** 실행 중 백업 풀로 갈 수 없는 디스크(공유 LVM raw — 서버 409 `vm_running`) 가운데 첫 볼륨 이름 */
export function rawSharedLvmDisk(
  vm: Vm,
  volumes: readonly Volume[],
  pools: readonly StoragePool[],
): string | undefined {
  return sharedLvmDisks(vm, volumes, pools).find((v) => v.spec.format === "raw")?.name;
}

/** 서버 `MAX_NVME_PORTALS` */
export const MAX_NVME_PORTALS = 8;

/** NVMe 서브시스템 이름 입력 오류(번역 키): 서버처럼 `nqn.`으로 시작하고 쉼표 없는 보이는 ASCII 223자 이하 */
export function nqnError(nqn: string): string | undefined {
  return nqn.length >= 5 && nqn.length <= 223 && /^nqn\.[!-+\--~]+$/.test(nqn)
    ? undefined
    : "san.errors.nqn";
}

/** DH-HMAC-CHAP 키 입력 오류(번역 키): 꼴만 본다(검사합은 서버가 본다) */
export function nvmeKeyError(key: string): string | undefined {
  return /^DHHC-1:0[0-3]:[A-Za-z0-9+/]+=*:$/.test(key) ? undefined : "san.errors.nvmeKey";
}

/** NVMe 키 칸 두 개의 오류. 배열의 키는 비워도 된다. */
export function nvmeKeyErrors(key: string, mutual: string): { key?: string; mutual?: string } {
  const own = nvmeKeyError(key);
  const other =
    mutual === ""
      ? undefined
      : (nvmeKeyError(mutual) ?? (mutual === key ? "san.errors.sameKey" : undefined));
  return { ...(own && { key: own }), ...(other && { mutual: other }) };
}

/** 보낼 `auth`(만들기 `nvme.auth`·PATCH `nvme_auth`) */
export const nvmeAuthBody = (key: string, mutual: string) => ({
  key,
  ...(mutual !== "" && { mutual: { key: mutual } }),
});

/** NVMe 포털 하나를 목록에 더할 때의 오류(번역 키) */
export function nvmePortalError(portal: string, portals: readonly string[]): string | undefined {
  return (
    iscsiPortalError(portal) ??
    (portals.includes(portal)
      ? "san.errors.portalTaken"
      : portals.length >= MAX_NVME_PORTALS
        ? "san.errors.nvmePortalMax"
        : undefined)
  );
}
