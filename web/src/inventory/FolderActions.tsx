// 폴더 자체의 동작(계획 83 §4.2·§4.3 ⋯ 메뉴): 공간으로 바꾸기, 다른 부모로 옮기기.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Folder } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ImpactList } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  ancestors,
  CLUSTER,
  type Inventory,
  nodeTarget,
  pathOf,
  requiresTrust,
} from "@/inventory/model";
import { useNodeTrustList } from "@/nodes/trust";

/** 종류 폴더 → 공간(부모가 루트나 공간일 때 — 담긴 것·grant·할당량 그대로). 공간을 되돌리기는 없다(계획 102). */
export function ConvertFolderDialog({
  folder,
  path,
  onClose,
}: {
  folder: Folder;
  path: string;
  onClose(): void;
}) {
  const { t } = useTranslation();

  async function submit() {
    await call(
      api.PATCH("/folders/{id}", {
        params: { path: { id: folder.id }, header: { "If-Match": folder.revision } },
        body: { kind: "workspace" },
      }),
    );
    toast.success(t("inventory.converted", { path, kind: t("inventory.folderKind.workspace") }));
  }

  return (
    <FormDialog
      title={t("inventory.convertTitle", { name: folder.spec.name })}
      description={t("inventory.convertDescription")}
      submitLabel={t("inventory.convert")}
      onClose={onClose}
      onSubmit={submit}
    >
      {null}
    </FormDialog>
  );
}

/**
 * 하위의 모든 VM이 신뢰된 호스트를 요구하게 하거나 그 요구를 없앤다(계획 205, 부모 쪽의 `inventory.folder`). 켤 때는 지금
 * 신뢰되지 않은 호스트에서 돌고 있어 옮겨질 VM을 먼저 보인다.
 */
export function TrustFolderDialog({
  inv,
  folder,
  onClose,
}: {
  inv: Inventory;
  folder: Folder;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const on = !folder.spec.trusted_hosts;
  const trust = useNodeTrustList(on).data;
  const vms = useList("vm").data ?? [];
  const doubted = new Map(
    trust?.items.filter((n) => n.verdict !== "trusted").map((n) => [n.id, n.node]),
  );
  const moved = on
    ? vms.filter(
        (v) =>
          v.status.phase === "running" &&
          doubted.has(v.spec.node ?? "") &&
          v.spec.folder &&
          ancestors(inv, v.spec.folder).some((f) => f.id === folder.id),
      )
    : [];
  const name = folder.spec.name;

  async function submit() {
    await call(
      api.PATCH("/folders/{id}", {
        params: { path: { id: folder.id }, header: { "If-Match": folder.revision } },
        body: { trusted_hosts: on },
      }),
    );
    toast.success(t(on ? "inventory.trustOnDone" : "inventory.trustOffDone", { name }));
  }

  return (
    <FormDialog
      title={t(on ? "inventory.trustOnTitle" : "inventory.trustOffTitle", { name })}
      description={t(on ? "inventory.trustOnDescription" : "inventory.trustOffDescription")}
      submitLabel={t(on ? "inventory.trustOn" : "inventory.trustOff")}
      onClose={onClose}
      onSubmit={submit}
    >
      {on && trust?.mode === "off" ? (
        <p role="note" className="text-sm break-keep text-warning-fg">
          {t("inventory.trustModeOff")}
        </p>
      ) : (
        moved.length > 0 && (
          <div className="flex flex-col gap-2">
            <p className="text-sm break-keep">
              {t("inventory.trustMoves", { count: moved.length })}
            </p>
            <ImpactList
              items={moved.map((v) => `${v.name} (${doubted.get(v.spec.node ?? "") ?? ""})`)}
            />
          </div>
        )
      )}
    </FormDialog>
  );
}

/** 폴더를 둘 수 있는 부모: 공간은 루트·공간, 종류 폴더는 루트·같은 종류·공간. 자기와 그 아래는 뺀다. */
export function parentChoices(inv: Inventory, folder: Folder): Folder[] {
  const below = (f: Folder) => ancestors(inv, f.id).some((a) => a.id === folder.id);
  return [...inv.byId.values()]
    .filter(
      (f) =>
        !below(f) &&
        f.id !== folder.spec.parent &&
        (f.spec.kind === "workspace" ||
          (folder.spec.kind !== "workspace" && f.spec.kind === folder.spec.kind)),
    )
    .sort((a, b) => pathOf(inv, a.id).localeCompare(pathOf(inv, b.id)));
}

/** 폴더를 다른 부모 아래로(그 폴더와 새 부모 쪽의 `inventory.move`) */
export function MoveFolderDialog({
  inv,
  folder,
  onClose,
}: {
  inv: Inventory;
  folder: Folder;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const choices = [
    ...(folder.spec.parent && perms.has("inventory.move") ? [CLUSTER] : []),
    ...parentChoices(inv, folder)
      .filter((f) => perms.has("inventory.move", nodeTarget(f.id)))
      .map((f) => f.id),
  ];
  const [dest, setDest] = useState(choices[0] ?? "");
  const label = (id: string) => (id === CLUSTER ? t("inventory.topLevel") : pathOf(inv, id));
  // 상위 폴더의 신뢰된 호스트 요구(계획 205)에서 벗어나는지. CLUSTER는 폴더가 아니므로 요구가 없다.
  const trustLost =
    !folder.spec.trusted_hosts &&
    requiresTrust(inv, folder.spec.parent) &&
    dest !== "" &&
    !requiresTrust(inv, dest);

  async function submit() {
    await call(
      api.PATCH("/folders/{id}", {
        params: { path: { id: folder.id }, header: { "If-Match": folder.revision } },
        body: { parent: dest === CLUSTER ? null : dest },
      }),
    );
    toast.success(
      dest === CLUSTER
        ? t("inventory.folderDetached", { name: folder.spec.name })
        : t("inventory.folderMoved", { name: folder.spec.name, path: label(dest) }),
    );
  }

  return (
    <FormDialog
      title={t("inventory.moveFolderTitle", { name: folder.spec.name })}
      description={t("inventory.moveFolderDescription")}
      submitLabel={t("folders.move")}
      submitDisabled={!dest}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="folder-parent" label={t("inventory.newParent")}>
        {(a11y) => (
          <NativeSelect
            id="folder-parent"
            className="w-full"
            value={dest}
            onChange={(e) => setDest(e.target.value)}
            {...a11y}
          >
            {choices.length === 0 && <NativeSelectOption value="">—</NativeSelectOption>}
            {choices.map((id) => (
              <NativeSelectOption key={id} value={id}>
                {label(id)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {trustLost && (
        <p role="note" className="text-sm break-keep text-warning-fg">
          {t("inventory.folderTrustLost")}
        </p>
      )}
    </FormDialog>
  );
}
