// VM 한 줄의 사실(VM 목록 2차 — 2026-12-03 사용자): 주소와 주소를 모르는 까닭, 네트워크, 디스크 수·크기, 게스트 OS, 레이블,
// 만든 시각. VM 목록의 열과 홈 "VM별 사용량"이 같은 셈을 쓴다.
import { useQueries, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";

import { useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { vmAddresses } from "@/vms/addresses";
import {
  agentChannel,
  fetchGuest,
  type GuestInfoResponse,
  guestAddresses,
  guestKey,
  guestOs,
} from "@/vms/guest";

/**
 * 주소를 모르는 까닭(문구 `vms.ip.reason.<까닭>`, 풀이 `vms.ip.tip.<까닭>`): NIC 없음 · 꺼져 있음 · 게스트 에이전트 채널 없음 ·
 * 채널은 있는데 에이전트가 답하지 않음 · 답했는데 주소 없음 · 읽는 중 · 노드에 닿지 못함(옛 노드 포함)
 */
export type IpReason = "noNic" | "stopped" | "noAgent" | "silent" | "none" | "reading" | "unknown";

export interface IpFacts {
  /** 고정(cloud-init)·SDN·게스트가 알린 주소(프리픽스 없이, 겹침 없이) */
  addresses: string[];
  /** 주소가 없을 때만 그 까닭 */
  reason: IpReason | null;
}

const running = (vm: Vm) => vm.status.phase === "running" || vm.status.phase === "migrating";

/**
 * VM의 주소와, 없으면 그 까닭. `guest`는 그 VM의 지금 게스트 정보 답(아직 없으면 `undefined`). 꺼진 VM의 옛 답은 쓰지 않는다.
 */
export function ipFacts(vm: Vm, guest: GuestInfoResponse | undefined): IpFacts {
  const on = running(vm);
  const info = on && guest?.state === "answered" ? guest.info : undefined;
  const addresses = vmAddresses(vm, info ? guestAddresses(info) : []);
  if (addresses.length > 0) return { addresses, reason: null };
  let reason: IpReason;
  if ((vm.spec.nics ?? []).length === 0) reason = "noNic";
  else if (!on) reason = "stopped";
  else if (!agentChannel(vm)) reason = "noAgent";
  else if (!guest) reason = "reading";
  else if (guest.state === "answered") reason = "none";
  else if (guest.state === "no_agent") reason = "silent";
  else if (guest.state === "not_running") reason = "stopped";
  else reason = "unknown";
  return { addresses, reason };
}

/** 이 VM의 게스트 정보를 물을 만한가: 돌고 있고 에이전트 채널이 있다(그 밖은 서버가 까닭만 답한다 — 묻지 않는다). */
export const asksGuest = (vm: Vm) => running(vm) && agentChannel(vm);

/**
 * 보이는 VM들의 게스트 정보(주소·OS). 돌고 에이전트 채널이 있는 VM만 묻는다 — 노드가 60초마다 모아 둔 캐시를 읽을 뿐이라
 * 게스트에 묻지 않는다(`refresh` 없음). 키는 상세 화면의 게스트 탭·미리 보기와 같다(한 번 읽은 것을 함께 쓴다). 묻지 않는
 * VM(다른 쪽·채널 없음)은 이미 읽어 둔 답(그 VM의 지금 노드·상태의 키)만 쓴다.
 */
export function useGuestInfos(vms: readonly Vm[]): (vm: Vm) => GuestInfoResponse | undefined {
  const queryClient = useQueryClient();
  const client = useApi();
  const asked = vms.filter(asksGuest);
  const results = useQueries({
    queries: asked.map((vm) => ({
      queryKey: guestKey(vm),
      queryFn: () => fetchGuest(vm, false, client),
      refetchInterval: 60_000,
      refetchIntervalInBackground: false,
      staleTime: 30_000,
    })),
  });
  const key = asked.map((vm) => guestKey(vm).join("/")).join(",");
  const stamp = results.map((r) => r.dataUpdatedAt).join(",");
  return useMemo(() => {
    const byKey = new Map(asked.map((vm, i) => [guestKey(vm).join("/"), results[i]?.data]));
    return (vm: Vm) =>
      byKey.get(guestKey(vm).join("/")) ??
      queryClient.getQueryData<GuestInfoResponse>(guestKey(vm));
    // 묻는 VM(키)과 답이 바뀔 때만 새로 만든다
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, stamp]);
}

/** 게스트 안에서 본 메모리(MiB). 도는 VM의 Orbivisor 에이전트가 알릴 때만 있다. */
export function guestMemory(
  vm: Vm,
  guest: GuestInfoResponse | undefined,
): { used: number; total: number } | null {
  const m = running(vm) && guest?.state === "answered" ? guest.info?.metrics : undefined;
  if (!m || m.mem_total <= 0) return null;
  const mib = 1024 * 1024;
  return { used: Math.max(0, m.mem_total - m.mem_available) / mib, total: m.mem_total / mib };
}

/**
 * 게스트 OS(`Ubuntu 24.04`): 도는 VM은 지금 에이전트의 답, 그 밖(꺼진 VM·아직 읽는 중)은 서버가 VM status에 남긴 마지막 OS
 * (`status.guest_os`). 에이전트가 한 번도 답하지 않았으면(옛 노드가 켠 VM 포함) 없다.
 */
export function osOf(vm: Vm, guest: GuestInfoResponse | undefined): string | null {
  const now = running(vm) && guest?.state === "answered" && guest.info ? guestOs(guest.info) : null;
  return now ?? vm.status.guest_os ?? null;
}

/** QEMU를 켠 시각(`status.started_at`) — 켜져 있는 동안만 서버가 둔다. 이 판 전에 켠 VM은 다시 켤 때까지 없다. */
export function startedOf(vm: Vm): Date | null {
  return vm.status.started_at == null ? null : new Date(vm.status.started_at);
}

/** NIC가 붙은 네트워크 이름(차례대로, 겹침 없이) */
export function networksOf(vm: Vm): string[] {
  return [...new Set((vm.spec.nics ?? []).map((nic) => nic.network))];
}

/** 디스크 수와 크기 합. 볼륨을 읽을 수 없으면 크기는 `null`(서버 `VmAlloc.disk_bytes`와 같은 셈) */
export function disksOf(
  vm: Vm,
  sizes: ReadonlyMap<string, number> | null,
): { count: number; bytes: number | null } {
  const disks = vm.spec.disks ?? [];
  return {
    count: disks.length,
    bytes: sizes ? disks.reduce((sum, d) => sum + (sizes.get(d.volume) ?? 0), 0) : null,
  };
}

/** 사용자가 단 레이블(`key=value`, 값이 없으면 `key`). 제품이 쓰는 `orbivisor.io/` 레이블은 뺀다. */
export function tagsOf(vm: Vm): string[] {
  return Object.entries(vm.labels ?? {})
    .filter(([key]) => !key.startsWith("orbivisor.io/"))
    .map(([key, value]) => (value ? `${key}=${value}` : key))
    .sort();
}

/** 만든 시각(리소스 id는 UUIDv7 — 만든 때의 시각을 담는다) */
export const createdOf = (vm: Vm): Date => uuidTime(vm.id);
