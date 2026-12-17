// 여러 대 만들기(계획 124): 만들 개수·이름 틀(`web-{n}`)·첫 번호·자릿수·LAN 고정 IP 범위·노드에 나누기로 한 대 만들기 요청을
// 묶음 본문(`POST /vm-batches`·`/vm-batch-checks`)으로 바꾼다. 서버 `orbivisor_types::vm_batch`와 같은 규칙이다.
import type { components } from "@/api/schema";
import { ipamNetworkNamed } from "@/sdn/ips";
import { requests } from "@/vmBuilder/model/requests";
import type { BuilderCtx, BuilderState } from "@/vmBuilder/model/state";

type Schemas = components["schemas"];
export type VmBatchRequest = Schemas["VmBatchRequest"];
export type VmBatchCheck = Schemas["VmBatchCheck"];

/** 한 번에 만들 수 있는 대 수(서버 `MAX_BATCH`) */
export const MAX_BATCH = 100;
export const NUMBER_SLOT = "{n}";
export const NAME_SLOT = "{name}";
/** QEMU 사용자 모드 NAT(고정 주소 없음) */
const USER_NETWORK = "user";

/** LAN NIC의 고정 IPv4 범위 칸(빈 칸은 보내지 않음) */
export interface StaticForm {
  start: string;
  prefix: string;
  gateway: string;
}

export interface BatchOptions {
  count: number;
  /** 이름 틀(`{n}` 하나) */
  pattern: string;
  first: number;
  /** 0 채움 자릿수(null이면 마지막 번호의 자릿수) */
  pad: number | null;
  /** 켜진 채 만드는 대를 서로 다른 노드에 */
  spread: boolean;
  /** NIC 순번마다 LAN 고정 범위(null이면 DHCP) */
  statics: (StaticForm | null)[];
}

/** VM 이름에서 시작하는 이름 틀(`web` → `web-{n}`, 이미 `{n}`이 있으면 그대로) */
export function defaultPattern(name: string): string {
  return name.includes(NUMBER_SLOT) ? name : `${name || "vm"}-${NUMBER_SLOT}`;
}

/** 기본 자릿수: 마지막 번호의 자릿수 */
export function defaultPad(first: number, count: number): number {
  return String(first + Math.max(count, 1) - 1).length;
}

/** 이름 틀을 펼친다(`{n}`이 꼭 하나가 아니면 빈 목록). 이름 검사는 서버가 한다. */
export function expandNames(
  o: Pick<BatchOptions, "pattern" | "first" | "pad" | "count">,
): string[] {
  if (o.pattern.split(NUMBER_SLOT).length !== 2 || o.count < 1 || o.count > MAX_BATCH) {
    return [];
  }
  const pad = o.pad ?? defaultPad(o.first, o.count);
  return Array.from({ length: o.count }, (_, i) =>
    o.pattern.replace(NUMBER_SLOT, String(o.first + i).padStart(pad, "0")),
  );
}

/** NIC마다 LAN(서브넷 없는 브리지 — 고정 범위를 줄 수 있음)인지 */
export function lanNics(s: BuilderState, ctx: Pick<BuilderCtx, "networks">): boolean[] {
  return s.values.nics.map(
    (n) => n.network !== USER_NETWORK && !ipamNetworkNamed(ctx.networks, n.network),
  );
}

/** VM 이름으로 시작하는 볼륨 이름을 `{name}`으로(대마다 제 볼륨) */
function templated(volume: string, vmName: string): string {
  return vmName !== "" && volume.startsWith(`${vmName}-`)
    ? `${NAME_SLOT}${volume.slice(vmName.length)}`
    : volume;
}

/**
 * 묶음 본문: 한 대 만들기 요청(새 볼륨 → VM)의 VM 이름 자리를 `{name}`으로 바꾸고, 이름 목록·LAN 고정 범위·나누기를 더한다.
 * `names`를 주면 그 이름만(빠진 대 다시 만들기). 템플릿 바탕은 묶음이 없다(null).
 */
export function batchBody(
  s: BuilderState,
  ctx: BuilderCtx,
  o: BatchOptions,
  names: string[] = expandNames(o),
): VmBatchRequest | null {
  if (s.base.kind === "template") {
    return null;
  }
  const vmName = s.values.name;
  let spec: VmBatchRequest["spec"] | undefined;
  const volumes: VmBatchRequest["volumes"] = [];
  for (const r of requests(s, ctx)) {
    if (r.path === "/volumes") {
      volumes.push({ ...r.body, name: templated(r.body.name, vmName) });
    } else if (r.path === "/vms") {
      spec = {
        ...r.body.spec,
        disks: (r.body.spec.disks ?? []).map((d) => ({
          ...d,
          volume: templated(d.volume, vmName),
        })),
      };
    }
  }
  if (!spec) {
    return null;
  }
  const lan = lanNics(s, ctx);
  const statics = s.values.nics.map((_, i) => {
    const f = lan[i] ? o.statics[i] : null;
    if (!f || f.start.trim() === "") {
      return null;
    }
    return {
      start: f.start.trim(),
      prefix: Number(f.prefix),
      ...(f.gateway.trim() !== "" && { gateway: f.gateway.trim() }),
    };
  });
  // 끝의 빈 자리는 보내지 않는다.
  while (statics.length > 0 && statics[statics.length - 1] === null) {
    statics.pop();
  }
  return {
    names,
    labels: {},
    spec,
    volumes,
    ...(statics.length > 0 && { static_ips: statics }),
    spread: o.spread,
  };
}

/** 미리 보기 본문: 비밀번호 평문을 빼고(검사에는 필요 없음) 보낸다. */
export function checkBatchBody(body: VmBatchRequest): VmBatchRequest {
  const ci = body.spec.cloud_init;
  if (!ci?.password) {
    return body;
  }
  const rest = { ...ci };
  delete rest.password;
  return { ...body, spec: { ...body.spec, cloud_init: rest } };
}

/** 빠진 대: 이름 목록 가운데 아직 없는 VM(실패한 뒤 다시 만들기) */
export function missingNames(names: readonly string[], ctx: Pick<BuilderCtx, "vms">): string[] {
  const have = new Set(ctx.vms.map((v) => v.name));
  return names.filter((n) => !have.has(n));
}
