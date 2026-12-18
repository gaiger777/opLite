// GPU 화면(계획 94-8a)의 순수 셈: 찾은 장치의 모델 묶음, 풀의 모델, MIG 슬롯, 409 오류 글. 계획 95: 장치 이름·NPU.
import type { TFunction } from "i18next";

import { ApiError } from "@/api/client";
import type { Node } from "@/api/types";
import type { GpuAssignment, GpuDevice, GpuPool, GpuRow } from "@/gpu/api";
import { errorMessage } from "@/i18n/errors";

/** 찾은 장치의 모델 하나(벤더·장치 PCI id가 같은 장치들) — 풀 만들기의 "모델 고르기" */
export interface GpuModel {
  /** `10de:20b5` */
  key: string;
  vendorId: string;
  deviceId: string;
  model: string;
  /** 이 모델의 장치 수(VF 빼고) */
  count: number;
  /** 장치가 있는 노드 이름(차례대로) */
  nodes: string[];
  /** 장치들이 보이는 vGPU 형식 이름(시분할 — MIG 바탕이 아닌 것) */
  vgpuTypes: string[];
  /** MIG 바탕 vGPU 형식 이름 */
  migTypes: string[];
  /** 알려진 MIG 프로필(형식의 `mig_profile`·지금 인스턴스) */
  migProfiles: string[];
  /** MIG를 켤 수 있는 장치가 있다(MIG 상태를 알림) */
  mig: boolean;
  /** NPU·AI 가속기(계획 95) */
  npu: boolean;
}

/** 제조사 이름(고유 이름이라 옮기지 않는다 — 계획 95). 모르는 제조사는 빈 글. */
const VENDOR_NAMES: Record<GpuDevice["vendor"], string> = {
  nvidia: "NVIDIA",
  amd: "AMD",
  intel: "Intel",
  habana: "Intel Gaudi",
  huawei: "Huawei",
  rebellions: "Rebellions",
  furiosa: "FuriosaAI",
  tenstorrent: "Tenstorrent",
  other: "",
};

export function vendorName(vendor: GpuDevice["vendor"]): string {
  return VENDOR_NAMES[vendor] ?? "";
}

/** NPU·AI 가속기인지(노드가 `kind: npu`로 알림 — GPU면 칸이 없음) */
export function isNpu(device: Pick<GpuDevice, "kind">): boolean {
  return device.kind === "npu";
}

/** 장치 이름: 모델, 모르면 제조사와 PCI id(`Huawei 19e5:d500`) */
export function deviceName(
  device: Pick<GpuDevice, "model" | "vendor" | "vendor_id" | "device_id">,
): string {
  if (device.model) {
    return device.model;
  }
  const id = `${device.vendor_id}:${device.device_id}`;
  const vendor = vendorName(device.vendor);
  return vendor ? `${vendor} ${id}` : id;
}

const sorted = (set: Set<string>) => [...set].sort((a, b) => a.localeCompare(b));

/** VF(다른 장치의 SR-IOV 함수)가 아닌 장치 */
export function isPhysical(device: GpuDevice): boolean {
  return !device.vf_of;
}

/** GPU 표의 줄을 모델로 묶는다(VF는 빼고 센다 — 그 형식은 PF의 것으로 모은다) */
export function modelsOf(rows: readonly GpuRow[]): GpuModel[] {
  const byKey = new Map<
    string,
    GpuModel & { nodeSet: Set<string>; v: Set<string>; m: Set<string>; p: Set<string> }
  >();
  for (const row of rows) {
    const d = row.device;
    const key = `${d.vendor_id}:${d.device_id}`;
    let model = byKey.get(key);
    if (!model) {
      model = {
        key,
        vendorId: d.vendor_id,
        deviceId: d.device_id,
        model: deviceName(d),
        count: 0,
        nodes: [],
        vgpuTypes: [],
        migTypes: [],
        migProfiles: [],
        mig: false,
        npu: isNpu(d),
        nodeSet: new Set(),
        v: new Set(),
        m: new Set(),
        p: new Set(),
      };
      byKey.set(key, model);
    }
    if (isPhysical(d)) {
      model.count += 1;
      model.nodeSet.add(row.node_name);
    }
    for (const type of d.vgpu_types ?? []) {
      if (type.mig_profile) {
        model.m.add(type.name);
        model.p.add(type.mig_profile);
      } else {
        model.v.add(type.name);
      }
    }
    if (d.mig) {
      model.mig = true;
      for (const instance of d.mig.instances ?? []) {
        model.p.add(instance.profile);
      }
    }
  }
  return [...byKey.values()]
    .filter((m) => m.count > 0)
    .map(({ nodeSet, v, m, p, ...model }) => ({
      ...model,
      nodes: sorted(nodeSet),
      // 숫자는 수로(`FLEX170-2` 뒤에 `FLEX170-16` — 계획 126)
      vgpuTypes: [...v].sort((a, b) => a.localeCompare(b, undefined, { numeric: true })),
      migTypes: sorted(m),
      migProfiles: [...p].sort((a, b) => migSlices(b) - migSlices(a) || a.localeCompare(b)),
    }))
    .sort((a, b) => a.model.localeCompare(b.model) || a.key.localeCompare(b.key));
}

/** 풀이 가진 장치의 모델 이름(GPU 표에서) — 표에 없으면 셀렉터의 PCI id */
export function poolModels(pool: GpuPool, rows: readonly GpuRow[]): string[] {
  const names = new Set(rows.filter((r) => r.pool === pool.name).map((r) => deviceName(r.device)));
  if (names.size > 0) {
    return sorted(names);
  }
  const select = pool.spec.select;
  if (select) {
    return (select.device_ids?.length ? select.device_ids : ["*"]).map(
      (d) => `${select.vendor_id}:${d}`,
    );
  }
  return [];
}

/** 풀의 장치 수(GPU 표에서, VF 포함 — passthrough VF 풀이면 VF가 장치다) */
export function poolDevices(pool: GpuPool, rows: readonly GpuRow[]): number {
  return rows.filter((r) => r.pool === pool.name).length;
}

/**
 * MIG 프로필이 차지하는 계산 조각 수: `3g.40gb` → 3, `1g.10gb+me` → 1. 모르는 꼴이면 1.
 */
export function migSlices(profile: string): number {
  const n = /^(\d+)g\./.exec(profile)?.[1];
  return n ? Math.max(1, Number(n)) : 1;
}

/** MIG GPU 하나의 조각 수(A100·H100 — 7). 프로필 합이 더 크면 그만큼 그린다. */
export const MIG_SLOTS = 7;

/** 슬롯 그림의 블록 하나: 시작 칸·칸 수·프로필 */
export interface MigBlock {
  start: number;
  size: number;
  profile: string;
}

/**
 * 슬롯 그림의 블록들. 노드가 알린 인스턴스는 `placement`(시작 칸)를 쓰고, 풀의 배치(목록)는 앞에서부터 차례로 놓는다.
 */
export function migBlocks(layout: readonly (string | { profile: string; placement: number })[]) {
  let next = 0;
  const blocks: MigBlock[] = layout.map((item) => {
    const profile = typeof item === "string" ? item : item.profile;
    const size = migSlices(profile);
    const start = typeof item === "string" ? next : item.placement;
    next = Math.max(next, start + size);
    return { start, size, profile };
  });
  return { blocks, slots: Math.max(MIG_SLOTS, next) };
}

/** 쉼표로 적은 MIG 배치(`3g.40gb, 2g.20gb`)를 목록으로 */
export function parseLayout(text: string): string[] {
  return text
    .split(/[,\s]+/)
    .map((p) => p.trim())
    .filter(Boolean);
}

/** 서버 `is_mig_profile`와 같은 꼴(`3g.40gb`, `1g.10gb+me`, RTX PRO Blackwell의 `+me.all`·`-me`·`+gfx` — 계획 95) */
export function isMigProfile(profile: string): boolean {
  return /^\d+g\.\d+gb(\+me|\+me\.all|-me|\+gfx)?$/.test(profile);
}

/** 할당이 passthrough(장치 통째)인지 — vGPU·MIG 자리가 없다 */
export function isPassthrough(assignment: GpuAssignment): boolean {
  return !assignment.vgpu && !assignment.mig;
}

/** 할당의 인스턴스 글: vGPU 형식(+UUID 앞 8자/VF), MIG `gi/ci` */
export function instanceText(assignment: GpuAssignment): string {
  if (assignment.vgpu) {
    const v = assignment.vgpu;
    const where = v.vf ?? v.uuid?.slice(0, 8);
    return where ? `${v.type_id} · ${where}` : v.type_id;
  }
  if (assignment.mig) {
    const m = assignment.mig;
    return m.ci === undefined ? `GI ${m.gi}` : `GI ${m.gi} / CI ${m.ci}`;
  }
  return "—";
}

/** 노드가 GPU 준비가 되지 않은 까닭(IOMMU 꺼짐·vfio 없음·찾기 오류) — 없으면 null */
export function nodeNotReady(node: Node): "iommu" | "vfio" | "error" | null {
  const gpus = node.status.gpus;
  if (!gpus) {
    return null;
  }
  if (gpus.error) {
    return "error";
  }
  if (!gpus.iommu.enabled) {
    return "iommu";
  }
  if (!gpus.vfio) {
    return "vfio";
  }
  return null;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : [];
}

/**
 * 풀·노드 그룹 쓰기의 오류 글. 409의 `details`로 무엇이 막는지 말한다: 다른 풀의 장치(`gpu_device_taken`), 이 풀을 청한 VM
 * (`gpu_pool_in_use`). 그 밖은 기본 글이다.
 */
export function poolErrorText(t: TFunction, error: unknown): string {
  if (error instanceof ApiError) {
    const d = (error.details ?? {}) as Record<string, unknown>;
    if (error.code === "gpu_device_taken" && typeof d.address === "string") {
      return t("gpu.errors.deviceTaken", {
        address: d.address,
        node: String(d.node ?? ""),
        pool: String(d.pool ?? ""),
      });
    }
    if (error.code === "gpu_pool_in_use") {
      const vms = stringList(d.vms);
      if (vms.length > 0) {
        return t("gpu.errors.poolInUse", { vms: vms.join(", "), count: vms.length });
      }
    }
  }
  return errorMessage(t, error);
}
