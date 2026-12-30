// 게스트 OS 패치(계획 199): VM을 고르고 원본·재부팅·스냅샷을 정한다. 여러 대는 Task 하나가 차례로 한다.
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Vm, Volume } from "@/api/types";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { vmBlock } from "@/patches/model";
import { Counts } from "@/patches/parts";
import { ScopeField } from "@/patches/ScopeField";
import { trackTask } from "@/tasks/tasks";

const KEEP_DAYS = [1, 3, 7, 14, 30] as const;
const PARALLEL = [1, 2, 3, 5, 10] as const;

/** 처음 고를 패치 파일: 저장소에 연결하지 못한 VM이 있으면 가장 최근 것(id가 UUIDv7) */
function firstFile(vms: readonly Vm[], files: readonly Volume[]): string {
  const cut = vms.some((vm) => vm.status.os_patches?.problem === "unreachable");
  return cut ? ([...files].sort((a, b) => b.id.localeCompare(a.id))[0]?.name ?? "") : "";
}

export function VmPatchDialog({
  vms,
  chosen,
  files,
  onClose,
}: {
  vms: readonly Vm[];
  /** 처음 고를 VM의 id */
  chosen: readonly string[];
  /** 고를 수 있는 패치 파일 */
  files: readonly Volume[];
  onClose(): void;
}) {
  const { t } = useTranslation();
  const able = vms.filter((vm) => !vmBlock(vm));
  const [ids, setIds] = useState(
    () => new Set(able.filter((vm) => chosen.includes(vm.id)).map((vm) => vm.id)),
  );
  const [none, setNone] = useState(false);
  const [scope, setScope] = useState<components["schemas"]["OsPatchScope"]>("security");
  const picked = able.filter((vm) => ids.has(vm.id));
  const [source, setSource] = useState(() => firstFile(picked, files));
  const [reboot, setReboot] = useState(false);
  const [days, setDays] = useState(7);
  const [parallel, setParallel] = useState(1);

  function toggle(id: string, on: boolean) {
    setNone(false);
    setIds((was) => {
      const next = new Set(was);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  async function start() {
    if (picked.length === 0) {
      setNone(true);
      return false;
    }
    const task = await call(
      api.POST("/os-patches/vms", {
        body: {
          vms: picked.map((vm) => vm.id),
          scope,
          reboot,
          snapshot_days: days,
          parallel: picked.length > 1 ? parallel : 1,
          ...(source !== "" && { source }),
        },
      }),
    );
    trackTask(
      task,
      picked.length === 1
        ? t("tasks.op.vm-os-patch", { target: picked[0]!.name })
        : t("tasks.op.vm-os-patch-many", { count: picked.length }),
    );
  }

  return (
    <CreateSheet
      title={t("patches.vm.title")}
      description={t("patches.vm.text")}
      submitLabel={t("patches.vm.start")}
      onClose={onClose}
      onSubmit={start}
    >
      <fieldset
        className="flex flex-col gap-1.5"
        aria-describedby={none ? "patch-vms-error" : undefined}
      >
        <legend className="mb-1.5 text-sm font-medium">{t("patches.vm.vms")}</legend>
        <ul className="max-h-56 divide-y overflow-y-auto rounded-lg border">
          {able.map((vm) => (
            <li key={vm.id}>
              <Label className="flex items-center gap-2 px-3 py-2 font-normal">
                <Checkbox
                  checked={ids.has(vm.id)}
                  onCheckedChange={(on) => toggle(vm.id, on === true)}
                />
                <span className="min-w-0 flex-1 break-all">{vm.name}</span>
                <Counts report={vm.status.os_patches} />
              </Label>
            </li>
          ))}
        </ul>
        {none && (
          <p id="patch-vms-error" role="alert" className="text-sm text-destructive">
            {t("patches.vm.noVms")}
          </p>
        )}
        {vms.length > able.length && (
          <p className="text-xs text-muted-foreground">
            {t("patches.vm.excluded", { count: vms.length - able.length })}
          </p>
        )}
      </fieldset>
      <ScopeField scope={scope} onChange={setScope} />
      <Field id="patch-source" label={t("patches.vm.source")} help={t("patches.vm.sourceHelp")}>
        {(a11y) => (
          <NativeSelect
            id="patch-source"
            value={source}
            onChange={(e) => setSource(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="">{t("patches.vm.repositories")}</NativeSelectOption>
            {files.map((f) => (
              <NativeSelectOption key={f.id} value={f.name}>
                {f.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="patch-snapshot"
        label={t("patches.vm.snapshot")}
        help={t(days === 0 ? "patches.vm.snapshotNoneHelp" : "patches.vm.snapshotHelp")}
      >
        {(a11y) => (
          <NativeSelect
            id="patch-snapshot"
            value={String(days)}
            onChange={(e) => setDays(Number(e.target.value))}
            {...a11y}
          >
            {KEEP_DAYS.map((d) => (
              <NativeSelectOption key={d} value={String(d)}>
                {t("patches.vm.days", { count: d })}
              </NativeSelectOption>
            ))}
            <NativeSelectOption value="0">{t("patches.vm.noSnapshot")}</NativeSelectOption>
          </NativeSelect>
        )}
      </Field>
      {picked.length > 1 && (
        <Field
          id="patch-parallel"
          label={t("patches.vm.parallel")}
          help={t("patches.vm.parallelHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="patch-parallel"
              value={String(parallel)}
              onChange={(e) => setParallel(Number(e.target.value))}
              {...a11y}
            >
              {PARALLEL.map((n) => (
                <NativeSelectOption key={n} value={String(n)}>
                  {n}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      <div className="flex flex-col gap-1">
        <Label className="flex items-center gap-2">
          <Checkbox
            checked={reboot}
            onCheckedChange={(on) => setReboot(on === true)}
            aria-describedby="patch-reboot-hint"
          />
          {t("patches.vm.reboot")}
        </Label>
        <p id="patch-reboot-hint" className="text-xs text-muted-foreground">
          {t("patches.vm.rebootHelp")}
        </p>
      </div>
    </CreateSheet>
  );
}
