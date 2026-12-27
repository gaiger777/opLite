import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Task, Vm } from "@/api/types";
import { errorMessage } from "@/i18n/errors";
import { trackTask } from "@/tasks/tasks";
import { isConfidential } from "@/vms/confidential";
import { sharesKernel } from "@/vms/container";
import { holdsFt } from "@/vms/ft/model";

export type VmAction = "start" | "stop" | "force-stop" | "reboot";

/** 메뉴와 상세 화면이 보여 주는 동작(이 순서로) */
export const ACTIONS: readonly VmAction[] = ["start", "stop", "force-stop", "reboot"];

/**
 * 서버의 `is_stopped`: 원하는 전원 상태도 꺼짐이고 실제로도 멈춰 있다. 삭제와 노드·디스크 변경은 이때만
 * 된다. 막 시작했거나 노드가 내려가 `power`만 켜짐인 VM은 멈춘 것이 아니다.
 */
export function isStopped(vm: Vm): boolean {
  const phase = vm.status.phase;
  return (vm.spec.power ?? "stopped") === "stopped" && (phase === "stopped" || phase === "failed");
}

/**
 * 서버의 `check_not_busy`: 시작·정지·마이그레이션 중이거나 원하는 전원 상태에 아직 닿지 않았다. 이때 서버는
 * 스냅샷·복제 요청을 받지 않는다(vm_busy).
 */
export function isBusy(vm: Vm): boolean {
  const phase = vm.status.phase;
  if (phase === "starting" || phase === "stopping" || phase === "migrating") {
    return true;
  }
  return vm.spec.power === "running" ? phase !== "running" : !isStopped(vm);
}

/**
 * 서버의 `check_no_revert_task`: 이 VM의 스냅샷 되돌리기 Task가 끝나지 않았다. 강제 정지는 이때만
 * 막힌다(만들기·삭제·복제 중에는 받는다). `vmTasks`는 이 VM을 대상으로 한 Task다(`useTaskIndex`).
 */
export function isReverting(vmTasks: readonly Task[]): boolean {
  return vmTasks.some(
    (task) =>
      task.spec.op.kind === "snapshot-revert" &&
      task.status.state !== "succeeded" &&
      task.status.state !== "failed",
  );
}

/**
 * 서버의 `check_no_migration`: 옮기는 중이거나(`migrating`) 이 VM의 마이그레이션 Task가 끝나지 않았다. 다른 클러스터로
 * 옮기는 중(`fleet_move` — 꺼서 옮기기는 `migrating`이 아님)이거나 받는 중(`incoming`)도 같다(계획 90). 이때 서버는 다른
 * 동작을 모두 받지 않는다(vm_busy).
 */
export function isMigrating(vm: Vm, vmTasks: readonly Task[]): boolean {
  return (
    vm.status.phase === "migrating" ||
    vm.status.fleet_move != null ||
    vm.status.incoming != null ||
    vmTasks.some(
      (task) =>
        task.spec.op.kind === "vm-migrate" &&
        task.status.state !== "succeeded" &&
        task.status.state !== "failed",
    )
  );
}

/** 할 수 있는지, 없으면 그 이유(번역 키) */
export type Availability = { ok: true } | { ok: false; reason: string };

/** 끝나지 않으면 다른 시작·정지·재시작을 막는 전원 Task(콜드 마이그레이션도 끄고 켠다) */
const POWER_KINDS: readonly string[] = [
  "vm-start",
  "vm-stop",
  "vm-force-stop",
  "vm-reboot",
  "vm-move-cold",
];

/** 끝나지 않으면 마이그레이션을 막는 스냅샷 Task(서버의 `check_no_snapshot_task`) */
const SNAPSHOT_KINDS: readonly string[] = ["snapshot-create", "snapshot-revert", "vm-clone"];

/**
 * 막힌 이유를 따지는 동작: 전원 동작, 콘솔, 삭제, 마이그레이션(라이브), 콜드 마이그레이션(`POST /vms/{key}/move` — 꺼진 VM은
 * 노드만 바꾸고, 켜진 VM은 끄고 옮겨 다시 켠다)
 */
export type VmOperation = VmAction | "console" | "delete" | "migrate" | "move";

/** 상태만 보고 할 수 있는 동작인지. 서버도 확인하지만 할 수 없는 버튼은 막아 둔다. */
function allowedByState(vm: Vm, action: VmOperation): boolean {
  const phase = vm.status.phase;
  const powerOn = vm.spec.power === "running";
  switch (action) {
    case "start":
      return isStopped(vm);
    case "stop":
      return powerOn || phase === "running" || phase === "starting";
    case "force-stop":
      // 서버는 어느 상태의 정지든 받는다. 끄려는 중이거나 켜려는 VM에만 보인다.
      return powerOn || phase === "running" || phase === "starting" || phase === "stopping";
    case "reboot":
      // 서버는 원하는 전원 상태가 켜짐인 실행 중 VM만 재시작한다.
      return powerOn && phase === "running";
    case "console":
      // 옮기는 중에도 원본 QEMU가 돈다.
      return phase === "running" || phase === "migrating";
    case "delete":
      // 서버는 멈추지 않은 VM을 지우지 않는다.
      return isStopped(vm);
    case "migrate":
      // 서버는 노드에 놓여 켜져 실행 중인 VM만 옮긴다(vm_not_running).
      return powerOn && phase === "running" && vm.spec.node != null;
    case "move":
      return isStopped(vm) || (powerOn && phase === "running");
  }
}

/** 상태 때문에 막혔을 때의 이유: 실패, 멈춤, 켜져 실행 중, 그 사이(바뀌는 중) */
function stateReason(vm: Vm): string {
  if (vm.status.phase === "failed") {
    return "vms.reason.failed";
  }
  if (isStopped(vm)) {
    return "vms.reason.stopped";
  }
  return isBusy(vm) ? "vms.reason.busy" : "vms.reason.running";
}

/**
 * 지금 할 수 있는 동작인지와 막힌 이유. `vmTasks`는 이 VM을 대상으로 한 Task다(`useTaskIndex`). 전원 Task가
 * 끝나지 않았으면 시작·정지·재시작·마이그레이션을 막는다(서버는 새 요청으로 앞 것을 대체하지만 웹에서는 겹치지 않게).
 * 강제 정지는 정지가 ACPI에서 멈췄을 때 빠져나갈 길이므로 되돌리기 중에만 막는다. 마이그레이션 중에는 콘솔
 * 말고 모두 막는다(실패하면 원본이 계속 돈다). 마이그레이션은 스냅샷·복제 Task가 끝나지 않았어도 막는다.
 */
export function availability(vm: Vm, action: VmOperation, vmTasks: readonly Task[]): Availability {
  if (action !== "console" && isMigrating(vm, vmTasks)) {
    return { ok: false, reason: "vms.reason.migrating" };
  }
  // 라이브 복원 중(계획 68 §11.4): 정지·지우기·옮기기는 409 `vm_restoring`이다. 강제 정지는 받고(멈춤 — `vm start`가
  // 이어 간다), 지우려면 복원을 취소한다.
  if (
    vm.status.live_restore &&
    (action === "stop" || action === "delete" || action === "migrate" || action === "move")
  ) {
    return { ok: false, reason: "vms.reason.restoring" };
  }
  // 템플릿은 켜거나 옮기거나 지울 수 없다(서버의 409 `vm_is_template` — 지우려면 먼저 VM으로 되돌린다).
  if (
    vm.spec.template === true &&
    (action === "start" ||
      action === "reboot" ||
      action === "migrate" ||
      action === "move" ||
      action === "delete" ||
      action === "console")
  ) {
    return { ok: false, reason: "vms.reason.template" };
  }
  // 기밀 VM(계획 106)은 라이브로 옮기지 않는다(409 `confidential_live_migration_unsupported` — 끄고 다른 노드에서 켜거나
  // 꺼서 옮긴다)
  if (action === "migrate" && isConfidential(vm)) {
    return { ok: false, reason: "vms.reason.confidential" };
  }
  // 무중단 이중화(계획 177)는 두 노드에 묶여 있어 라이브로도 콜드로도 옮기지 않는다(409 `ft_active`).
  if ((action === "migrate" || action === "move") && holdsFt(vm)) {
    return { ok: false, reason: "vms.reason.ft" };
  }
  if (action === "migrate" && sharesKernel(vm)) {
    return { ok: false, reason: "vms.reason.container" };
  }
  const power =
    action === "start" ||
    action === "stop" ||
    action === "reboot" ||
    action === "migrate" ||
    action === "move";
  if (
    power &&
    vmTasks.some(
      (task) =>
        POWER_KINDS.includes(task.spec.op.kind) &&
        task.status.state !== "succeeded" &&
        task.status.state !== "failed",
    )
  ) {
    return { ok: false, reason: "vms.reason.powerPending" };
  }
  if (!allowedByState(vm, action)) {
    return { ok: false, reason: stateReason(vm) };
  }
  if (action === "force-stop" && isReverting(vmTasks)) {
    return { ok: false, reason: "vms.reason.reverting" };
  }
  if (
    (action === "migrate" || action === "move") &&
    vmTasks.some(
      (task) =>
        SNAPSHOT_KINDS.includes(task.spec.op.kind) &&
        task.status.state !== "succeeded" &&
        task.status.state !== "failed",
    )
  ) {
    return { ok: false, reason: "vms.reason.snapshotPending" };
  }
  return { ok: true };
}

/**
 * 이 클러스터 안 옮기기 메뉴의 막힌 이유: 라이브로든 콜드로든 옮길 수 있으면 없다(대화상자가 방식을 고른다). 둘 다
 * 막히면 라이브의 이유다.
 */
export function moveAvailability(vm: Vm, vmTasks: readonly Task[]): Availability {
  const live = availability(vm, "migrate", vmTasks);
  return live.ok || !availability(vm, "move", vmTasks).ok ? live : { ok: true };
}

export function useVmActions() {
  const api = useApi();
  const { t } = useTranslation();

  async function request(vm: Vm, action: VmAction) {
    const task = await call(
      api.POST("/vms/{key}/actions/{action}", {
        params: {
          path: { key: vm.id, action: action === "force-stop" ? "stop" : action },
          query: action === "force-stop" ? { mode: "force" } : {},
        },
      }),
    );
    trackTask(task, t(`tasks.op.vm-${action}`, { target: vm.name }));
  }

  /** 동작을 요청하고 그 Task를 알림으로 지켜본다. 실패는 VM 이름과 함께 알림으로 보여 준다. */
  async function run(vm: Vm, action: VmAction) {
    try {
      await request(vm, action);
    } catch (err) {
      toast.error(t("vms.actionFailed", { name: vm.name, error: errorMessage(t, err) }));
    }
  }

  /** VM을 지운다. 실패하면 던진다(확인 대화상자가 보여 준다). 볼륨은 남는다. */
  async function remove(vm: Vm) {
    await call(api.DELETE("/vms/{key}", { params: { path: { key: vm.id } } }));
    toast.success(t("vms.deleted", { name: vm.name }));
  }

  return { run, remove };
}
