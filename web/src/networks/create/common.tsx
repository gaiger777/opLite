// 네트워크 만들기 흐름(CX-4 — 네트워크·라우터·부하 분산기·유동 IP·보안 그룹)이 함께 쓰는 조각: 작은 폼 창(값을 창 안에 들고
// 있다가 Enter·"적용"으로 넣음), 폴더 고르기, 폼 오류 → 패널 문제, 목록 읽기 끝남. 문구는 늦은 묶음 `netCreate.*`(`strings.ts`).
import type { UseQueryResult } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { PanelSpec, PickerProps } from "@/composer/types";
import type { useNewFolder } from "@/folders/FolderSelect";

export type FolderOptions = ReturnType<typeof useNewFolder>["options"];

/** 목록을 다 읽었거나 읽지 않기로 했음(권한 없음 — 서버에 맡긴다) */
export function settled(q: Pick<UseQueryResult, "data" | "isError" | "fetchStatus">): boolean {
  return q.data !== undefined || q.isError || q.fetchStatus === "idle";
}

/** 폼 오류(칸 열쇠 → 번역 키)를 패널 문제로: `place`가 칸 열쇠의 패널과 입력 칸 id를 준다. */
export function problemsOf(
  errors: Record<string, string>,
  place: (key: string) => { at: string; field?: string },
): Problem[] {
  return Object.entries(errors).map(([key, msg]) => ({
    ...place(key),
    key: msg,
    level: "error" as const,
    source: "browser" as const,
  }));
}

/**
 * 작은 폼 창(설계 §4.3 꼴 3): 값 `V`의 일부를 창 안에서 고치고 Enter·"적용"으로 넣는다(Esc로 닫으면 버림). `errors`는 창
 * 안의 값으로 바로 셈한 칸 오류(칸 열쇠 → 번역 키)다.
 */
export function DraftForm<V>({
  p,
  children,
}: {
  p: Pick<PickerProps<V, unknown>, "v" | "choose">;
  children(draft: V, set: (patch: Partial<V>) => void): ReactNode;
}) {
  const [draft, setDraft] = useState<V>(p.v);
  return (
    <PickerForm onApply={() => p.choose(draft)}>
      {children(draft, (patch) => setDraft((d) => ({ ...d, ...patch })))}
    </PickerForm>
  );
}

/** 폴더 패널(폴더가 있을 때만 보임): 루트(권한이 있으면)와 권한이 있는 폴더 */
export function folderPanel<V extends { folder: string }, W extends { folders: FolderOptions }>(
  t: (key: string) => string,
  at: PanelSpec<V, W>["at"],
): PanelSpec<V, W> {
  return {
    id: "folder",
    title: t("folders.folder"),
    at,
    visible: (_v, ctx) => ctx.world.folders.any,
    summary: (v, ctx) =>
      v.folder === ""
        ? t("folders.root")
        : (ctx.world.folders.inside.find((f) => f.id === v.folder)?.path ?? v.folder),
    picker: (p) => <FolderChoices {...p} />,
  };
}

function FolderChoices<V extends { folder: string }, W extends { folders: FolderOptions }>({
  v,
  ctx,
  choose,
}: PickerProps<V, W>) {
  const { t } = useTranslation();
  const { root, inside } = ctx.world.folders;
  return (
    <ChoiceList
      label={t("folders.folder")}
      choices={[
        ...(root
          ? [
              {
                id: "",
                label: t("folders.root"),
                current: v.folder === "",
                onChoose: () => choose({ ...v, folder: "" }),
              },
            ]
          : []),
        ...inside.map((f) => ({
          id: f.id,
          label: f.path,
          current: v.folder === f.id,
          onChoose: () => choose({ ...v, folder: f.id }),
        })),
      ]}
    />
  );
}
