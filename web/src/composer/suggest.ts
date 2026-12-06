// 똑똑한 기본값(만들기 개편 설계 §6): 순수 함수라 지금 화면이 이미 읽은 목록만 쓴다(새 API 없음). 고르는 값은 "자동" 칩에 이유를
// 달 수 있게 `Auto`(값 + 이유 번역 키 `composer.why.*` + 값)로 돌려준다. 자동으로 만들지는 않는다 — 늘 사람이 만들기를 누른다.
import type { components } from "@/api/schema";
import type { Network, Node, StoragePool } from "@/api/types";
import { isShared, poolCapacity, usableOn } from "@/storage/pools";

type IpRange = components["schemas"]["IpRange"];

/** 자동으로 고른 값과 그 이유(`composer.why.<why>`, 문구에 넣을 값 `vars`) */
export interface Auto<T> {
  value: T;
  why: string;
  vars?: Record<string, string | number>;
}

/** 서버의 리소스 이름 규칙(`validate_name`): 1~63자의 영문 소문자·숫자·`-`, `-`로 시작하거나 끝나지 않음 */
export const NAME_MAX = 63;

// ---- 이름 ----

/** 글을 이름 규칙에 맞춘다(소문자, 그 밖의 글자는 `-`, 63자). 맞출 수 없으면 빈 문자열이다. */
export function toName(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+/, "")
    .slice(0, NAME_MAX)
    .replace(/-+$/, "");
}

/** `base`를 이름 규칙에 맞추고, 이미 있으면 `base-2`, `base-3`…(63자를 넘으면 앞을 줄인다). */
export function uniqueName(base: string, taken: Iterable<string>): string {
  const used = new Set(taken);
  const root = toName(base) || "new";
  if (!used.has(root)) {
    return root;
  }
  for (let n = 2; ; n++) {
    const suffix = `-${n}`;
    const name = `${root.slice(0, NAME_MAX - suffix.length).replace(/-+$/, "")}${suffix}`;
    if (!used.has(name)) {
      return name;
    }
  }
}

/** `prefix-1`, `prefix-2`…에서 쓰지 않은 첫 것 */
function numbered(prefix: string, used: ReadonlySet<string>): string {
  for (let n = 1; ; n++) {
    if (!used.has(`${prefix}-${n}`)) {
      return `${prefix}-${n}`;
    }
  }
}

const pad = (n: number) => String(n).padStart(2, "0");

/**
 * 종류별 첫 이름: 복제 `<vm>-clone`, 스냅샷 `YYYYMMDD-HHMM`(대량 스냅샷 규칙에서 앞머리 뺌, 이 브라우저 시각), 볼륨 `data-N`,
 * 네트워크 `net-N`, 백업 일정 `daily-<대상>`. 그 밖은 종류 이름. 늘 겹치지 않는다.
 */
export function nameFrom(
  kind: string,
  ctx: { taken: Iterable<string>; source?: string; target?: string; now?: Date },
): string {
  const used = new Set(ctx.taken);
  switch (kind) {
    case "clone":
      return uniqueName(`${ctx.source ?? "vm"}-clone`, used);
    case "snapshot": {
      const now = ctx.now ?? new Date();
      const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(
        now.getHours(),
      )}${pad(now.getMinutes())}`;
      return uniqueName(stamp, used);
    }
    case "volume":
      return numbered("data", used);
    case "network":
      return numbered("net", used);
    case "backup-job":
      return uniqueName(`daily-${ctx.target ?? "all"}`, used);
    default:
      return uniqueName(kind, used);
  }
}

// ---- 고르기 ----

/** 쓸 수 있는 것이 하나뿐이면 그것(들쭉날쭉한 "—" 시작을 없앤다). 없거나 여럿이면 null. */
export function firstOk<T>(
  list: readonly T[],
  ok: (item: T) => boolean = () => true,
): Auto<T> | null {
  const usable = list.filter(ok);
  return usable.length === 1 ? { value: usable[0]!, why: "onlyOne" } : null;
}

/**
 * 여유가 가장 큰 풀: 쓸 수 있는 풀(`ok` — 권한·용도) 가운데 노드가 알린 남은 공간(`poolCapacity` — 로컬 풀은 노드 가운데 가장 큰 값,
 * `node`를 주면 그 노드에서 쓸 수 있는 풀과 그 노드의 값)이 가장 크고, 같으면 공유 풀 먼저, 그다음 이름 순. 하나뿐이면 그것. 없으면 null.
 */
export function roomiestPool(
  pools: readonly StoragePool[],
  nodes: readonly Node[],
  opts: { ok?: (pool: StoragePool) => boolean; node?: string } = {},
): Auto<StoragePool> | null {
  const on = opts.node === undefined ? undefined : nodes.find((n) => n.id === opts.node);
  const usable = pools.filter(
    (p) => (on === undefined || usableOn(p, on)) && (opts.ok?.(p) ?? true),
  );
  if (usable.length === 0) {
    return null;
  }
  if (usable.length === 1) {
    return { value: usable[0]!, why: "onlyOne" };
  }
  const free = (p: StoragePool) => {
    const caps = poolCapacity(p, [...nodes]).filter(
      (c) => on === undefined || c.node === null || c.node === on.name,
    );
    return Math.max(p.status.available_bytes ?? -1, ...caps.map((c) => c.free));
  };
  const best = [...usable].sort(
    (a, b) =>
      free(b) - free(a) ||
      Number(isShared(b)) - Number(isShared(a)) ||
      a.name.localeCompare(b.name),
  )[0]!;
  return { value: best, why: "roomiestPool", vars: { free: free(best) } };
}

/**
 * 메모리 여유가 가장 큰 노드: 켜져 있고 정비 중·위트니스가 아닌 노드 가운데. 여유는 `freeMib[노드 이름]`, 모르면 설치 메모리.
 * 같으면 이름 순. 없으면 null.
 */
export function roomiestNode(
  nodes: readonly Node[],
  freeMib: Readonly<Record<string, number>> = {},
): Auto<Node> | null {
  const usable = nodes.filter((n) => n.status.online && !n.spec.maintenance && !n.spec.witness);
  if (usable.length === 0) {
    return null;
  }
  if (usable.length === 1) {
    return { value: usable[0]!, why: "onlyOne" };
  }
  const free = (n: Node) => freeMib[n.name] ?? n.status.memory_mib;
  const best = [...usable].sort((a, b) => free(b) - free(a) || a.name.localeCompare(b.name))[0]!;
  return { value: best, why: "roomiestNode", vars: { free: free(best) } };
}

// ---- 주소 ----

/** IPv4 점 주소 → 32비트 수. 아니면 null */
export function ip4(text: string): number | null {
  const parts = text.trim().split(".");
  if (parts.length !== 4 || parts.some((p) => !/^\d{1,3}$/.test(p) || Number(p) > 255)) {
    return null;
  }
  return parts.reduce((acc, p) => acc * 256 + Number(p), 0);
}

export function fmt4(value: number): string {
  return [24, 16, 8, 0].map((shift) => Math.floor(value / 2 ** shift) % 256).join(".");
}

/** IPv4 CIDR → [첫 주소, 끝 주소, 접두사]. IPv6·잘못된 글은 null */
export function cidr4(cidr: string): [number, number, number] | null {
  const [addr, len] = cidr.split("/");
  const prefix = Number(len);
  const base = ip4(addr ?? "");
  if (base === null || !/^\d{1,2}$/.test(len ?? "") || prefix > 32) {
    return null;
  }
  const size = 2 ** (32 - prefix);
  const start = base - (base % size);
  return [start, start + size - 1, prefix];
}

/** 네트워크들의 IPv4 서브넷(IPv6는 건너뛴다) */
function usedRanges(networks: readonly Network[]): [number, number][] {
  return networks.flatMap((n) =>
    (n.spec.subnets ?? []).flatMap((s) => {
      const c = cidr4(s.cidr);
      return c ? [[c[0], c[1]] as [number, number]] : [];
    }),
  );
}

const PRIVATE = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"].map((c) => cidr4(c)!);
const DEFAULT_BLOCK = "10.10.0.0/16";

export interface FreeCidr {
  cidr: string;
  /** 첫 호스트 주소 */
  gateway: string;
  /** /24면 DHCP 풀 `.100–.199` */
  pool?: IpRange;
}

/**
 * 있는 서브넷과 겹치지 않는 다음 `/prefix`(기본 /24). 찾는 곳은 `within`, 없으면 이미 쓰는 첫 사설 서브넷이 든 /16, 그것도 없으면
 * `10.10.0.0/16`. 게이트웨이는 첫 호스트, /24면 DHCP 풀 `.100–.199`. 꽉 찼으면 null.
 */
export function nextFreeCidr(
  networks: readonly Network[],
  opts: { prefix?: number; within?: string } = {},
): Auto<FreeCidr> | null {
  const prefix = opts.prefix ?? 24;
  const used = usedRanges(networks);
  let within = opts.within;
  if (within === undefined) {
    const inPrivate = used.find(([start]) => PRIVATE.some(([s, e]) => start >= s && start <= e));
    within = inPrivate ? `${fmt4(inPrivate[0] - (inPrivate[0] % 2 ** 16))}/16` : DEFAULT_BLOCK;
  }
  const block = cidr4(within);
  if (block === null || prefix < block[2] || prefix > 30) {
    return null;
  }
  const size = 2 ** (32 - prefix);
  for (let start = block[0]; start + size - 1 <= block[1]; start += size) {
    const end = start + size - 1;
    if (used.every(([s, e]) => end < s || start > e)) {
      return {
        value: {
          cidr: `${fmt4(start)}/${prefix}`,
          gateway: fmt4(start + 1),
          ...(prefix === 24 && { pool: { start: fmt4(start + 100), end: fmt4(start + 199) } }),
        },
        why: "nextFreeCidr",
        vars: { block: `${fmt4(block[0])}/${block[2]}` },
      };
    }
  }
  return null;
}

/** VXLAN에서 쓰인 VNI 가운데 가장 큰 것 + 1(100보다 작지 않게) */
export function nextFreeVni(networks: readonly Network[]): number {
  const used = networks.flatMap((n) => (n.spec.vxlan ? [n.spec.vxlan.vni] : []));
  return Math.max(99, ...used) + 1;
}

/** 범위들(유동 IP 풀·서브넷 풀)에서 `used`에 없는 첫 IPv4 주소. IPv6 범위는 건너뛴다. 없으면 null. */
export function nextFreeIp(ranges: readonly IpRange[], used: Iterable<string>): string | null {
  const taken = new Set([...used].flatMap((u) => ip4(u) ?? []));
  for (const range of ranges) {
    const start = ip4(range.start);
    const end = ip4(range.end);
    if (start === null || end === null) {
      continue;
    }
    for (let a = start; a <= end; a++) {
      if (!taken.has(a)) {
        return fmt4(a);
      }
    }
  }
  return null;
}

// ---- 시각 ----

const DAY = 24 * 60;
const minutes = (hhmm: string): number | null => {
  const m = /^(\d{2}):(\d{2})$/.exec(hhmm);
  return m && Number(m[1]) < 24 && Number(m[2]) < 60 ? Number(m[1]) * 60 + Number(m[2]) : null;
};

/**
 * 있는 일정(`HH:MM`)과 30분 안으로 겹치지 않는 시각: 01:00부터 30분씩 밤을 먼저(06:00까지), 그다음 하루를 돈다. 다 겹치면 01:00.
 */
export function quietTime(times: readonly string[]): Auto<string> {
  const taken = times.flatMap((t) => minutes(t) ?? []);
  const clear = (m: number) =>
    taken.every((t) => {
      const d = Math.abs(t - m) % DAY;
      return Math.min(d, DAY - d) >= 30;
    });
  for (let step = 0; step < DAY / 30; step++) {
    const m = (60 + step * 30) % DAY;
    if (clear(m)) {
      const hhmm = `${pad(Math.floor(m / 60))}:${pad(m % 60)}`;
      return { value: hhmm, why: m >= 60 && m <= 360 ? "quietNight" : "quietDay" };
    }
  }
  return { value: "01:00", why: "quietBusy" };
}

// ---- URL 추측 ----

export interface UrlGuess {
  /** 파일 이름(압축 꼬리 뺌) */
  file: string;
  os?: string;
  version?: string;
  arch?: "x86_64" | "aarch64";
  format?: "qcow2" | "raw" | "iso";
}

const UBUNTU: Record<string, string> = {
  focal: "20.04",
  jammy: "22.04",
  noble: "24.04",
  oracular: "24.10",
  plucky: "25.04",
  questing: "25.10",
};
const DEBIAN: Record<string, string> = {
  buster: "10",
  bullseye: "11",
  bookworm: "12",
  trixie: "13",
};
const OSES: [RegExp, string][] = [
  [/ubuntu/, "ubuntu"],
  [/debian/, "debian"],
  [/rocky/, "rocky"],
  [/alma/, "almalinux"],
  [/centos/, "centos"],
  [/fedora/, "fedora"],
  [/opensuse|leap|tumbleweed/, "opensuse"],
  [/alpine/, "alpine"],
  [/(^|[^a-z])(rhel|redhat)/, "rhel"],
  [/(^|[^a-z])(win|windows)(\d|[^a-z]|$)/, "windows"],
  [/freebsd/, "freebsd"],
];

/**
 * 이미지 URL의 파일 이름에서 OS·판·아키텍처·형식을 추측한다(`noble-server-cloudimg-arm64.img` → ubuntu·24.04·aarch64·qcow2).
 * 모르는 것은 비운다 — 사람이 고칠 칸의 첫 값일 뿐이다.
 */
export function fromUrl(url: string): UrlGuess {
  let path = url.trim();
  try {
    path = new URL(path).pathname;
  } catch {
    // 주소가 아니면 글 그대로
  }
  const file = decodeURIComponent(path.split("/").pop() ?? "").replace(/\.(xz|gz|bz2|zst)$/i, "");
  const s = file.toLowerCase();
  const guess: UrlGuess = { file };
  const ext = /\.([a-z0-9]+)$/.exec(s)?.[1];
  guess.format =
    ext === "iso"
      ? "iso"
      : ext === "raw"
        ? "raw"
        : ext === "qcow2" || ext === "img"
          ? "qcow2"
          : undefined;
  if (/(aarch64|arm64)/.test(s)) {
    guess.arch = "aarch64";
  } else if (/(x86_64|amd64|x64)/.test(s)) {
    guess.arch = "x86_64";
  }
  const codename = Object.keys(UBUNTU).find((c) => s.includes(c));
  const debianName = Object.keys(DEBIAN).find((c) => s.includes(c));
  guess.os = codename ? "ubuntu" : debianName ? "debian" : OSES.find(([re]) => re.test(s))?.[1];
  if (codename) {
    guess.version = UBUNTU[codename];
  } else if (debianName) {
    guess.version = DEBIAN[debianName];
  } else if (guess.os === "windows") {
    guess.version = /win(?:dows)?[-_ ]?(?:server[-_ ]?)?(\d{2,4})/.exec(s)?.[1];
  } else if (guess.os) {
    // OS 이름 뒤 첫 판 번호(`Rocky-9-…`, `debian-12-…`, `Fedora-Cloud-Base-Generic-41-1.4`, `alpine-3.20.3`)
    const after = s.slice(s.search(OSES.find(([, os]) => os === guess.os)![0]));
    const m = /[-_ ]((?:\d+)(?:\.\d+)?)(?=[-_.]|$)/.exec(after) ?? /(\d+(?:\.\d+)?)/.exec(after);
    guess.version = m?.[1];
  }
  return guess;
}

// ---- 자리 ----

/** 지금 보던 폴더(`?folder=<id>`, 인벤토리·목록 거르기). 루트·없음은 null. */
export function folderHere(search: string | URLSearchParams): string | null {
  const params = typeof search === "string" ? new URLSearchParams(search) : search;
  const folder = params.get("folder");
  return folder && folder !== "root" ? folder : null;
}
