// 꺼진 VM을 암호화하거나 암호화를 푸는 확인(계획 103 §7 — `POST /vms/{key}/encrypt`·`/decrypt`, Task `vm-encrypt`·
// `vm-decrypt`). 디스크마다 같은 풀에 새 볼륨으로 복사해 바꿔 끼운다는 것과 스냅샷을 먼저 지워야 한다는 것을 알린다. 서버의
// 409(`vm_running`·`vm_has_snapshots`·`vtpm_encrypted` …)는 대화상자가 그대로 보인다. VM ⋯ 메뉴가 열 때만 받는다.
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { defaultProvider, useKeyProviders } from "@/encryption/model";
import { trackTask } from "@/tasks/tasks";
import { isStopped } from "@/vms/actions";

export function VmEncryptDialog({
  vm,
  mode,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  mode: "encrypt" | "decrypt";
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const encrypt = mode === "encrypt";
  const providers = useKeyProviders(encrypt);
  const snapshots = useList("snapshot");
  const [picked, setPicked] = useState<string | null>(null);
  const list = providers.data ?? [];
  const provider = picked ?? defaultProvider(list)?.name ?? "";
  // 스냅샷 목록을 모르면 스냅샷으로는 막지 않는다(서버가 409로 알린다).
  const snapshotCount = (snapshots.data ?? []).filter((s) => s.spec.vm === vm.id).length;
  const blocked = !isStopped(vm)
    ? t("errors.vm_running")
    : snapshotCount > 0
      ? t("encryption.snapshotsFirst", { count: snapshotCount })
      : encrypt && providers.isSuccess && list.length === 0
        ? t("encryption.noProvider")
        : null;
  return (
    <ConfirmDialog
      open
      onOpenChange={(open) => !open && onClose()}
      title={t(encrypt ? "encryption.encryptTitle" : "encryption.decryptTitle", { name: vm.name })}
      description={t(encrypt ? "encryption.encryptDescription" : "encryption.decryptDescription")}
      confirmLabel={t(encrypt ? "encryption.encrypt" : "encryption.decrypt")}
      confirmDisabled={blocked !== null || (encrypt && !providers.isSuccess)}
      returnFocus={returnFocus}
      onConfirm={async () => {
        const path = { params: { path: { key: vm.id } } };
        const task = encrypt
          ? await call(api.POST("/vms/{key}/encrypt", { ...path, body: { provider } }))
          : await call(api.POST("/vms/{key}/decrypt", path));
        trackTask(task, t(`tasks.op.vm-${mode}`, { target: vm.name }));
      }}
    >
      {encrypt && list.length > 1 && (
        <Field id="vm-encrypt-provider" label={t("encryption.provider")}>
          <NativeSelect
            id="vm-encrypt-provider"
            className="w-full"
            value={provider}
            onChange={(e) => setPicked(e.target.value)}
          >
            {list.map((p) => (
              <NativeSelectOption key={p.id} value={p.name}>
                {p.spec.default ? t("encryption.providerDefault", { name: p.name }) : p.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
      )}
      {blocked && <p className="text-sm text-muted-foreground">{blocked}</p>}
    </ConfirmDialog>
  );
}
