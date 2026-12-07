// 폴더 만들기 빠른 카드(만들기 개편 CX-5, 설계 §10 줄 19): 이름 한 칸, 부모는 지금 보던 자리("자동" 칩), 종류가 여럿이면 종류 칩.
// Enter 한 번, 만든 뒤 카드는 비워져 다음 형제 폴더를 기다린다("하나 더" — 토스트의 "열기"로 들어간다). 요청은 지금 대화상자 그대로
// (`POST /folders {name, kind, parent?}`).
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { Folder, FolderKind } from "@/api/types";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { validFolderName } from "@/folders/FolderDialogs";

interface FolderValues {
  name: string;
  kind: FolderKind;
  /** 사람이 종류를 골랐는지(아니면 "자동" 칩) */
  kindSet: boolean;
}

/** 지금 대화상자의 요청 본문 그대로 */
export const folderRequest = (v: FolderValues, parent: string | null) => ({
  name: v.name,
  kind: v.kind,
  ...(parent && { parent }),
});

export function QuickFolder({
  title,
  kind,
  kinds,
  parent,
  parentPath,
  onClose,
  onCreated,
  onOpenFolder,
}: {
  title: string;
  kind: FolderKind;
  /** 둘 이상이면 종류를 고른다(공간 아래에는 공간이나 종류 폴더 — 계획 83) */
  kinds?: readonly FolderKind[];
  /** 부모(지금 보던 폴더). 없으면 그 트리의 루트 바로 아래 */
  parent: string | null;
  parentPath: string;
  onClose(): void;
  onCreated?(folder: Folder): void;
  /** 토스트의 "열기" */
  onOpenFolder(folder: Folder): void;
}) {
  const { t } = useTranslation();
  return (
    <QuickCreate<FolderValues>
      title={title}
      openLabel={title}
      open
      onOpenChange={(o) => !o && onClose()}
      className="border-0 shadow-none"
      initial={() => ({ name: "", kind, kindSet: false })}
      fields={(v, set) => (
        <Field id="folder-name" label={t("common.name")}>
          <Input
            id="folder-name"
            autoComplete="off"
            value={v.name}
            onChange={(e) => set({ name: e.target.value })}
          />
        </Field>
      )}
      chips={(v, set) => [
        {
          id: "parent",
          label: t("create.folder.parent"),
          value: parentPath,
          why: t("create.folder.here"),
          field: <p className="text-xs text-muted-foreground">{t("create.folder.parentHelp")}</p>,
        },
        ...(kinds && kinds.length > 1
          ? [
              {
                id: "kind",
                label: t("folders.kind"),
                value: t(`folders.kindName.${v.kind}`),
                why: v.kindSet ? undefined : t("create.folder.kindWhy"),
                field: (
                  <Field
                    id="folder-kind"
                    label={t("folders.kind")}
                    help={t("create.folder.kindHelp")}
                  >
                    {(a11y) => (
                      <NativeSelect
                        id="folder-kind"
                        className="w-full"
                        value={v.kind}
                        onChange={(e) => set({ kind: e.target.value as FolderKind, kindSet: true })}
                        {...a11y}
                      >
                        {kinds.map((k) => (
                          <NativeSelectOption key={k} value={k}>
                            {t(`folders.kindName.${k}`)}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    )}
                  </Field>
                ),
              },
            ]
          : []),
      ]}
      problem={(v) => (validFolderName(v.name) ? null : t("folders.badName"))}
      onCreate={async (v) => {
        const folder = await call(api.POST("/folders", { body: folderRequest(v, parent) }));
        const said = t("create.folder.created", {
          path: `${parentPath.replace(/\/$/, "")}/${v.name}`,
        });
        toast.success(said, {
          action: { label: t("create.folder.open"), onClick: () => onOpenFolder(folder) },
        });
        onCreated?.(folder);
        return said;
      }}
    />
  );
}
