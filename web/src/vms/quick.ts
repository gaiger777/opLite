// VM 목록 행 ⋯ 메뉴의 빠른 동작(계획 137): vCPU·메모리 변경과 최적 배치에서 제외. 둘 다 VM 편집과 같은 `PUT /vms/{key}`
// (같은 `vm.config` 권한·감사 로그·If-Match)로 스펙 한 곳만 바꾼다. 메뉴가 첫 화면 묶음이라 VM 폼 모듈을 끌고 오지 않는다.
import { type ApiClient, call } from "@/api/client";
import type { Task, Vm, VmSpec } from "@/api/types";
import { isBusy, isMigrating, isStopped } from "@/vms/actions";
import { holdsFt } from "@/vms/ft/model";

/** 실행 중인 VM의 하드웨어 변경을 적용하는 핫플러그 Task의 id를 주는 응답 헤더(`submit.ts`의 `TASK_HEADER`와 같다) */
const TASK_HEADER = "orbivisor-task";

/**
 * 받은 VM의 스펙을 고쳐 그대로 보낸다(`If-Match`로 그 사이 다른 사람이 바꿨으면 409 `revision_mismatch`). cloud-init 비밀번호는
 * 받은 스펙에 `********`로 오고 서버는 그 값을 "그대로 둠"으로 읽는다. 핫플러그 Task를 만들었으면 그 id, 아니면 null.
 */
export async function putVmSpec(client: ApiClient, vm: Vm, spec: VmSpec): Promise<string | null> {
  let response: Response | undefined;
  await call(
    client
      .PUT("/vms/{key}", {
        params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
        body: { labels: vm.labels, spec },
      })
      .then((result) => {
        response = result.response;
        return result;
      }),
  );
  return response?.headers.get(TASK_HEADER) ?? null;
}

/** 최적 배치에서 제외(`placement.pinned`)했는지 */
export function isExcluded(vm: Vm): boolean {
  return vm.spec.placement?.pinned === true;
}

/** `placement.pinned`만 바꾼 스펙. 노드 그룹 등 다른 배치 값은 그대로 두고, 남는 것이 없으면 `placement`를 뺀다. */
export function withExcluded(spec: VmSpec, on: boolean): VmSpec {
  const placement = { ...spec.placement };
  if (on) {
    placement.pinned = true;
  } else {
    delete placement.pinned;
  }
  const next = { ...spec };
  if (Object.keys(placement).length > 0) {
    next.placement = placement;
  } else {
    delete next.placement;
  }
  return next;
}

/**
 * 행 메뉴의 "vCPU·메모리 변경"을 막는 까닭(번역 키), 열 수 있으면 null. 꺼진 VM과 켜져 도는 VM만 연다 — 켜거나 끄는
 * 중이거나 앞의 하드웨어 변경 Task가 끝나지 않았으면 서버가 409 `vm_busy`다. 칸마다의 까닭(상한 없음 등)은 대화상자가 말한다.
 */
export function resizeReason(vm: Vm, vmTasks: readonly Task[]): string | null {
  if (isMigrating(vm, vmTasks)) {
    return "vms.reason.migrating";
  }
  if (
    vmTasks.some(
      (task) =>
        task.spec.op.kind === "vm-hotplug" &&
        task.status.state !== "succeeded" &&
        task.status.state !== "failed",
    )
  ) {
    return "vms.resize.reason.hotplugPending";
  }
  if (holdsFt(vm)) {
    return "vms.reason.ft";
  }
  if (isStopped(vm)) {
    return null;
  }
  return isBusy(vm) ? "vms.reason.busy" : null;
}
