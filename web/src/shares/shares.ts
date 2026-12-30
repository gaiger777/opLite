// 공유 폴더(계획 194)의 질의와 셈: 풀 가르기, 상태, 폼 검사, 게스트에서 칠 마운트 명령.
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { StoragePool, Vm } from "@/api/types";
import { gibToBytes } from "@/vms/form";

type Schemas = components["schemas"];
export type SharedFolder = Awaited<ReturnType<typeof fetchShares>>["items"][number];
export type VmShare = Schemas["VmShare"];

/** 서버 `node::SHARED_FOLDERS` */
export const SHARES_FEATURE = "shared-folders";
/** 서버 `share::MAX_PER_VM`·`MAX_TAG`·`MAX_OWNER` */
export const MAX_PER_VM = 4;
const MAX_TAG = 36;
const MAX_OWNER = 65_535;

export const SHARES_KEY = ["shares"] as const;

const fetchShares = () => call(api.GET("/shares"));

/** 크기와 준비는 Task가 끝난 뒤 바뀌므로 자주 다시 읽는다. */
export function useShares(enabled: boolean) {
  return useQuery({
    queryKey: SHARES_KEY,
    queryFn: fetchShares,
    select: (list) => list.items,
    enabled,
    refetchInterval: 5_000,
  });
}

/** 공유 폴더를 둘 수 있는 풀(CephFS·NFS) */
export function sharePools(pools: readonly StoragePool[]): StoragePool[] {
  return pools.filter((p) => ["cephfs", "nfs"].includes(p.spec.backend.kind));
}

/** Orbivisor가 만든 CephFS인지(서버 `managed_fs`). 크기 제한과 스냅샷은 여기서만 된다. */
export function managedFs(pool: StoragePool | undefined): boolean {
  const b = pool?.spec.backend;
  return b?.kind === "cephfs" && !b.path && /^orbivisor-fs(-\d+)?$/.test(b.user ?? "");
}

export type ShareState = "ready" | "creating" | "deleting" | "failed";

export function shareState({ status }: SharedFolder): ShareState {
  if (status.deleting) {
    return status.error ? "failed" : "deleting";
  }
  if (status.error) {
    return "failed";
  }
  return status.ready ? "ready" : "creating";
}

/** 붙인 VM: 스펙에 있거나, 스펙에서 떼었어도 도는 QEMU가 아직 쓰는 것(서버 `share::in_use`) */
export function usersOf(share: string, vms: readonly Vm[]): Vm[] {
  return vms.filter((vm) =>
    [...(vm.spec.shares ?? []), ...(vm.status.hardware?.shares ?? [])].some(
      (s) => s.share === share,
    ),
  );
}

export interface ShareValues {
  /** 크기 제한(GiB). 비면 제한 없음 */
  limit: string;
  scheduled: boolean;
  hours: string;
  keep: string;
}

const whole = (text: string, min: number, max: number) =>
  /^\d{1,6}$/.test(text) && +text >= min && +text <= max;

export function shareErrors(v: ShareValues) {
  return {
    // 서버의 가장 작은 제한은 1 MiB다.
    limit:
      v.limit !== "" && !((gibToBytes(v.limit) ?? 0) >= 2 ** 20)
        ? "shares.errors.limit"
        : undefined,
    hours: v.scheduled && !whole(v.hours, 1, 168) ? "shares.errors.hours" : undefined,
    keep: v.scheduled && !whole(v.keep, 1, 99) ? "shares.errors.keep" : undefined,
  };
}

/** 크기 제한과 일정의 본문. 비운 값은 null이다(`PATCH`에서 푼다). */
export function shareLimits(v: ShareValues) {
  return {
    quota_bytes: v.limit === "" ? null : gibToBytes(v.limit)!,
    snapshots: v.scheduled ? { every_hours: Number(v.hours), keep: Number(v.keep) } : null,
  };
}

/** 공유 폴더 이름에서 지은 태그. 쓰는 것과 겹치면 번호를 붙인다. */
export function tagFor(name: string, taken: readonly string[]): string {
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9-]/g, "-")
      .slice(0, MAX_TAG - 3) || "share";
  let tag = base;
  for (let n = 2; taken.includes(tag); n++) {
    tag = `${base}-${n}`;
  }
  return tag;
}

export interface AttachValues {
  share: string;
  tag: string;
  readOnly: boolean;
  mapped: boolean;
  uid: string;
  gid: string;
}

export function attachErrors(v: AttachValues, attached: readonly VmShare[]) {
  const owner = v.mapped && !(whole(v.uid, 0, MAX_OWNER) && whole(v.gid, 0, MAX_OWNER));
  return {
    share: v.share === "" ? "shares.errors.share" : undefined,
    tag: !/^[a-z0-9-]{1,36}$/.test(v.tag)
      ? "shares.errors.tag"
      : attached.some((s) => s.tag === v.tag)
        ? "shares.errors.tagTaken"
        : undefined,
    owner: owner ? "shares.errors.owner" : undefined,
  };
}

export type VmShareState = "attached" | "pending" | "detaching" | "failed" | "off";

/** VM 화면의 줄: 스펙의 것과, 떼었지만 전원을 끌 때까지 남는 것 */
export function vmShareRows(vm: Vm): { share: VmShare; state: VmShareState }[] {
  const spec = vm.spec.shares ?? [];
  const running = vm.status.hardware?.shares;
  const failed = vm.status.failed_shares ?? [];
  const same = (a: VmShare, b: VmShare) =>
    a.share === b.share &&
    a.tag === b.tag &&
    !!a.read_only === !!b.read_only &&
    a.owner?.uid === b.owner?.uid &&
    a.owner?.gid === b.owner?.gid;
  return [
    ...spec.map((share) => ({
      share,
      state: !running
        ? ("off" as const)
        : !running.some((r) => same(r, share))
          ? ("pending" as const)
          : failed.includes(share.tag)
            ? ("failed" as const)
            : ("attached" as const),
    })),
    ...(running ?? [])
      .filter((r) => !spec.some((s) => s.share === r.share))
      .map((share) => ({ share, state: "detaching" as const })),
  ];
}

/** 게스트 OS에 맞는 마운트 명령(Windows는 WinFsp와 virtio-win의 VirtioFS 드라이버가 있어야 한다) */
export function mountCommand(windows: boolean, { tag, read_only }: VmShare): string {
  return windows
    ? `"C:\\Program Files\\Virtio-Win\\VioFS\\virtiofs.exe" -t ${tag} -m Z:`
    : `sudo mkdir -p /mnt/${tag} && sudo mount -t virtiofs ${read_only ? "-o ro " : ""}${tag} /mnt/${tag}`;
}

/** 부팅할 때마다 마운트할 `/etc/fstab` 줄 */
export function fstabLine({ tag, read_only }: VmShare): string {
  return `${tag} /mnt/${tag} virtiofs ${read_only ? "ro," : ""}nofail 0 0`;
}
