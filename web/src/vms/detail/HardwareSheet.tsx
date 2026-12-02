import type { RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { Vm } from "@/api/types";
import { CreateSheet } from "@/components/CreateSheet";
import { HOTPLUG_ERROR_CODES, serverErrorMessage } from "@/i18n/errors";
import { emptyDisk, MAX_NICS, type VmFormValues } from "@/vms/form";
import { NEW_NIC } from "@/vms/form/NicsSection";
import { errorCounts, type FormStep } from "@/vms/form/steps";
import { trackHotplug } from "@/vms/form/submit";
import { ChangeList, RunningNotes, useVmEdit } from "@/vms/form/useVmEdit";
import { deviceMode } from "@/vms/hotplug";

/** "+ 디스크"·"+ 네트워크 카드": 구획의 더하기 단추를 누른 것과 같은 빈 줄을 더해 둔다(켠 채로 붙일 수 없으면 그대로 연다). */
function withNewRow(vm: Vm, step: FormStep) {
  return (values: VmFormValues): VmFormValues => {
    const mode = deviceMode(vm);
    if (mode === "locked" || mode === "restart") {
      return values;
    }
    if (step === "disks") {
      return {
        ...values,
        disks: [...values.disks, { ...emptyDisk("", values.disks.length), kind: "existing" }],
      };
    }
    if (step === "nics" && values.nics.length < MAX_NICS) {
      return { ...values, nics: [...values.nics, { ...NEW_NIC }] };
    }
    return values;
  };
}

/**
 * 하드웨어 탭의 고치기 서랍(계획 85-2 틀 T3-B): VM 고치기 폼의 **한 구획**만 보인다. 값·검사·보내기는 편집 화면과 같은
 * `useVmEdit`라 같은 변경이면 같은 `PUT /vms/{key}` 본문이 나간다. 바뀐 것마다 "곧바로 적용"·"재시작 뒤 적용"을 보이고, 바뀐 것이
 * 없으면 저장 단추가 막힌다. 다른 구획도 함께 바꾸려면 편집 화면으로 간다.
 */
export function HardwareSheet({
  vm,
  step,
  add,
  returnFocus,
  onClose,
}: {
  vm: Vm;
  step: FormStep;
  /** 빈 줄을 더해 둔 채 연다 */
  add: boolean;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const form = useVmEdit(vm, add ? withNewRow(vm, step) : undefined);
  const name = t(`vmForm.step.${step}`);

  async function submit() {
    const found = form.check();
    if (Object.keys(found).length > 0) {
      // 이 서랍에 없는 구획의 오류면 그 칸이 보이지 않는다 — 편집 화면에서 고치라고 알린다.
      if (!errorCounts(found)[step]) {
        throw new Error(t("vms.hw.otherErrors"));
      }
      return false;
    }
    try {
      const task = await form.send();
      // 실행 중인 VM의 하드웨어를 바꾸는 Task를 알림으로 지켜본다.
      if (task) {
        void trackHotplug(task, t("tasks.op.vm-hotplug", { target: vm.name }));
      }
    } catch (err) {
      // 하드웨어를 바꾸지 못한 까닭(어느 장치를 왜)은 서버의 설명이 말한다.
      throw new Error(serverErrorMessage(t, err, HOTPLUG_ERROR_CODES), { cause: err });
    }
  }

  return (
    <CreateSheet
      title={t("vms.hw.sheetTitle", { name: vm.name, section: name })}
      description={t("vms.hw.sheetDescription")}
      submitLabel={t("common.save")}
      submitDisabled={form.changes.length === 0}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <RunningNotes mode={form.mode} />
      {form.section(step)}
      {/* 바뀐 것은 긴 구획을 내리는 동안에도 단추 줄 위에 붙어 보인다 */}
      <div
        aria-live="polite"
        className="sticky -bottom-4 -mx-5 flex flex-col gap-1 border-t bg-popover px-5 py-2 text-[13px]"
      >
        {form.changes.length > 0 ? (
          <>
            <p className="font-medium">{t("vmForm.changed", { count: form.changes.length })}</p>
            <ChangeList changes={form.changes} />
          </>
        ) : (
          <p className="text-muted-foreground">{t("vmForm.unchanged")}</p>
        )}
        <p className="text-muted-foreground">
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}/edit?section=${step}`}
            className="underline underline-offset-2"
          >
            {t("vms.hw.toEdit")}
          </Link>
        </p>
      </div>
    </CreateSheet>
  );
}
