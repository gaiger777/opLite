// 그룹 만들기 빠른 카드(만들기 개편 CX-5, 설계 §10 줄 16): 이름·설명·구성원(찾기 되는 여럿 고르기), Enter 한 번. 디렉터리 그룹
// 연결은 "자세히…"가 같은 값을 들고 그룹 대화상자로 넘긴다. 요청은 대화상자와 같은 `groupSpec`(바이트 같음).
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { MultiPick } from "@/composer/Choices";
import { takeDraft } from "@/composer/draft";
import { QuickCreate } from "@/composer/QuickCreate";
import { ComposerStyle } from "@/composer/style";
import { checkGroup, emptyGroup, type GroupValues, groupSpec } from "@/permissions/groupForm";

type User = components["schemas"]["UserView"];

export function QuickGroup({
  open,
  onOpenChange,
  users,
  draft,
  onMore,
  onDone,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  users: readonly User[];
  /** 넘겨받은 초안 id(사용자 만들기의 "그룹에 넣기" — 구성원) */
  draft?: string;
  onMore(v: GroupValues): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  // 초안은 한 번 받아 간다 — "하나 더"는 빈 값에서
  const [first] = useState(() => (draft ? takeDraft<Partial<GroupValues>>("group", draft) : null));
  const made = useRef(false);
  // 만든 뒤 찾기 칸도 비우게(여럿 고르기를 새로 그림)
  const [round, setRound] = useState(0);
  return (
    <QuickCreate<GroupValues>
      title={t("create.group.title")}
      openLabel={t("groupEditor.createTitle")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => (made.current ? emptyGroup() : { ...emptyGroup(), ...first })}
      fields={(v, set) => (
        <>
          <Field id="group-name" label={t("common.name")}>
            <Input
              id="group-name"
              autoComplete="off"
              value={v.name}
              onChange={(e) => set({ name: e.target.value })}
            />
          </Field>
          <Field id="group-description" label={t("roleEditor.description")}>
            <Input
              id="group-description"
              autoComplete="off"
              value={v.description}
              onChange={(e) => set({ description: e.target.value })}
            />
          </Field>
          <fieldset className="flex basis-full! flex-col gap-1.5">
            <ComposerStyle />
            <legend className="mb-1.5 text-sm font-medium">{t("groupEditor.members")}</legend>
            <MultiPick
              key={round}
              label={t("groupEditor.members")}
              items={users.map((u) => ({ id: u.id, label: u.name, detail: u.realm ?? undefined }))}
              value={v.members}
              focus={false}
              onChange={(members) => set({ members })}
            />
          </fieldset>
        </>
      )}
      problem={(v) => {
        const found = checkGroup(v, { creating: true, deleted: () => false });
        const key = found.name ?? found.external;
        return key ? t(key) : null;
      }}
      onMore={onMore}
      onCreate={async (v) => {
        await call(api.POST("/groups", { body: { name: v.name, spec: groupSpec(v) } }));
        made.current = true;
        setRound((n) => n + 1);
        const said = t("groupEditor.saved", { name: v.name });
        toast.success(said);
        await onDone();
        return said;
      }}
    />
  );
}
