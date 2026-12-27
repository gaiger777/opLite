import { useQuery, useQueryClient } from "@tanstack/react-query";
import { lazy, Suspense, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ApiError, call, useApi } from "@/api/client";
import { listKey, useList, useSettings, type List } from "@/api/live";
import { optimistic, putResource } from "@/api/optimistic";
import { useTaskIndex } from "@/api/taskIndex";
import type { Node, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { parseLabels } from "@/backups/jobs";
import { DrainPreview } from "@/capacity/lazy";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ReasonMenuItem } from "@/components/Reason";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { vmHasGpu } from "@/gpu/use/gate";
import { codeMessage, errorMessage } from "@/i18n/errors";
import { undoToast } from "@/lib/undo";
import { NodeDisksDialog } from "@/nodes/NodeDisksDialog";
import { NodeFenceDialog } from "@/nodes/NodeFenceDialog";
import { NodeInterfacesDialog } from "@/nodes/NodeInterfacesDialog";
import { NodeUpdatesDialog } from "@/nodes/NodeUpdatesDialog";
import { supportsOvercommit } from "@/overcommit/model";
import { callWarned, sdnBuiltin } from "@/sdn/sdn";
import { trackTask, waitForTask } from "@/tasks/tasks";
import { Rehearse } from "@/rehearsal/lazy";

/** 그 노드에 고정했거나 그 노드에서 마지막으로 돈 VM의 수 */
export function vmCount(node: Node, vms: Vm[]): number {
  return vms.filter((vm) => (vm.spec.node ?? vm.status.node) === node.id).length;
}

/**
 * 그 노드에서 켜 둔 VM의 수: 지금 도는 노드(없으면 고정한 노드)가 그 노드이고 켜기로 된 VM — 스케줄러가 놓은(고정하지 않은)
 * VM도 센다(리뷰 1). 유지보수 확인과 비우기 대화상자가 쓴다.
 */
function runningCount(node: Node, vms: Vm[]): number {
  return vms.filter(
    (vm) => (vm.status.node ?? vm.spec.node) === node.id && vm.spec.power === "running",
  ).length;
}

/** 서버의 `NodeStatus::frozen`: 종료 정책 `freeze`로 꺼진 채 돌아오지 않은 노드. 리더가 HA VM을 옮기지 않는다. */
export function isFrozen(node: Node): boolean {
  return !node.status.online && node.status.shutdown?.action === "freeze";
}

/** 레이블을 `KEY=VALUE, …`로(키 순서) */
export function labelText(labels: Node["labels"]): string {
  return Object.entries(labels ?? {})
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([k, v]) => `${k}=${v}`)
    .join(", ");
}

/** 비우기 대화상자의 GPU VM 정책(계획 94-8b)은 그 노드에 GPU VM이 있을 때만 받는 조각이다 — 문구(`gpuUse.*`)도 함께. */
const DrainGpu = lazy(() =>
  Promise.all([
    import("@/gpu/use/DrainGpu"),
    import("@/gpu/use/strings").then((s) => s.loadGpuUseStrings()),
  ]).then(([m]) => ({ default: m.DrainGpu })),
);

/** 노드 배율(계획 86-4)은 늦게 읽는 조각이다 — 문구는 설정 화면의 것을 함께 받는다. */
const NodeOvercommitDialog = lazy(async () => {
  const [m] = await Promise.all([
    import("@/settings/NodeOvercommitDialog"),
    import("@/settings/strings").then((s) => s.loadSettingsStrings()),
  ]);
  return { default: m.NodeOvercommitDialog };
});

/** 노드 동작이 여는 대화상자 */
type NodeDialog =
  | "updates"
  | "interfaces"
  | "disks"
  | "fence"
  | "labels"
  | "overcommit"
  | "drain"
  | "start"
  | "end"
  | "unfreeze"
  | "remove";

/**
 * 노드 동작(유지보수·비우기·업데이트·인터페이스·디스크·레이블·펜스·얼림 풀기·지우기)과 그 대화상자. 노드 목록의 행
 * 메뉴와 노드 상세 머리(`ResourceHeader`)가 함께 쓴다. `items`는 메뉴 항목, `dialogs`는 열린 대화상자다.
 * 대화상자를 닫으면 마지막으로 누른 메뉴 단추(`trigger`)로 포커스가 돌아간다.
 */
export function useNodeActions({ onRemoved }: { onRemoved?(node: Node): void } = {}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const vms = useList("vm");
  const nodes = useList("node");
  const settings = useSettings();
  // `GET /cluster`는 루트 `cluster.read` — 없으면 묻지 않는다(403을 되풀이하지 않게, 리뷰 1)
  const cluster = useQuery({
    queryKey: ["cluster"],
    queryFn: () => call(api.GET("/cluster")),
    enabled: perms.has("cluster.read"),
  });
  const tasks = useTaskIndex();
  const [open, setOpen] = useState<{ dialog: NodeDialog; node: Node } | null>(null);
  // 지우기가 409 `sdn_central_on_node`(OVN 중앙)로 거절된 노드: 대화상자에 SDN에서 빼기를 보인다(리뷰 2 웹 I-3).
  const [central, setCentral] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const write = perms.can("write", "node");
  // 유지보수·비우기·얼림 풀기는 그 노드의 `node.maintain`(계획 101 — 호스트 폴더로 위임). 루트 `cluster.admin`은 모두 가진다.
  const maintains = (node: Node) => perms.has("node.maintain", objectTarget("node", node));
  // 업데이트·인터페이스는 루트 읽기(`cluster.read`) 끝점이다 — 위임받은 사람에게는 감춘다.
  const readsCluster = perms.has("cluster.read");
  // 노드 배율(계획 86-4)은 클러스터 설정 쓰기다(루트 `cluster.admin`). 모든 노드가 기능 `overcommit`을 알 때만 보인다.
  const overcommit = perms.can("write", "settings") && supportsOvercommit(nodes.data);
  // 유지보수·비우기가 409 `ceph_not_ok_to_stop`으로 거절됐으면(계획 130-3) 대화상자에 "그래도" 상자를 보인다.
  const [cephBlocked, setCephBlocked] = useState(false);
  const [cephForce, setCephForce] = useState(false);
  const close = () => {
    setOpen(null);
    setCephBlocked(false);
    setCephForce(false);
  };
  /** Ceph가 지금 멈추면 안 된다고 거절했으면 "그래도" 상자를 보이고 대화상자에 그 까닭을 보인다. */
  function cephRefused(err: unknown): boolean {
    if (err instanceof ApiError && err.code === "ceph_not_ok_to_stop") {
      setCephBlocked(true);
      return true;
    }
    return false;
  }
  const show = (dialog: NodeDialog, node: Node) => setOpen({ dialog, node });
  const node = open?.node;
  const opened = (dialog: NodeDialog) => (open?.dialog === dialog ? open.node : null);

  /** 그 노드의 비우기 Task가 끝나지 않았는지 */
  const isDraining = (node: Node) =>
    (tasks.get(node.id) ?? []).some((task) => task.spec.op.kind === "node-drain");

  async function setMaintenance(node: Node, maintenance: boolean, force = false) {
    // 서버 Task가 없는 쓰기라 먼저 보이고, 실패하면 되돌린다(설계 §5.5).
    const undo = optimistic(queryClient, "node", node.id, (n) => ({
      ...n,
      spec: { ...n.spec, maintenance },
    }));
    try {
      // 위임받은 사람(루트 `cluster.admin` 없음)은 유지보수만 바꾸는 길(계획 101 — 그 노드의 `node.maintain`)
      const updated = write
        ? await call(
            api.PUT("/nodes/{key}", {
              params: {
                path: { key: node.id },
                header: { "If-Match": node.revision },
                query: force ? { force } : undefined,
              },
              body: { labels: node.labels, spec: { ...node.spec, maintenance } },
            }),
          )
        : await call(
            api.POST("/nodes/{key}/maintenance", {
              params: { path: { key: node.id } },
              body: force ? { enabled: maintenance, force } : { enabled: maintenance },
            }),
          );
      // watch 이벤트보다 먼저 반영한다(곧바로 다시 바꿔도 새 revision으로 보낸다).
      putResource(queryClient, "node", updated);
      toast.success(
        t(maintenance ? "nodes.maintenanceOn" : "nodes.maintenanceOff", { name: node.name }),
      );
    } catch (err) {
      undo();
      // Ceph의 거절은 대화상자가 까닭과 "그래도" 상자를 보인다.
      if (cephRefused(err)) {
        throw new Error(errorMessage(t, err), { cause: err });
      }
      toast.error(t("vms.actionFailed", { name: node.name, error: errorMessage(t, err) }));
    }
  }

  /**
   * 유지보수 켜기·끄기. 켜기는 무엇이 바뀌는지 말하고 묻는다(계획 85-4 — 목록 줄의 주 동작이 되어 잘못 누르기 쉽다). 끝내기는
   * 진행 중인 비우기가 멈출 때만 묻는다.
   */
  const toggleMaintenance = (node: Node) =>
    !node.spec.maintenance
      ? show("start", node)
      : isDraining(node)
        ? show("end", node)
        : void setMaintenance(node, false);

  const drainReason = (node: Node) =>
    !node.status.online
      ? "nodes.drain.reason.offline"
      : node.status.hypervisor === "qemu-hvf"
        ? "nodes.drain.reason.hvf"
        : isDraining(node)
          ? "nodes.drain.reason.draining"
          : null;

  /**
   * 메뉴 항목. 단추로 따로 둔 동작은 뺀다 — `maintenance`가 거짓이면 유지보수(목록 줄의 주 동작·상세 머리), `drain`이 거짓이면
   * 비우기(상세 머리). 쓰기 권한이 없으면 업데이트·인터페이스만 보인다.
   */
  function items(
    node: Node,
    { maintenance = true, drain = true }: { maintenance?: boolean; drain?: boolean } = {},
  ) {
    const witness = node.spec.witness;
    return (
      <>
        {maintains(node) && maintenance && (
          <DropdownMenuItem onSelect={() => toggleMaintenance(node)}>
            {t(node.spec.maintenance ? "nodes.endMaintenance" : "nodes.startMaintenance")}
          </DropdownMenuItem>
        )}
        {/* 위트니스는 VM을 돌리지 않는다. */}
        {maintains(node) && drain && !witness && (
          <ReasonMenuItem reason={drainReason(node)} onSelect={() => show("drain", node)}>
            {t("nodes.drain.menu")}
          </ReasonMenuItem>
        )}
        {readsCluster && node.status.updates && (
          <DropdownMenuItem onSelect={() => show("updates", node)}>
            {t("nodes.updates.menu")}
          </DropdownMenuItem>
        )}
        {readsCluster && !witness && (
          <DropdownMenuItem onSelect={() => show("interfaces", node)}>
            {t("nodes.interfaces.menu")}
          </DropdownMenuItem>
        )}
        {write && !witness && (
          <DropdownMenuItem onSelect={() => show("disks", node)}>
            {t("nodes.disks.menu")}
          </DropdownMenuItem>
        )}
        {write && (
          <DropdownMenuItem onSelect={() => show("labels", node)}>
            {t("nodes.labelsMenu")}
          </DropdownMenuItem>
        )}
        {/* 위트니스는 VM을 돌리지 않는다. 클러스터 한도가 꺼져 있으면 노드 값만 둘 수 없다(서버 400). */}
        {overcommit && !witness && (
          <ReasonMenuItem
            reason={settings.data && !settings.data.spec.overcommit ? "nodes.overcommit.off" : null}
            onSelect={() => show("overcommit", node)}
          >
            {t("nodes.overcommit.menu")}
          </ReasonMenuItem>
        )}
        {/* 위트니스는 HA VM을 돌리지 않아 끌 일이 없다. */}
        {write && !witness && (
          <DropdownMenuItem onSelect={() => show("fence", node)}>
            {t("nodes.fence.menu")}
          </DropdownMenuItem>
        )}
        {maintains(node) && isFrozen(node) && (
          <DropdownMenuItem onSelect={() => show("unfreeze", node)}>
            {t("nodes.unfreeze.menu")}
          </DropdownMenuItem>
        )}
        {write && (
          <>
            <DropdownMenuSeparator />
            <ReasonMenuItem
              variant="destructive"
              // 살아 있는 노드는 그 노드에서 `oplctl cluster leave`로 뺀다(서버도 막는다).
              reason={
                node.id === cluster.data?.node
                  ? "nodes.reason.thisNode"
                  : node.status.online
                    ? "nodes.reason.online"
                    : null
              }
              onSelect={() => show("remove", node)}
            >
              {t("nodes.remove")}
            </ReasonMenuItem>
          </>
        )}
      </>
    );
  }

  const removing = opened("remove");
  const draining = opened("drain");
  const starting = opened("start");
  const ending = opened("end");
  const unfreezing = opened("unfreeze");
  const dialogs = (
    <>
      {open?.dialog === "updates" && (
        <NodeUpdatesDialog node={open.node} returnFocus={trigger} onClose={close} />
      )}
      {open?.dialog === "interfaces" && (
        <NodeInterfacesDialog node={open.node} returnFocus={trigger} onClose={close} />
      )}
      {open?.dialog === "disks" && (
        <NodeDisksDialog node={open.node} returnFocus={trigger} onClose={close} />
      )}
      {open?.dialog === "fence" && (
        <NodeFenceDialog node={open.node} returnFocus={trigger} onClose={close} />
      )}
      {open?.dialog === "labels" && (
        <LabelsDialog node={open.node} returnFocus={trigger} onClose={close} />
      )}
      {open?.dialog === "overcommit" && (
        <Suspense fallback={null}>
          <NodeOvercommitDialog node={open.node} returnFocus={trigger} onClose={close} />
        </Suspense>
      )}
      <ConfirmDialog
        open={draining !== null}
        onOpenChange={(o) => !o && close()}
        title={t("nodes.drain.title", { name: draining?.name ?? node?.name })}
        description={t("nodes.drain.description")}
        confirmLabel={t("nodes.drain.confirm")}
        returnFocus={trigger}
        onConfirm={async () => {
          const node = draining!;
          try {
            const task = await call(
              api.POST("/nodes/{key}/drain", {
                params: { path: { key: node.id }, query: cephForce ? { force: true } : undefined },
              }),
            );
            trackTask(task, t("tasks.op.node-drain", { target: node.name }));
          } catch (err) {
            cephRefused(err);
            throw new Error(
              err instanceof ApiError
                ? codeMessage(t, err.code, err.message, "nodes.drain.errors")
                : errorMessage(t, err),
              { cause: err },
            );
          }
        }}
      >
        {/* VM 목록을 다 읽기 전에는 세지 않는다. */}
        {draining && vms.isSuccess && (
          <p className="text-sm">
            {t("nodes.drain.running", { count: runningCount(draining, vms.data) })}
          </p>
        )}
        <p className="text-sm text-muted-foreground">{t("nodes.drain.localNote")}</p>
        {cephBlocked && <CephForce checked={cephForce} onChange={setCephForce} />}
        {draining &&
          vms.isSuccess &&
          vms.data.some(
            (vm) => (vm.status.node ?? vm.spec.node) === draining.id && vmHasGpu(vm),
          ) && (
            <Suspense fallback={null}>
              <DrainGpu node={draining} vms={vms.data} />
            </Suspense>
          )}
        {/* 비우기 미리 보기(계획 81): 비우기 Task와 같은 차례·대상 고르기의 시뮬레이션 한 단계 */}
        {draining && (
          <Suspense fallback={null}>
            <DrainPreview node={draining} />
          </Suspense>
        )}
        {draining && (
          <Rehearse nodeOff changes={[{ node_off: { node: draining.id, remove: false } }]} />
        )}
      </ConfirmDialog>
      <ConfirmDialog
        open={starting !== null}
        onOpenChange={(o) => !o && close()}
        title={t("nodes.maintenance.title", { name: starting?.name ?? node?.name })}
        description={t("nodes.maintenance.description")}
        confirmLabel={t("nodes.startMaintenance")}
        returnFocus={trigger}
        onConfirm={() => setMaintenance(starting!, true, cephForce)}
      >
        {/* 유지보수는 VM을 옮기지 않는다 — 도는 VM 수와 옮기는 길(비우기)을 함께 말한다. */}
        {starting && vms.isSuccess && !starting.spec.witness && (
          <p className="text-sm">
            {t("nodes.maintenance.running", { count: runningCount(starting, vms.data) })}
          </p>
        )}
        <ul className="flex list-disc flex-col gap-1 pl-5 text-sm text-muted-foreground">
          <li>{t("nodes.maintenance.noNew")}</li>
          <li>{t("nodes.maintenance.stay")}</li>
          {starting && !starting.spec.witness && <li>{t("nodes.maintenance.drainHint")}</li>}
        </ul>
        {cephBlocked && <CephForce checked={cephForce} onChange={setCephForce} />}
      </ConfirmDialog>
      <ConfirmDialog
        open={ending !== null}
        onOpenChange={(o) => !o && close()}
        title={t("nodes.drain.endTitle", { name: ending?.name ?? node?.name })}
        description={t("nodes.drain.endDescription")}
        confirmLabel={t("nodes.endMaintenance")}
        returnFocus={trigger}
        onConfirm={() => setMaintenance(ending!, false)}
      />
      <ConfirmDialog
        open={unfreezing !== null}
        onOpenChange={(o) => !o && close()}
        title={t("nodes.unfreeze.title", { name: unfreezing?.name ?? node?.name })}
        description={t("nodes.unfreeze.description")}
        confirmLabel={t("nodes.unfreeze.confirm")}
        returnFocus={trigger}
        onConfirm={async () => {
          const node = unfreezing!;
          try {
            await call(api.POST("/nodes/{key}/unfreeze", { params: { path: { key: node.id } } }));
          } catch (err) {
            cephRefused(err);
            throw new Error(
              err instanceof ApiError
                ? codeMessage(t, err.code, err.message, "nodes.unfreeze.errors")
                : errorMessage(t, err),
              { cause: err },
            );
          }
          toast.success(t("nodes.unfreeze.done", { name: node.name }));
        }}
      />
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => {
          if (!o) {
            setCentral(null);
            close();
          }
        }}
        title={t("nodes.removeTitle", { name: removing?.name ?? node?.name })}
        description={t("nodes.removeDescription")}
        confirmLabel={t("nodes.remove")}
        typeToConfirm={removing?.name}
        impact={
          removing && vms.isSuccess
            ? [t("impact.vmsAssigned", { count: vmCount(removing, vms.data) })]
            : undefined
        }
        returnFocus={trigger}
        onConfirm={async () => {
          const node = removing!;
          let removed;
          try {
            removed = await call(
              api.DELETE("/nodes/{key}", { params: { path: { key: node.id } } }),
            );
          } catch (err) {
            if (err instanceof ApiError && err.code === "sdn_central_on_node") {
              setCentral(node.id);
              throw new Error(t("nodes.sdnCentral", { name: node.name }), { cause: err });
            }
            throw err;
          }
          toast.success(t("nodes.removed", { name: node.name }));
          // 손으로 할 일(예: Ceph 데몬 노드였으면 Ceph에서 치우기)
          for (const warning of removed?.warnings ?? []) {
            toast.warning(warning, { duration: Infinity });
          }
          onRemoved?.(node);
        }}
      >
        {removing && (
          <Rehearse nodeOff changes={[{ node_off: { node: removing.id, remove: true } }]} />
        )}
        {removing &&
          perms.can("write", "sdn") &&
          // 지우기가 409로 거절된 중앙(이름을 쳐서 확인한 뒤): 계획 92-4 — 모든 노드가 `sdn-builtin`이면 "중앙 넘기고 지우기"(빼기
          // Task가 끝나면 지우기 — 자동 관리가 다른 중앙을 더한다), 아니면 SDN에서 빼기만(지금 그대로).
          (central === removing.id && sdnBuiltin(nodes.data) ? (
            <div>
              <Button
                variant="outline"
                size="sm"
                disabled={leaving}
                onClick={() => {
                  const node = removing;
                  setLeaving(true);
                  void (async () => {
                    try {
                      const { data, warning } = await callWarned(
                        api.DELETE("/sdn/centrals/{node}", {
                          params: { path: { node: node.id } },
                        }),
                      );
                      trackTask(data, t("tasks.op.sdn-central-remove", { node: node.name }));
                      if (warning) {
                        toast.warning(warning);
                      }
                      await waitForTask(queryClient, data.id);
                      const removed = await call(
                        api.DELETE("/nodes/{key}", { params: { path: { key: node.id } } }),
                      );
                      toast.success(t("nodes.removed", { name: node.name }));
                      for (const w of removed?.warnings ?? []) {
                        toast.warning(w, { duration: Infinity });
                      }
                      setCentral(null);
                      close();
                      onRemoved?.(node);
                    } catch (err) {
                      toast.error(errorMessage(t, err));
                    } finally {
                      setLeaving(false);
                    }
                  })();
                }}
              >
                {t("nodes.sdnHandoff")}
              </Button>
            </div>
          ) : (
            central === removing.id && (
              <div>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={leaving}
                  onClick={() => {
                    const node = removing;
                    setLeaving(true);
                    void callWarned(
                      api.DELETE("/sdn/centrals/{node}", { params: { path: { node: node.id } } }),
                    )
                      .then(({ data, warning }) => {
                        trackTask(data, t("tasks.op.sdn-central-remove", { node: node.name }));
                        if (warning) {
                          toast.warning(warning);
                        }
                        setCentral(null);
                        close();
                      })
                      .catch((err: unknown) => toast.error(errorMessage(t, err)))
                      .finally(() => setLeaving(false));
                  }}
                >
                  {t("nodes.sdnCentralRemove")}
                </Button>
              </div>
            )
          ))}
      </ConfirmDialog>
    </>
  );

  return {
    write,
    maintains,
    readsCluster,
    items,
    dialogs,
    trigger,
    /** 메뉴를 연 단추를 기억한다(`onPointerDown`·`onKeyDown`). */
    rememberTrigger: (e: React.SyntheticEvent<HTMLButtonElement>) => {
      trigger.current = e.currentTarget;
    },
    /** 이 단추를 기억한다(줄 동작 `RowActions`의 주 동작·⋯ 단추) */
    remember: (button: HTMLElement) => {
      trigger.current = button as HTMLButtonElement;
    },
    show,
    toggleMaintenance,
    drainReason,
  };
}

/** 노드 레이블 고치기. 열 때만 그린다. 배치 규칙의 `node_tag`(예: `zone=rack-a`)가 이 레이블을 본다. */
function LabelsDialog({
  node,
  returnFocus,
  onClose,
}: {
  node: Node;
  returnFocus: React.RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [text, setText] = useState(() => labelText(node.labels));
  const [error, setError] = useState<string | undefined>();
  const parsed = parseLabels(text);
  const unchanged = parsed !== null && labelText(parsed) === labelText(node.labels);
  /** 저장할 때의 실시간 목록에 있는 노드(노드 status가 자주 바뀌어 revision이 오른다) */
  const latest = () =>
    queryClient.getQueryData<List<Node>>(listKey("node"))?.items.find((n) => n.id === node.id) ??
    node;

  /** 레이블을 쓴다. 먼저 목록에 보이고 실패하면 되돌린다. */
  async function save(current: Node, labels: Record<string, string>) {
    const undo = optimistic(queryClient, "node", node.id, (n) => ({ ...n, labels }));
    try {
      const updated = await call(
        api.PUT("/nodes/{key}", {
          params: { path: { key: node.id }, header: { "If-Match": current.revision } },
          body: { labels, spec: current.spec },
        }),
      );
      putResource(queryClient, "node", updated);
    } catch (err) {
      undo();
      throw err;
    }
  }

  async function submit() {
    if (parsed === null) {
      setError("nodes.errors.labels");
      return false;
    }
    const current = latest();
    // 연 사이 다른 곳에서 레이블이 바뀌었으면 덮지 않는다.
    if (labelText(current.labels) !== labelText(node.labels)) {
      setError("nodes.errors.labelsChanged");
      return false;
    }
    const before = current.labels ?? {};
    await save(current, parsed);
    // 10초 동안 이전 레이블로 되돌린다. 그 사이 다른 곳에서 바꿨으면 덮지 않는다.
    undoToast(t, t("nodes.labelsSaved", { name: node.name }), async () => {
      const now = latest();
      if (labelText(now.labels) !== labelText(parsed)) {
        toast.error(t("nodes.errors.labelsChanged"));
        return;
      }
      try {
        await save(now, before);
        toast.success(t("common.undone"));
      } catch (err) {
        toast.error(t("vms.actionFailed", { name: node.name, error: errorMessage(t, err) }));
      }
    });
  }

  return (
    <FormDialog
      title={t("nodes.labelsTitle", { name: node.name })}
      description={t("nodes.labelsDescription")}
      submitLabel={t("common.save")}
      submitDisabled={unchanged}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="node-labels" label={t("nodes.labels")} error={error} help={t("nodes.labelsHint")}>
        {(a11y) => (
          <Input
            id="node-labels"
            placeholder="zone=rack-a, ssd=true"
            value={text}
            onChange={(e) => setText(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}

/** Ceph가 지금 이 노드를 멈추면 안 된다고 했을 때(409 `ceph_not_ok_to_stop`) 그래도 하기(계획 130-3) */
function CephForce({ checked, onChange }: { checked: boolean; onChange(v: boolean): void }) {
  const { t } = useTranslation();
  const id = useId();
  return (
    <div className="flex items-start gap-2 rounded-md border border-warning p-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id} className="text-sm leading-snug">
        {t("nodes.cephForce")}
      </Label>
    </div>
  );
}
