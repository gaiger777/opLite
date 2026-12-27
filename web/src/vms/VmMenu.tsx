import { MoreHorizontal } from "lucide-react";
import { lazy, Suspense, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useHref, useNavigate } from "react-router";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Task, Vm } from "@/api/types";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { trackTask } from "@/tasks/tasks";
import { GuestToolsOption } from "@/templates/GuestToolsOption";
import { convertReason, isTemplate, revertReason } from "@/templates/templates";
import { ReasonMenuItem } from "@/components/Reason";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { encryptionReady, isEncrypted } from "@/encryption/model";
import { errorMessage } from "@/i18n/errors";
import {
  ACTIONS,
  availability,
  isBusy,
  isMigrating,
  isStopped,
  moveAvailability,
  useVmActions,
  type VmAction,
  type VmOperation,
} from "@/vms/actions";
import { useVmActionHost } from "@/vms/actionHost";
import { ftItem, holdsFt } from "@/vms/ft/model";
import { isExcluded, putVmSpec, resizeReason, withExcluded } from "@/vms/quick";

// 스냅샷·지우기·복제 대화상자도 열 때 받는다(VM ⋯ 메뉴는 앱 전체의 VM 동작 자리라 첫 화면 묶음에 있다 — 그 안의 VM 폼 검사까지
// 끌고 오지 않게)
const VmSnapshotDialog = lazy(() =>
  import("@/vms/VmSnapshots").then((m) => ({ default: m.VmSnapshotDialog })),
);
const VmDeleteDialog = lazy(() =>
  import("@/vms/VmDeleteDialog").then((m) => ({ default: m.VmDeleteDialog })),
);
const VmCloneDialog = lazy(() =>
  import("@/vms/VmCloneDialog").then((m) => ({ default: m.VmCloneDialog })),
);
// 템플릿 배포 서랍은 열 때 받는다(VM 목록이 첫 화면 — `CreateSheet`는 늦게 받는 조각, 계획 85-8)
const DeployDialog = lazy(() =>
  import("@/templates/DeployDialog").then((m) => ({ default: m.DeployDialog })),
);
// 옮기기 대화상자도 열 때 받는다(계획 90-9 — 다른 클러스터 고르기가 더해져도 첫 화면 묶음이 커지지 않게)
const VmMigrateDialog = lazy(() =>
  import("@/vms/VmMigrateDialog").then((m) => ({ default: m.VmMigrateDialog })),
);
// 암호화·암호화 풀기 확인(계획 103)도 열 때 받는다
const VmEncryptDialog = lazy(() =>
  import("@/vms/VmEncryptDialog").then((m) => ({ default: m.VmEncryptDialog })),
);
// vCPU·메모리 변경(계획 137)도 열 때 받는다(VM 폼의 상수·핫플러그 셈을 첫 화면 묶음에 넣지 않게)
const VmResizeDialog = lazy(() =>
  import("@/vms/VmResizeDialog").then((m) => ({ default: m.VmResizeDialog })),
);

// 무중단 이중화 켜기·끄기(계획 177)도 문구와 함께 열 때 받는다
const FtDialog = lazy(() =>
  Promise.all([
    import("@/vms/ft/FtDialog"),
    import("@/vms/ft/strings").then((m) => m.loadFtStrings()),
  ]).then(([m]) => ({ default: m.FtDialog })),
);

/**
 * 꺼진 VM 메뉴의 "암호화"/"암호화 풀기"(계획 103 §9): 암호화 VM이면 풀기, 아니면 모든 노드가 디스크 암호화를 알 때 암호화.
 * 템플릿은 없다. 켜져 있으면 막고 까닭을 보인다. 없으면 null.
 */
export function useEncryptItem(
  vm: Vm,
): { which: "encrypt" | "decrypt"; reason: string | null } | null {
  const nodes = useList("node");
  if (isTemplate(vm)) {
    return null;
  }
  const which = isEncrypted(vm) ? "decrypt" : encryptionReady(nodes.data) ? "encrypt" : null;
  const reason = vm.spec.container
    ? "vms.reason.containerUnsupported"
    : holdsFt(vm)
      ? "vms.reason.ft"
      : isStopped(vm)
        ? null
        : "errors.vm_running";
  return which && { which, reason };
}

/** 목록 행의 동작 메뉴 */
export function VmMenu({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const api = useApi();
  const navigate = useNavigate();
  const perms = usePermissions();
  const can = useVmCan(vm);
  const consoleHref = useHref(`/vms/${encodeURIComponent(vm.name)}/console`);
  const { run } = useVmActions();
  const host = useVmActionHost();
  const trigger = useRef<HTMLButtonElement>(null);
  const setConfirm = (which: VmDialog) => host.open({ vm, which, returnFocus: trigger });
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const { convert, revert } = useTemplateReasons(vm);
  const template = isTemplate(vm);
  // Task 목록을 아직 모르면 Task 때문에는 막지 않는다(서버에 맡긴다).
  const reasonOf = (action: VmOperation) => {
    const able = availability(vm, action, vmTasks);
    return able.ok ? null : able.reason;
  };
  // 옮기기는 라이브든 콜드든 되면 연다(대화상자가 방식을 고른다).
  const movable = moveAvailability(vm, vmTasks);
  const moveReason = movable.ok ? null : movable.reason;
  // 이 VM의 권한(폴더·객체 grant). 없는 동작은 보이지 않는다.
  const operate = can("vm.power");
  const write = can("vm.config");
  const remove = can("vm.delete");
  // 복제는 원본의 vm.clone과 새 VM을 둘 곳의 vm.create다.
  const clone = can("vm.clone") && perms.anywhere("vm.create");
  // 계획 137: 자주 쓰는 것을 편집 화면에 숨기지 않는다. 권한은 상세 머리·편집과 같다(마이그레이션은 대상 노드를 골라야
  // 하므로 노드를 읽을 수 있어야 한다).
  const migrate = can("vm.migrate") && perms.reads("node");
  const snapshot = can("vm.snapshot");
  const encryptItem = useEncryptItem(vm);
  const ft = ftItem(vm, useList("node").data);
  if (!operate && !write && !remove && !clone && !snapshot && !migrate && !can("vm.console")) {
    return null;
  }
  // 스냅샷: 서버의 `check_not_busy`(켜거나 끄는 중·옮기는 중)와 템플릿(일괄 스냅샷과 같은 까닭)
  const snapshotReason = isMigrating(vm, vmTasks)
    ? "vms.reason.migrating"
    : template
      ? "vms.reason.template"
      : isBusy(vm)
        ? "vms.reason.busy"
        : holdsFt(vm)
          ? "vms.reason.ft"
          : null;
  const setExcluded = async (on: boolean) => {
    try {
      await putVmSpec(api, vm, withExcluded(vm.spec, on));
      toast.success(t(on ? "vms.quick.excluded" : "vms.quick.included", { name: vm.name }));
    } catch (err) {
      toast.error(t("vms.actionFailed", { name: vm.name, error: errorMessage(t, err) }));
    }
  };
  return (
    <>
      {/* 메뉴에서 대화상자를 열므로 모달로 두지 않는다(닫힌 메뉴가 화면 클릭을 막지 않게). */}
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button
            ref={trigger}
            variant="ghost"
            size="icon-sm"
            aria-label={t("vms.actionsFor", { name: vm.name })}
          >
            <MoreHorizontal />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          {operate &&
            ACTIONS.map((action) => (
              <ReasonMenuItem
                key={action}
                reason={reasonOf(action)}
                // 시작은 바로, 정지·재시작·강제 정지는 확인을 받는다(상세 머리와 같다 — 게스트의 일을 끊는다)
                onSelect={() => (action === "start" ? void run(vm, action) : setConfirm(action))}
              >
                {t(`vms.action.${action}`)}
              </ReasonMenuItem>
            ))}
          {can("vm.console") && (
            // 콘솔은 어디서나 새 탭으로 연다(상세 머리·개요·목록 행 단추와 같다)
            <ReasonMenuItem
              reason={reasonOf("console")}
              onSelect={() => window.open(consoleHref, "_blank", "noopener")}
            >
              {t("vms.action.console")}
            </ReasonMenuItem>
          )}
          {migrate && (
            <ReasonMenuItem reason={moveReason} onSelect={() => setConfirm("migrate")}>
              {t("vms.action.migrate")}
            </ReasonMenuItem>
          )}
          {snapshot && (
            <ReasonMenuItem reason={snapshotReason} onSelect={() => setConfirm("snapshot")}>
              {t("vms.quick.snapshot")}
            </ReasonMenuItem>
          )}
          {write && (
            <>
              {(operate || can("vm.console") || migrate || snapshot) && <DropdownMenuSeparator />}
              <ReasonMenuItem
                reason={resizeReason(vm, vmTasks)}
                onSelect={() => setConfirm("resize")}
              >
                {t("vms.quick.resize")}
              </ReasonMenuItem>
              {!template && (
                <DropdownMenuCheckboxItem
                  checked={isExcluded(vm)}
                  onSelect={() => void setExcluded(!isExcluded(vm))}
                >
                  {t("vms.quick.exclude")}
                </DropdownMenuCheckboxItem>
              )}
              <DropdownMenuItem
                onSelect={() => void navigate(`/vms/${encodeURIComponent(vm.name)}/edit`)}
              >
                {t("vms.action.edit")}
              </DropdownMenuItem>
            </>
          )}
          {(clone || write) && <DropdownMenuSeparator />}
          {clone && (
            <ReasonMenuItem
              reason={holdsFt(vm) ? "vms.reason.ft" : null}
              onSelect={() => setConfirm(template ? "deploy" : "clone")}
            >
              {template ? t("templates.deploy") : t("vms.action.clone")}
            </ReasonMenuItem>
          )}
          {write && (
            <ReasonMenuItem
              reason={template ? revert : convert}
              onSelect={() => setConfirm(template ? "untemplate" : "template")}
            >
              {template ? t("templates.revert") : t("templates.convert")}
            </ReasonMenuItem>
          )}
          {write && encryptItem && (
            <ReasonMenuItem
              reason={encryptItem.reason}
              onSelect={() => setConfirm(encryptItem.which)}
            >
              {t(`encryption.${encryptItem.which}`)}
            </ReasonMenuItem>
          )}
          {write && ft && (
            <DropdownMenuItem onSelect={() => setConfirm(ft)}>
              {t(`vms.action.${ft}`)}
            </DropdownMenuItem>
          )}
          {remove && (
            <>
              <DropdownMenuSeparator />
              <ReasonMenuItem
                variant="destructive"
                reason={reasonOf("delete")}
                onSelect={() => setConfirm("delete")}
              >
                {t("vms.action.delete")}
              </ReasonMenuItem>
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </>
  );
}

/**
 * 템플릿으로 바꿀 수 없는 이유와 VM으로 되돌릴 수 없는 이유(번역 키). 스냅샷·볼륨 목록을 모르면 그것으로는 막지 않는다
 * (되돌리기는 연결 복제를 모르면 막는다).
 */
export function useTemplateReasons(vm: Vm): { convert: string | null; revert: string | null } {
  const snapshots = useList("snapshot");
  const volumes = useList("volume");
  return {
    convert: convertReason(vm, snapshots.data, volumes.data),
    revert: revertReason(vm, volumes.data),
  };
}

/** 메뉴·상세 버튼이 여는 대화상자 */
export type VmDialog =
  | "force-stop"
  | "delete"
  | "clone"
  | "migrate"
  | "deploy"
  | "template"
  | "untemplate"
  // 팔레트가 바로 하지 않고 확인을 받는 전원 동작과 스냅샷(설계 §5.2). 시작은 이름이 정확히 같지 않을 때만.
  | "start"
  | "stop"
  | "reboot"
  | "snapshot"
  // 암호화·풀기(계획 103)
  | "encrypt"
  | "decrypt"
  // vCPU·메모리 변경(계획 137)
  | "resize"
  // 무중단 이중화 켜기·끄기(계획 177)
  | "ft-enable"
  | "ft-disable";

/** 강제 정지·삭제의 확인과 복제·마이그레이션 대화상자 */
export function VmConfirm({
  vm,
  which,
  node,
  onClose,
  onRun,
  onRemove,
  afterRemove,
  returnFocus,
}: {
  vm: Vm;
  which: VmDialog | null;
  /** 옮기기 대화상자에 미리 고를 노드 id */
  node?: string;
  onClose(): void;
  onRun(vm: Vm, action: VmAction): Promise<void>;
  onRemove(vm: Vm): Promise<void>;
  afterRemove?(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const [withTools, setWithTools] = useState(false);
  const { t } = useTranslation();
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  return (
    <>
      <ConfirmDialog
        open={which === "force-stop"}
        onOpenChange={(open) => !open && onClose()}
        title={t("vms.forceStopTitle", { name: vm.name })}
        description={t("vms.forceStopDescription")}
        confirmLabel={t("vms.action.force-stop")}
        returnFocus={returnFocus}
        onConfirm={() => onRun(vm, "force-stop")}
      />
      {(["start", "stop", "reboot"] as const).map((action) => {
        // 확인 창을 연 사이 다른 사람이 VM을 켜거나 껐을 수 있다(`vm`은 watch로 늘 최신이다).
        const able = availability(vm, action, vmTasks);
        return (
          <ConfirmDialog
            key={action}
            open={which === action}
            onOpenChange={(open) => !open && onClose()}
            title={t(`vms.${action}Title`, { name: vm.name })}
            description={t(`vms.${action}Description`)}
            confirmLabel={t(`vms.action.${action}`)}
            confirmDisabled={!able.ok}
            returnFocus={returnFocus}
            onConfirm={() => onRun(vm, action)}
          >
            {!able.ok && <p className="text-sm text-muted-foreground">{t(able.reason)}</p>}
          </ConfirmDialog>
        );
      })}
      {which === "snapshot" && (
        <Suspense fallback={null}>
          <VmSnapshotDialog vm={vm} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {which === "delete" && (
        <Suspense fallback={null}>
          <VmDeleteDialog
            vm={vm}
            onClose={onClose}
            onRemove={onRemove}
            afterRemove={afterRemove}
            returnFocus={returnFocus}
          />
        </Suspense>
      )}
      {which === "clone" && (
        <Suspense fallback={null}>
          <VmCloneDialog vm={vm} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {which === "migrate" && (
        <Suspense fallback={null}>
          <VmMigrateDialog vm={vm} initialNode={node} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {(which === "encrypt" || which === "decrypt") && (
        <Suspense fallback={null}>
          <VmEncryptDialog vm={vm} mode={which} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {(which === "ft-enable" || which === "ft-disable") && (
        <Suspense fallback={null}>
          <FtDialog vm={vm} mode={which} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {which === "resize" && (
        <Suspense fallback={null}>
          <VmResizeDialog vm={vm} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      {which === "deploy" && (
        <Suspense fallback={null}>
          <DeployDialog template={vm} onClose={onClose} returnFocus={returnFocus} />
        </Suspense>
      )}
      <ConfirmDialog
        open={which === "template"}
        onOpenChange={(open) => {
          if (!open) {
            setWithTools(false);
            onClose();
          }
        }}
        title={t("templates.convertTitle", { name: vm.name })}
        description={t("templates.convertDescription")}
        confirmLabel={t("templates.convert")}
        returnFocus={returnFocus}
        onConfirm={async () => {
          const params = { path: { key: vm.id } };
          if (withTools) {
            const task = await call(
              api.POST("/vms/{key}/template", {
                params: { ...params, query: { guest_tools: true } },
              }),
            );
            trackTask(task as Task, t("tasks.op.vm-template-tools", { target: vm.name }));
            return;
          }
          await call(api.POST("/vms/{key}/template", { params }));
          toast.success(t("templates.converted", { name: vm.name }));
        }}
      >
        <GuestToolsOption id="convert-guest-tools" checked={withTools} onChange={setWithTools} />
      </ConfirmDialog>
      <ConfirmDialog
        open={which === "untemplate"}
        onOpenChange={(open) => !open && onClose()}
        title={t("templates.revertTitle", { name: vm.name })}
        description={t("templates.revertDescription")}
        confirmLabel={t("templates.revert")}
        returnFocus={returnFocus}
        onConfirm={async () => {
          const task = await call(
            api.DELETE("/vms/{key}/template", { params: { path: { key: vm.id } } }),
          );
          trackTask(task, t("tasks.op.vm-untemplate", { target: vm.name }));
        }}
      />
    </>
  );
}
