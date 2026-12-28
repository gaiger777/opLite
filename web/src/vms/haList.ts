// VM 목록의 HA 칸(계획 135): 보호 상태와 켤 수 없는 까닭.
import type { Node, StoragePool, Vm, Volume } from "@/api/types";
import { isShared } from "@/storage/pools";
import { clusterHas } from "@/storage/san";
import { haUnavailable } from "@/vms/form";
import { haEnabled } from "@/vms/ha";
import { holdsFt } from "@/vms/ft/model";
import { firstLocalDisk } from "@/vms/replication";

/** 서버 기능 `ha-live-enable`: 켜진 VM의 HA 켜기와 `POST /vms/{key}/ha` */
export const HA_LIVE_ENABLE = "ha-live-enable";

/**
 * HA 상태: 꺼짐, 켜짐이지만 VM을 돌리는 노드가 아직 펜싱을 맡았다고 알리지 않음(`status.ha.protect_pending` — 그동안
 * 노드가 죽어도 다른 노드에서 켜지 않는다), 보호 중.
 */
export type HaProtection = "off" | "pending" | "protected";

export function haProtection(vm: Vm): HaProtection {
  if (!haEnabled(vm.spec)) {
    return "off";
  }
  return vm.status.ha?.protect_pending ? "pending" : "protected";
}

/**
 * 목록에서 HA를 켤 수 없는 까닭(번역 키와 값), 켤 수 있으면 null — 서버가 거절하는 것: 템플릿, 펜싱이 꺼진 노드(없으면 HA
 * 가능 노드가 하나도 없음), 노드 로컬 풀의 ISO. 목록을 모르면(권한 없음·읽는 중) 그것은 보지 않는다.
 */
export function haBlock(
  vm: Vm,
  nodes: Node[] | undefined,
  volumes?: readonly Volume[],
  pools?: readonly StoragePool[],
): { key: string; values?: Record<string, string> } | null {
  if (vm.spec.template === true) {
    return { key: "vms.haList.template" };
  }
  const node = haUnavailable(nodes, vm.spec.node ?? "");
  if (node) {
    return node;
  }
  if (volumes && pools) {
    for (const cd of vm.spec.cdroms ?? []) {
      const pool = pools.find((p) => p.name === volumes.find((v) => v.name === cd.iso)?.spec.pool);
      if (cd.iso && pool && !isShared(pool)) {
        return { key: "vms.haList.localIso", values: { iso: cd.iso, pool: pool.name } };
      }
    }
  }
  return null;
}

/**
 * 켤 수는 있지만 알릴 것: 복제 없이 노드 로컬 풀에 있는 디스크(그 노드가 죽으면 다른 노드에서 켤 수 없다 — 편집 화면의
 * `vmForm.haNoReplica`와 같은 조건). 이중화한 VM은 보조 노드에 디스크 사본이 있다. 없거나 목록을 모르면 null
 */
export function haCaution(
  vm: Vm,
  volumes: readonly Volume[] | undefined,
  pools: readonly StoragePool[] | undefined,
): { key: string; values?: Record<string, string> } | null {
  if (
    !volumes ||
    !pools ||
    (vm.spec.replication ?? []).length > 0 ||
    vm.spec.template === true ||
    holdsFt(vm)
  ) {
    return null;
  }
  const disk = firstLocalDisk(vm.spec.disks ?? [], volumes, pools);
  return disk && { key: "vmForm.haNoReplica", values: disk };
}

/**
 * 목록에서 HA를 켜고 끌 수 있는 클러스터인지: 모든 노드가 `ha-live-enable`을 안다. 노드를 읽을 수 없으면(폴더 사용자) 서버에
 * 맡긴다(옛 노드가 있으면 409).
 */
export function haToggleReady(nodes: Node[] | undefined, readsNodes: boolean): boolean {
  return !readsNodes || clusterHas(nodes, HA_LIVE_ENABLE);
}
