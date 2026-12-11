// 폴더 자체의 동작(계획 83 §4.2·§4.3 ⋯ 메뉴): 공간으로 바꾸기·되돌리기, 다른 부모로 옮기기.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { Folder, FolderKind } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ancestors, CLUSTER, type Inventory, nodeTarget, pathOf } from "@/inventory/model";

/**
 * 종류 바꾸기: 종류 폴더 → 공간(부모가 루트나 공간일 때 — 담긴 것·grant·할당량 그대로), 공간 → 종류 폴더(담긴 것이 그
 * 종류뿐일 때 — 아니면 서버가 409 `folder_not_empty`로 막는다).
 */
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
  const toWorkspace = folder.spec.kind !== "workspace";
  const [kind, setKind] = useState<FolderKind>(toWorkspace ? "workspace" : "vm");

  async function submit() {
    await call(
      api.PATCH("/folders/{id}", {
        params: { path: { id: folder.id }, header: { "If-Match": folder.revision } },
        body: { kind },
      }),
    );
    toast.success(t("inventory.converted", { path, kind: t(`inventory.folderKind.${kind}`) }));
  }

  return (
    <FormDialog
      title={
        toWorkspace
          ? t("inventory.convertTitle", { name: folder.spec.name })
          : t("inventory.revertTitle", { name: folder.spec.name })
      }
      description={
        toWorkspace ? t("inventory.convertDescription") : t("inventory.revertDescription")
      }
      submitLabel={toWorkspace ? t("inventory.convert") : t("inventory.revert")}
      onClose={onClose}
      onSubmit={submit}
    >
      {!toWorkspace && (
        <Field id="revert-kind" label={t("folders.kind")} help={t("inventory.revertHelp")}>
          {(a11y) => (
            <NativeSelect
              id="revert-kind"
              className="w-full"
              value={kind}
              onChange={(e) => setKind(e.target.value as FolderKind)}
              {...a11y}
            >
              {(["vm", "network", "storage", "host"] as const).map((k) => (
                <NativeSelectOption key={k} value={k}>
                  {t(`inventory.folderKind.${k}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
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

  async function submit() {
    await call(
      api.PATCH("/folders/{id}", {
        params: { path: { id: folder.id }, header: { "If-Match": folder.revision } },
        body: { parent: dest === CLUSTER ? null : dest },
      }),
    );
    toast.success(t("inventory.folderMoved", { name: folder.spec.name, path: label(dest) }));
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
    </FormDialog>
  );
}
