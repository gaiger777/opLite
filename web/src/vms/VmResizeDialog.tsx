// 행 메뉴의 "vCPU·메모리 변경"(계획 137): 실행 중인 VM은 상한 안에서 바로(핫플러그 Task), 꺼진 VM은 스펙만 바꾼다. VM 편집과
// 같은 `PUT /vms/{key}`다. 바로 못 바꾸는 칸은 막고 까닭을 말한다. VM ⋯ 메뉴가 열 때만 받는다.
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { Field } from "@/components/Field";
import { focusBack } from "@/components/focusBack";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { errorMessage } from "@/i18n/errors";
import { putVmSpec } from "@/vms/quick";
import { fieldError, type ResizeField, resizedSpec, resizeLimits } from "@/vms/resize";
import { trackHotplug } from "@/vms/form/submit";

export function VmResizeDialog({
  vm,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const nodes = useList("node");
  const node = nodes.data?.find((n) => n.id === (vm.status.node ?? vm.spec.node));
  const limits = resizeLimits(vm, node);
  const [vcpus, setVcpus] = useState(String(limits.vcpus.now));
  const [memory, setMemory] = useState(String(limits.memory.now));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const vcpuError = fieldError(limits.vcpus, vcpus, "vcpus");
  const memoryError = fieldError(limits.memory, memory, "memory");
  const open = (f: ResizeField) => f.mode !== "blocked";
  const changed =
    (open(limits.vcpus) && Number(vcpus) !== limits.vcpus.now) ||
    (open(limits.memory) && Number(memory) !== limits.memory.now);
  const live = limits.vcpus.mode === "live" || limits.memory.mode === "live";
  const stopped = limits.vcpus.mode === "boot";

  async function apply() {
    setBusy(true);
    setError(null);
    try {
      // 막힌 칸은 스펙의 값 그대로 보낸다(바꾸지 않는다).
      const cpu = open(limits.vcpus)
        ? Number(vcpus)
        : (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores;
      const mem = open(limits.memory) ? Number(memory) : vm.spec.memory_mib;
      const task = await putVmSpec(api, vm, resizedSpec(vm, cpu, mem));
      if (task) {
        void trackHotplug(task, t("tasks.op.vm-hotplug", { target: vm.name }), api);
      } else {
        toast.success(
          t(stopped ? "vms.resize.savedStopped" : "vms.resize.saved", { name: vm.name }),
        );
      }
      onClose();
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent onCloseAutoFocus={(e) => focusBack(e, returnFocus)}>
        <DialogHeader>
          <DialogTitle>{t("vms.resize.title", { name: vm.name })}</DialogTitle>
          <DialogDescription className="break-keep">
            {stopped
              ? t("vms.resize.stoppedNote")
              : live
                ? t("vms.resize.liveNote")
                : t("vms.resize.blockedNote")}
          </DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (changed && !vcpuError && !memoryError && !busy) void apply();
          }}
        >
          <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4">
            <ResizeInput
              id="vm-resize-vcpus"
              label={t("vms.vcpus")}
              field={limits.vcpus}
              value={vcpus}
              onChange={setVcpus}
              error={vcpuError}
              format={String}
            />
            <ResizeInput
              id="vm-resize-memory"
              label={t("vms.resize.memory")}
              field={limits.memory}
              value={memory}
              onChange={setMemory}
              error={memoryError}
              format={(n) => `${n} MiB`}
            />
          </fieldset>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={!changed || !!vcpuError || !!memoryError || busy}>
              {t("vms.resize.apply")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** 한 칸: 지금 값과 범위를 한 줄 도움말로, 막혔으면 입력을 막고 까닭을 보인다. */
function ResizeInput({
  id,
  label,
  field,
  value,
  onChange,
  error,
  format,
}: {
  id: string;
  label: string;
  field: ResizeField;
  value: string;
  onChange(value: string): void;
  error: { key: string; values?: Record<string, string | number> } | null;
  format(n: number): string;
}) {
  const { t } = useTranslation();
  const now = format(field.now);
  const help =
    field.mode === "blocked"
      ? t("vms.resize.blocked", { now, reason: t(field.reason.key, field.reason.values) })
      : field.mode === "live"
        ? t("vms.resize.liveRange", { now, min: format(field.min), max: format(field.max!) })
        : field.max !== null
          ? t("vms.resize.bootMax", { now, max: format(field.max) })
          : t("vms.resize.bootNow", { now });
  return (
    <Field
      id={id}
      label={label}
      help={help}
      error={error?.key}
      errorValues={
        error?.values &&
        Object.fromEntries(Object.entries(error.values).map(([k, v]) => [k, String(v)]))
      }
    >
      {(a11y) => (
        <Input
          id={id}
          {...a11y}
          type="number"
          inputMode="numeric"
          disabled={field.mode === "blocked"}
          min={field.mode === "blocked" ? undefined : field.min}
          max={field.mode === "blocked" ? undefined : (field.max ?? undefined)}
          step={field.mode === "blocked" ? undefined : field.step}
          value={field.mode === "blocked" ? String(field.now) : value}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}
