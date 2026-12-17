// IP 지도(계획 124 §6.1): IPv4 범위의 칸마다 망 주소·브로드캐스트·게이트웨이·쓰는 주소(`GET /networks/{key}/ip-map`)·빈
// 주소를 정하고, 여러 대면 고른 주소부터 차례로 쓸 빈 주소를 밝힌다. 화면 없이 시험하는 순수 모듈이다.

/** 한 화면에 칸으로 그리는 가장 넓은 범위(`/22` — 1,024칸). 더 넓으면 `/24` 묶음을 먼저 고른다. */
export const GRID_WIDEST = 22;

export type CellState = "network" | "broadcast" | "gateway" | "used" | "free" | "picked";

export interface Cell {
  ip: string;
  /** 범위 안의 번호(망 주소 0부터) */
  offset: number;
  /** 칸 글(`.37`, `/24`보다 넓으면 `.1.37`) */
  label: string;
  state: CellState;
  /** 쓰는 VM(볼 수 있을 때) */
  vm?: string;
}

export interface UsedIp {
  ip: string;
  vm?: string | null;
}

/** IPv4 주소 → 수(틀리면 null) */
export function ipToNum(ip: string): number | null {
  const parts = ip.trim().split(".");
  if (parts.length !== 4 || parts.some((p) => !/^\d{1,3}$/.test(p) || Number(p) > 255)) {
    return null;
  }
  return parts.reduce((n, p) => n * 256 + Number(p), 0);
}

export function numToIp(n: number): string {
  return [24, 16, 8, 0].map((s) => Math.floor(n / 2 ** s) % 256).join(".");
}

/** `a.b.c.d/p` → 망 주소 수와 접두사(틀리면 null) */
export function parseCidr(cidr: string): { base: number; prefix: number } | null {
  const [addr, p] = cidr.split("/");
  const n = addr === undefined ? null : ipToNum(addr);
  const prefix = Number(p);
  if (n === null || !Number.isInteger(prefix) || prefix < 0 || prefix > 32) {
    return null;
  }
  const size = 2 ** (32 - prefix);
  return { base: n - (n % size), prefix };
}

/** 주소와 접두사가 든 범위(`192.168.0.150`, 24 → `192.168.0.0/24`) */
export function cidrOf(ip: string, prefix: number): string | null {
  const n = ipToNum(ip);
  if (n === null || prefix < 0 || prefix > 32) {
    return null;
  }
  const size = 2 ** (32 - prefix);
  return `${numToIp(n - (n % size))}/${prefix}`;
}

/** `/22`보다 넓은 범위의 `/24` 묶음들(먼저 고름) */
export function blocks(cidr: string): string[] {
  const c = parseCidr(cidr);
  if (!c || c.prefix >= GRID_WIDEST) {
    return [];
  }
  const n = 2 ** (24 - c.prefix);
  return Array.from({ length: n }, (_, i) => `${numToIp(c.base + i * 256)}/24`);
}

/**
 * 칸들: 범위(`/22`~`/30`)의 주소마다 상태. `pick`(고른 시작 주소)과 `count`가 있으면 그 주소부터 빈 주소 `count`개를 `picked`로
 * 밝힌다(여러 대 — 서버의 차례와 같다: 게이트웨이·쓰는 주소를 건너뛰고 브로드캐스트 앞에서 멈춤). 망 범위가 아니면 빈 목록.
 */
export function cells(
  cidr: string,
  used: readonly UsedIp[],
  gateway: string | null,
  pick: string | null = null,
  count = 1,
): Cell[] {
  const c = parseCidr(cidr);
  if (!c || c.prefix < GRID_WIDEST || c.prefix > 30) {
    return [];
  }
  const size = 2 ** (32 - c.prefix);
  const taken = new Map<number, UsedIp>();
  for (const u of used) {
    const n = ipToNum(u.ip);
    if (n !== null) {
      taken.set(n, u);
    }
  }
  const gw = gateway ? ipToNum(gateway) : null;
  const wide = c.prefix < 24;
  const out: Cell[] = Array.from({ length: size }, (_, offset) => {
    const n = c.base + offset;
    const ip = numToIp(n);
    const [, , o3, o4] = ip.split(".");
    const label = wide ? `.${o3}.${o4}` : `.${o4}`;
    const u = taken.get(n);
    const state: CellState =
      offset === 0
        ? "network"
        : offset === size - 1
          ? "broadcast"
          : n === gw
            ? "gateway"
            : u
              ? "used"
              : "free";
    return { ip, offset, label, state, ...(u?.vm && { vm: u.vm }) };
  });
  const start = pick === null ? null : ipToNum(pick);
  if (start !== null && start >= c.base && start < c.base + size) {
    let left = Math.max(count, 1);
    for (let i = start - c.base; i < size && left > 0; i++) {
      const cell = out[i];
      if (cell?.state === "free") {
        cell.state = "picked";
        left--;
      }
    }
  }
  return out;
}

/** 고른 주소부터 빈 주소가 `count`개 모자라는 수(0이면 넉넉함) */
export function shortBy(list: readonly Cell[], count: number): number {
  return Math.max(0, count - list.filter((c) => c.state === "picked").length);
}
