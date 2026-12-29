import type { components } from "@/api/schema";
import type { PlacementMode } from "@/api/types";

type Schemas = components["schemas"];
export type StorageBalanceStatus = Schemas["StorageBalanceStatus"];
export type StorageBalanceSettings = Schemas["StorageBalanceSettings"];
export type StorageBalancePatch = Schemas["StorageBalancePatch"];
export type StoragePlace = Schemas["StoragePlace"];
export type StorageMove = Schemas["StorageMove"];

/** `GET /storage-balance`의 캐시 키(리더의 메모리라 watch가 없다) */
export const BALANCE_KEY = ["storage-balance"] as const;

/** 서버의 기본값과 범위(`orbivisor-types::storage_balance`) */
const DEFAULT_THRESHOLD = 80;
const DEFAULT_DAYS = 14;

export interface BalanceForm {
  mode: PlacementMode;
  threshold: string;
  days: string;
  groups: { name: string; pools: string[] }[];
}

/** 저장된 설정의 폼 값. 서버는 기본값을 쓰지 않는다. */
export function balanceForm(s: Partial<StorageBalanceSettings> | undefined): BalanceForm {
  return {
    mode: s?.mode ?? "recommend",
    threshold: String(s?.threshold ?? DEFAULT_THRESHOLD),
    days: String(s?.days ?? DEFAULT_DAYS),
    groups: s?.groups ?? [],
  };
}

function whole(text: string, min: number, max: number): boolean {
  const n = Number(text);
  return /^\d+$/.test(text) && n >= min && n <= max;
}

/** 칸마다의 오류(번역 키의 끝) — 서버의 검사와 같다 */
export function balanceErrors(f: BalanceForm) {
  const names = f.groups.map((g) => g.name);
  const named = names.every((n) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(n));
  return {
    threshold: whole(f.threshold, 50, 95) ? undefined : "threshold",
    days: whole(f.days, 0, 90) ? undefined : "days",
    groups:
      !named || new Set(names).size < names.length
        ? "groupName"
        : f.groups.some((g) => g.pools.length < 2)
          ? "groupPools"
          : undefined,
  };
}

/** 바꾼 값만 담은 설정 바꾸기. 바뀐 것이 없으면 빈 객체 */
export function balancePatch(form: BalanceForm, current: BalanceForm): StorageBalancePatch {
  return {
    ...(form.mode !== current.mode && { mode: form.mode }),
    ...(form.threshold !== current.threshold && { threshold: Number(form.threshold) }),
    ...(form.days !== current.days && { days: Number(form.days) }),
    ...(JSON.stringify(form.groups) !== JSON.stringify(current.groups) && {
      groups: form.groups,
    }),
  };
}

/** 자리의 상태(칩) */
export function placeState(p: StoragePlace): "ok" | "high" | "filling" | "notReady" {
  return p.ready ? (p.reason ?? "ok") : "notReady";
}
