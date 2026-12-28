// 포트 미러링(계획 183)의 질의와 폼 값 → 본문.
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { type Scope, watchScopeOf } from "@/flows/model";

type Schemas = components["schemas"];
export type PortMirror = Schemas["PortMirrorView"];
export type MirrorSpec = Schemas["PortMirrorSpec"];
export type MirrorProblem = Schemas["MirrorProblem"];
export type MirrorDirection = Schemas["MirrorDirection"];
export type MirrorProtocol = Schemas["MirrorProtocol"];

export const MIRRORS_KEY = ["port-mirrors"] as const;
export const DIRECTIONS = ["both", "out", "in"] as const satisfies readonly MirrorDirection[];
export const PROTOCOLS = ["erspan", "erspan3", "gre"] as const satisfies readonly MirrorProtocol[];

/** 노드의 상태(복사 중·실패)는 노드 보고에서 오므로 자주 다시 읽는다. */
export function useMirrors(enabled: boolean) {
  return useQuery({
    queryKey: MIRRORS_KEY,
    queryFn: () => call(api.GET("/port-mirrors")),
    select: (list) => list.items,
    enabled,
    refetchInterval: 10_000,
  });
}

/** 복사할 수 있는 NIC(사용자 모드 네트워크는 tap이 없다) */
export function mirrorNics(vm: Vm | undefined): { mac: string; index: number }[] {
  return (vm?.spec.nics ?? []).flatMap((n, index) =>
    n.mac && n.network !== "user" ? [{ mac: n.mac, index }] : [],
  );
}

export type MirrorState = "active" | "idle" | "failed" | "expired";

export function mirrorState(m: PortMirror): MirrorState {
  if (m.expired) {
    return "expired";
  }
  if (m.nodes.some((n) => n.error)) {
    return "failed";
  }
  return m.nodes.some((n) => n.nics > 0) ? "active" : "idle";
}

export interface MirrorValues {
  scope: Scope;
  /** 원본 NIC의 MAC(빈 글이면 모든 NIC) */
  sourceMac: string;
  to: "vm" | "collector";
  vm: string;
  mac: string;
  address: string;
  protocol: MirrorProtocol;
  session: string;
  direction: MirrorDirection;
  limit: string;
  hours: string;
}

const whole = (text: string, max: number) => /^\d+$/.test(text) && +text >= 1 && +text <= max;
const IPV4 = /^(25[0-5]|2[0-4]\d|1?\d?\d)(\.(25[0-5]|2[0-4]\d|1?\d?\d)){3}$/;

/** 칸마다의 오류 문구 키 */
export function mirrorErrors(v: MirrorValues, editing: boolean) {
  const collector = !editing && v.to === "collector";
  return {
    source:
      !editing && (v.scope.kind === "all" || v.scope.id === "")
        ? "mirrors.errors.source"
        : undefined,
    vm: !editing && v.to === "vm" && !(v.vm && v.mac) ? "mirrors.errors.vm" : undefined,
    address: collector && !IPV4.test(v.address.trim()) ? "mirrors.errors.address" : undefined,
    session:
      collector && !whole(v.session, v.protocol === "gre" ? 0xffff_ffff : 1023)
        ? "mirrors.errors.session"
        : undefined,
    limit: whole(v.limit, 100_000) ? undefined : "mirrors.errors.limit",
    hours: v.hours === "" || whole(v.hours, 87_600) ? undefined : "mirrors.errors.hours",
  };
}

/** 새 미러링이거나, `from`이 있으면 방향·한도·종료만 바꾼 본문 */
export function mirrorSpec(v: MirrorValues, from?: MirrorSpec, now = Date.now()): MirrorSpec {
  const change = {
    direction: v.direction,
    limit_mbps: Number(v.limit),
    ...(v.hours !== "" && { until: Math.floor(now / 1000) + Number(v.hours) * 3600 }),
  };
  if (from) {
    return { ...from, ...change };
  }
  return {
    source: watchScopeOf(v.scope)!,
    ...(v.scope.kind === "vm" && v.sourceMac && { source_mac: v.sourceMac }),
    destination:
      v.to === "vm"
        ? { kind: "vm", vm: v.vm, mac: v.mac }
        : {
            kind: "collector",
            address: v.address.trim(),
            protocol: v.protocol,
            id: Number(v.session),
          },
    ...change,
  };
}
