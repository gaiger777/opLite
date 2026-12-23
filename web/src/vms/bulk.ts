// VM 일괄 동작(설계 §5.3): VM마다 할 수 있는지와 그 이유, 스냅샷 이름, 동시 요청 상한.
import type { Node, Snapshot, Task, Vm } from "@/api/types";
import type { Privilege } from "@/auth/permissions";
import { availability, isBusy, isMigrating } from "@/vms/actions";
import { haEnabled } from "@/vms/ha";
import { haBlock } from "@/vms/haList";
import { migrationTargets } from "@/vms/migrate";

export type BulkAction =
  | "start"
  | "stop"
  | "force-stop"
  | "reboot"
  | "snapshot"
  | "migrate"
  | "ha-on"
  | "ha-off"
  | "delete";

/** 일괄 막대의 순서 */
export const BULK_ACTIONS: readonly BulkAction[] = [
  "start",
  "stop",
  "force-stop",
  "reboot",
  "snapshot",
  "migrate",
  "ha-on",
  "ha-off",
  "delete",
];

/** HA 켜기·끄기(계획 135): 모든 노드가 `ha-live-enable`을 알 때만 막대에 둔다. */
export const HA_ACTIONS: readonly BulkAction[] = ["ha-on", "ha-off"];

/** 동작마다 VM에 있어야 하는 권한(계획 62 경로표) */
export const BULK_PRIVILEGE: Record<BulkAction, Privilege> = {
  start: "vm.power",
  stop: "vm.power",
  "force-stop": "vm.power",
  reboot: "vm.power",
  snapshot: "vm.snapshot",
  migrate: "vm.migrate",
  "ha-on": "vm.config",
  "ha-off": "vm.config",
  delete: "vm.delete",
};

/** 되돌릴 수 없어 고른 수를 입력해야 하는 동작(설계 §5.8) */
export const TYPED: readonly BulkAction[] = ["delete", "force-stop"];

/** 한 번에 보내는 요청 수 */
export const BULK_LIMIT = 4;

export interface BulkContext {
  /** VM id → 그 VM의 Task(`useTaskIndex`) */
  tasks: Map<string, Task[]>;
  nodes: readonly Node[];
  /** 스냅샷이 있는 VM id(`snapshotVms`). 고른 VM마다 스냅샷 목록 전체를 훑지 않게 한 번 모아 둔다. */
  snapshotVms: ReadonlySet<string>;
  /** 옮길 노드 id */
  target?: string;
  /** 마이그레이션 방식이 콜드인지(끄고 옮긴다 — `POST /vms/{key}/move`). 아니면 라이브다. */
  cold?: boolean;
  /** 노드 로컬 풀에 디스크가 있는 VM id: 콜드로는 옮기지 못한다(서버 409 `migration_unsupported`). */
  localDiskVms?: ReadonlySet<string>;
  /** 이 VM에 이 권한이 있는지(폴더·객체 grant). 없으면 모두 있는 것으로 본다. */
  allowed?(vm: Vm, privilege: Privilege): boolean;
}

/** 이 VM에 이 동작을 할 수 없는 이유(번역 키), 할 수 있으면 null */
export function bulkReason(vm: Vm, action: BulkAction, ctx: BulkContext): string | null {
  if (ctx.allowed && !ctx.allowed(vm, BULK_PRIVILEGE[action])) {
    return "vms.bulk.reason.denied";
  }
  const vmTasks = ctx.tasks.get(vm.id) ?? [];
  if (action === "ha-on") {
    if (haEnabled(vm.spec)) {
      return "vms.haList.alreadyOn";
    }
    const block = haBlock(vm, ctx.nodes.length > 0 ? [...ctx.nodes] : undefined);
    // 노드 이름이 든 까닭은 이름 없는 글로(일괄 목록은 노드 칸이 따로 있다)
    return block === null
      ? null
      : block.key === "vmForm.haNodeOff"
        ? "vms.haList.nodeOff"
        : block.key;
  }
  if (action === "ha-off") {
    return haEnabled(vm.spec) ? null : "vms.haList.alreadyOff";
  }
  if (action === "snapshot") {
    if (isMigrating(vm, vmTasks)) {
      return "vms.reason.migrating";
    }
    if (vm.spec.template === true) {
      return "vms.reason.template";
    }
    return isBusy(vm) ? "vms.reason.busy" : null;
  }
  // 콜드 마이그레이션은 꺼진 VM도 옮긴다(단일 VM 대화상자의 콜드 방식과 같은 조건).
  const able = availability(vm, action === "migrate" && ctx.cold ? "move" : action, vmTasks);
  if (!able.ok) {
    return able.reason;
  }
  if (action === "delete" && ctx.snapshotVms.has(vm.id)) {
    return "vms.bulk.reason.snapshots";
  }
  if (action === "migrate") {
    if (!ctx.target) {
      return "vms.bulk.reason.noTarget";
    }
    if ((vm.spec.node ?? vm.status.node) === ctx.target) {
      return "vms.bulk.reason.sameNode";
    }
    if (!migrationTargets(vm, ctx.nodes).some((n) => n.id === ctx.target)) {
      return "vms.bulk.reason.target";
    }
    if (ctx.cold && ctx.localDiskVms?.has(vm.id)) {
      return "vms.bulk.reason.localDisks";
    }
  }
  return null;
}

/**
 * 일괄 막대에서 이 VM을 "가능"으로 셀지: 대상 노드는 대화상자에서 고르므로 노드와 상관없는 까닭만 보고, 마이그레이션은
 * 라이브나 콜드 가운데 하나로 할 수 있으면 가능이다(방식도 대화상자에서 고른다).
 */
export function bulkPossible(vm: Vm, action: BulkAction, ctx: BulkContext): boolean {
  const ok = (cold: boolean) => {
    const reason = bulkReason(vm, action, { ...ctx, cold });
    return reason === null || reason === "vms.bulk.reason.noTarget";
  };
  return ok(false) || (action === "migrate" && ok(true));
}

/** 스냅샷이 하나라도 있는 VM id */
export function snapshotVms(snapshots: readonly Snapshot[] | undefined): ReadonlySet<string> {
  return new Set(snapshots?.map((s) => s.spec.vm));
}

/** 일괄 스냅샷 이름 `bulk-YYYYMMDD-HHMM`(이 브라우저의 시각) */
export function snapshotName(now: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `bulk-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(
    now.getHours(),
  )}${pad(now.getMinutes())}`;
}

/** `items`마다 `run`을 부르되 동시에 `limit`개까지만 돈다. 결과는 `items` 순서다. */
export async function runLimited<T, R>(
  items: readonly T[],
  limit: number,
  run: (item: T) => Promise<R>,
): Promise<PromiseSettledResult<R>[]> {
  const results: PromiseSettledResult<R>[] = new Array(items.length);
  let next = 0;
  const worker = async () => {
    while (next < items.length) {
      const index = next++;
      try {
        results[index] = { status: "fulfilled", value: await run(items[index]!) };
      } catch (reason) {
        results[index] = { status: "rejected", reason };
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}
