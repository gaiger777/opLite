// API 토큰 만들기 빠른 카드(만들기 개편 CX-5, 설계 §10 줄 15): 이름 한 칸(겹치지 않는 이름을 미리 채움), Enter 한 번. 요청은 지금
// 대화상자 그대로(`POST /tokens {name}`), 만든 비밀은 화면의 비밀 대화상자가 그대로 한 번만 보인다(`onCreated`). 카드는 비워져
// 다음 토큰을 기다린다("하나 더").
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";
import { validName } from "@/vms/form";

type CreatedToken = components["schemas"]["CreatedToken"];

export function QuickToken({
  open,
  onOpenChange,
  taken,
  onCreated,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 내 토큰 이름(겹치지 않는 첫 이름을 셈) */
  taken: readonly string[];
  onCreated(token: CreatedToken): void;
}) {
  const { t } = useTranslation();
  // 만든 뒤 바로 다음 이름을 셀 때 목록을 다시 읽기 전이라도 겹치지 않게
  const made = useRef<string[]>([]);
  const latest = useRef(taken);
  useEffect(() => {
    latest.current = taken;
  });
  return (
    <QuickCreate<{ name: string }>
      title={t("create.token.title")}
      openLabel={t("tokens.createTitle")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({ name: uniqueName("token", [...latest.current, ...made.current]) })}
      fields={(v, set) => (
        <Field id="token-name" label={t("common.name")} help={t("create.token.help")}>
          {(a11y) => (
            <Input
              id="token-name"
              autoComplete="off"
              value={v.name}
              onFocus={(e) => e.target.select()}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      problem={(v) => (validName(v.name) ? null : t("forms.name"))}
      onCreate={async (v) => {
        const created = await call(api.POST("/tokens", { body: { name: v.name } }));
        made.current.push(v.name);
        onCreated(created);
        return t("create.token.created", { name: v.name });
      }}
    />
  );
}
