// 무중단 이중화(계획 177)를 켜고 끄고 넘겨 보는 확인. 켜기는 무엇을 더 쓰고 무엇이 안 되는지를 먼저 알린다. 함께 쓸 수 없는 것은
// 서버가 판정한다(409 `ft_conflict`의 `details.conflicts`). VM ⋯ 메뉴와 개요 카드가 열 때만 받는다.
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Task, Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatMib } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";
import { isStopped } from "@/vms/actions";

export type FtMode = "ft-enable" | "ft-disable" | "ft-test" | "ft-take";

function conflicts(err: unknown): string[] | null {
  if (!(err instanceof ApiError) || err.code !== "ft_conflict") {
    return null;
  }
  const list = (err.details as { conflicts?: unknown } | null)?.conflicts;
  return Array.isArray(list) ? list.map(String) : null;
}

export function FtDialog({
  vm,
  mode,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  mode: FtMode;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const can = useVmCan(vm);
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const [node, setNode] = useState("");
  const [pool, setPool] = useState("");
  const enable = mode === "ft-enable";
  const which = (
    {
      "ft-enable": "enable",
      "ft-disable": "disable",
      "ft-test": "test",
      "ft-take": "take",
    } as const
  )[mode];
  const running = !isStopped(vm);
  const here = vm.spec.node ?? vm.status.node;
  const others = (nodes.data ?? []).filter((n) => n.id !== here && n.status.ft?.ready);
  const params = { path: { key: vm.id } };

  async function turnOn() {
    try {
      await call(
        api.PUT("/vms/{key}/ft", {
          params,
          body: { ...(node && { secondary_node: node }), ...(pool && { pool }) },
        }),
      );
    } catch (err) {
      const list = conflicts(err);
      if (list) {
        const fields = list.map((c) => t(`ft.conflict.${c}`, { defaultValue: c })).join(", ");
        throw new Error(t("ft.conflicts", { fields }), { cause: err });
      }
      throw err;
    }
    toast.success(t(running ? "ft.enabledRestart" : "ft.enabled", { name: vm.name }));
  }

  async function confirm() {
    if (enable) {
      await turnOn();
    } else if (mode === "ft-disable") {
      // 이중화한 적이 있으면 Task, 없으면 바뀐 VM이 온다.
      const done = await call(api.DELETE("/vms/{key}/ft", { params }));
      if ("op" in done.spec) {
        trackTask(done as Task, t("tasks.op.vm-ft-disable", { target: vm.name }));
      } else {
        toast.success(t("ft.disabled", { name: vm.name }));
      }
    } else if (mode === "ft-take") {
      await call(api.POST("/vms/{key}/ft/take-over", { params, body: { confirm: vm.name } }));
      toast.success(t("ft.taken", { name: vm.name }));
    } else {
      const task = await call(api.POST("/vms/{key}/ft/test-failover", { params }));
      trackTask(task, t("tasks.op.vm-ft-test-failover", { target: vm.name }));
    }
  }

  const notes = [
    ...(running ? [t("ft.note.restart")] : []),
    t("ft.note.memory", { memory: formatMib(vm.spec.memory_mib * 2) }),
    t("ft.note.network"),
    t("ft.note.limits"),
    ...(nodes.data && nodes.data.length > 2 ? [] : [t("ft.note.twoNodes")]),
    t("ft.note.experimental"),
  ];
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => !open && onClose()}
      title={t(`ft.${which}Title`, { name: vm.name })}
      description={t(`ft.${which}Description`)}
      confirmLabel={t(`ft.${which}`)}
      typeToConfirm={mode === "ft-take" ? vm.name : undefined}
      returnFocus={returnFocus}
      onConfirm={confirm}
    >
      {enable && (
        <>
          <ul className="flex list-disc flex-col gap-1 pb-2 pl-5 text-[13px] text-muted-foreground">
            {notes.map((note) => (
              <li key={note}>{note}</li>
            ))}
          </ul>
          {/* 노드를 고르는 것은 옮기기와 같은 권한이다(서버 `check_use_of`). */}
          {can("vm.migrate") && others.length > 0 && (
            <Field id="ft-node" label={t("ft.node")}>
              <NativeSelect
                id="ft-node"
                className="w-full"
                value={node}
                onChange={(e) => setNode(e.target.value)}
              >
                <NativeSelectOption value="">{t("ft.nodeAuto")}</NativeSelectOption>
                {others.map((n) => (
                  <NativeSelectOption key={n.id} value={n.id}>
                    {n.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          )}
          {(pools.data ?? []).length > 0 && (
            <Field id="ft-pool" label={t("ft.pool")}>
              <NativeSelect
                id="ft-pool"
                className="w-full"
                value={pool}
                onChange={(e) => setPool(e.target.value)}
              >
                <NativeSelectOption value="">{t("ft.poolAuto")}</NativeSelectOption>
                {pools.data?.map((p) => (
                  <NativeSelectOption key={p.id} value={p.id}>
                    {p.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          )}
        </>
      )}
    </ConfirmDialog>
  );
}
