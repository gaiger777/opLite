import type { StoragePool, Vm, Volume } from "@/api/types";
import { holdsFt } from "@/vms/ft/model";
import { snapshotSupport, volumeDisk } from "@/vms/snapshots";

/** 스냅샷을 만들 수 없는 까닭(번역 키), 만들 수 있으면 null. 목록을 아직 받지 못했으면 디스크는 보지 않는다. */
export function snapshotBlocked(
  vm: Vm,
  volumes: readonly Volume[] | undefined,
  pools: readonly StoragePool[] | undefined,
): string | null {
  if (holdsFt(vm)) {
    return "snapshotPage.blocked.ft";
  }
  if ((vm.spec.replication ?? []).length > 0) {
    return "snapshotPage.blocked.replication";
  }
  const disks = (vm.spec.disks ?? []).flatMap((d) => {
    const volume = volumes?.find((v) => v.name === d.volume);
    return volume && pools ? [volumeDisk(volume, pools)] : [];
  });
  return snapshotSupport(disks).kind === "ok" ? null : "snapshotPage.blocked.disks";
}
