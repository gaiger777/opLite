// VM의 GPU 청구 초안(계획 94-8b, 설계 §6.1·§8.3·§9): VM 만들기 GPU 칸이 고치고, 만들기 요청·서버 미리 확인·CLI 미리 보기·
// 자리 미리 보기(`POST /simulate`)가 같은 초안에서 짠다. 화면 없이 시험하는 순수 모듈이다.
import type { components } from "@/api/schema";
import type { Folder, VmSpec } from "@/api/types";
import type { Permissions, Privilege } from "@/auth/permissions";

type Schemas = components["schemas"];
export type GpuPool = Schemas["Resource_GpuPoolSpec_GpuPoolStatus"];
export type GpuRow = Schemas["GpuRow"];
export type NodeGroup = Schemas["Resource_NodeGroupSpec_NodeGroupStatus"];
export type GpuMovePolicy = Schemas["GpuMovePolicy"];
export type GpuRequest = Schemas["GpuRequest"];

/** VM에 GPU 청구를 넣는 권한(서버 `Privilege::GpuUse`, VM 폴더) */
export const GPU_USE: Privilege = "gpu.use";

/** 이동 정책 차례(설계 §9 — 없으면 클러스터 설정, 그것도 없으면 block) */
export const POLICIES = ["block", "restart", "stop"] as const satisfies readonly GpuMovePolicy[];

/** 청구 하나의 개수 상한(서버 `MAX_GPU_COUNT`) */
export const MAX_COUNT = 8;

/** GPU 칸의 초안. 풀이 빈 글이면 GPU 없음이다. */
export interface GpuDraft {
  pool: string;
  /** vGPU 형식·MIG 프로필(passthrough는 빈 글) */
  profile: string;
  count: number;
  /** 수동 고정 장치의 PCI 주소(빈 글이면 자동 — 배치기가 노드를, 노드가 장치를 고름). 노드는 VM의 `node`다. */
  device: string;
  /** 노드 그룹(`placement.node_group`) — 빈 글이면 없음 */
  nodeGroup: string;
  groupMode: "hard" | "soft";
  /** 이동 정책(빈 글이면 기본 `block`) */
  policy: "" | GpuMovePolicy;
  /** passthrough GPU 지표를 게스트 에이전트로 읽기 */
  guestMetrics: boolean;
}

export const NO_GPU: GpuDraft = {
  pool: "",
  profile: "",
  count: 1,
  device: "",
  nodeGroup: "",
  groupMode: "hard",
  policy: "",
  guestMetrics: false,
};

/** 초안이 GPU를 청하는지 */
export function wantsGpu(d: GpuDraft | undefined): d is GpuDraft {
  return !!d && d.pool !== "";
}

/** 초안의 청구(수동 장치는 `withDevice`일 때만 — 자리 미리 보기의 가짜 VM에는 노드가 없다) */
export function gpuRequest(d: GpuDraft, withDevice = true): GpuRequest {
  return {
    pool: d.pool,
    ...(d.profile !== "" && { profile: d.profile }),
    count: d.count,
    ...(withDevice && d.device !== "" && { device: d.device }),
  };
}

/** `placement`의 노드 그룹 칸(그룹이 없으면 없음 — soft만 적는다, hard는 서버 기본) */
function groupPlacement(
  d: GpuDraft,
): Pick<NonNullable<VmSpec["placement"]>, "node_group" | "mode"> {
  return d.nodeGroup === ""
    ? {}
    : { node_group: d.nodeGroup, ...(d.groupMode === "soft" && { mode: "soft" as const }) };
}

/**
 * VM spec에 GPU 초안을 얹는다(`POST /vms`·`POST /vm-checks`). GPU를 청하지 않으면 spec 그대로다 — GPU 칸을 쓰지 않은
 * 만들기는 계획 94 전과 같은 본문이다.
 */
export function withGpu(spec: VmSpec, d: GpuDraft | undefined): VmSpec {
  if (!wantsGpu(d)) {
    return spec;
  }
  const group = groupPlacement(d);
  return {
    ...spec,
    gpus: [gpuRequest(d)],
    ...(group.node_group && { placement: { ...spec.placement, ...group } }),
    ...(d.policy !== "" && { gpu_policy: d.policy }),
    ...(d.guestMetrics && { gpu_guest_metrics: true }),
  };
}

/** `POST /simulate`의 몸: 이 VM 하나를 클러스터에 놓아 본다(부하로 순서, 끝 상태 N+1은 재지 않음) */
export function simulateBody(
  d: GpuDraft,
  vcpus: number,
  memoryMib: number,
): Schemas["SimulateRequest"] {
  const group = groupPlacement(d);
  return {
    steps: [
      {
        add_vms: {
          count: 1,
          vcpus: Math.max(1, vcpus),
          memory_mib: Math.max(1, memoryMib),
          gpus: [gpuRequest(d, false)],
          ...(group.node_group && { placement: group }),
        },
      },
    ],
    use_load: true,
    readiness: false,
  };
}

/** 자리 미리 보기의 답 한 줄: 놓일 노드 이름이거나 놓지 못한 까닭(서버의 영어 글) */
export type Preview = { node: string } | { refused: string };

export function previewOf(reply: Schemas["SimulateResponse"]): Preview | null {
  const step = reply.steps[0];
  if (!step || !("add_vms" in step)) {
    return null;
  }
  const placed = step.add_vms.placed[0];
  if (placed) {
    return { node: placed.node_name };
  }
  const refused = step.add_vms.refused?.[0];
  return refused ? { refused: refused.reason } : null;
}

/** 풀의 프로필(vgpu·mig)과 자리. passthrough는 프로필 없는 한 줄이다. 상태에 자리가 없으면 허용 형식 목록(자리 모름) */
export function profilesOf(pool: GpuPool): { profile: string; used?: number; total?: number }[] {
  const caps = pool.status.capacity ?? [];
  if (pool.spec.mode === "passthrough") {
    const c = caps.find((x) => !x.profile) ?? caps[0];
    return [{ profile: "", used: c?.used, total: c?.total }];
  }
  if (caps.length > 0) {
    return caps
      .filter((c) => c.profile)
      .map((c) => ({ profile: c.profile!, used: c.used, total: c.total }));
  }
  return [...(pool.spec.vgpu_types ?? []), ...(pool.spec.mig_layout ?? [])]
    .filter((p, i, all) => all.indexOf(p) === i)
    .map((profile) => ({ profile }));
}

/** 폴더와 그 조상 id(풀 `allowed_folders`는 조상도 담는다 — 서버 `check_gpu_use`) */
export function ancestors(folders: readonly Folder[], id: string): string[] {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const out: string[] = [];
  for (
    let at = byId.get(id);
    at && !out.includes(at.id);
    at = at.spec.parent ? byId.get(at.spec.parent) : undefined
  ) {
    out.push(at.id);
  }
  return out;
}

/** 이 VM 폴더에서 이 풀을 쓸 수 있는지: `gpu.use`가 있고 풀의 `allowed_folders`가 비었거나 폴더(조상 포함)를 담음 */
export function poolAllowed(
  pool: GpuPool,
  folder: string,
  ancestors: (folder: string) => string[],
): boolean {
  const allowed = pool.spec.allowed_folders ?? [];
  return (
    pool.spec.enabled !== false &&
    (allowed.length === 0 || ancestors(folder).some((f) => allowed.includes(f)))
  );
}

/** 이 폴더에 GPU VM을 둘 수 있는지(`gpu.use`, 루트는 빈 글) */
export function canUseGpu(perms: Pick<Permissions, "has">, folder: string): boolean {
  return perms.has(GPU_USE, { type: "object", kind: "vm", folder: folder || null });
}

/** 수동으로 고를 수 있는 장치: 그 풀의 장치(노드 이름·주소 차례). `free`는 아직 붙은 VM이 없음 */
export function poolDevices(rows: readonly GpuRow[], pool: string): (GpuRow & { free: boolean })[] {
  return rows
    .filter((r) => r.pool === pool)
    .map((r) => ({ ...r, free: (r.uses?.length ?? 0) === 0 }));
}

/**
 * CLI `vm create`의 GPU 플래그(94-7b 문법 `--gpu POOL[:PROFILE][xN][@DEVICE]`). 개수 1은 적지 않되 이름이 `x숫자`로 끝나면
 * `x1`을 붙인다(CLI가 끝의 `x숫자`를 개수로 읽는다).
 */
export function gpuCliArgs(d: GpuDraft | undefined): string[] {
  if (!wantsGpu(d)) {
    return [];
  }
  const head = `${d.pool}${d.profile !== "" ? `:${d.profile}` : ""}`;
  const count = d.count > 1 || /x\d+$/i.test(head) ? `x${d.count}` : "";
  const out = ["--gpu", `${head}${count}${d.device !== "" ? `@${d.device}` : ""}`];
  if (d.nodeGroup !== "") {
    out.push("--node-group", d.nodeGroup);
    if (d.groupMode === "soft") {
      out.push("--node-group-mode", "soft");
    }
  }
  if (d.policy !== "") {
    out.push("--gpu-policy", d.policy);
  }
  if (d.guestMetrics) {
    out.push("--gpu-guest-metrics", "on");
  }
  return out;
}

/** 이동 정책의 지금 값(없으면 null — 기본 `block`) */
export function policyOf(spec: VmSpec): GpuMovePolicy | null {
  return spec.gpu_policy ?? null;
}
