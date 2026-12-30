import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";

type Scope = components["schemas"]["OsPatchScope"];

/** 설치할 범위: 보안 업데이트만(기본)·모든 업데이트. 고른 것의 뜻을 아래에 보인다. */
export function ScopeField({ scope, onChange }: { scope: Scope; onChange(scope: Scope): void }) {
  const { t } = useTranslation();
  return (
    <Field id="patch-scope" label={t("patches.scope.label")} help={t(`patches.scope.${scope}Help`)}>
      {(a11y) => (
        <NativeSelect
          id="patch-scope"
          value={scope}
          onChange={(e) => onChange(e.target.value as Scope)}
          {...a11y}
        >
          <NativeSelectOption value="security">{t("patches.scope.security")}</NativeSelectOption>
          <NativeSelectOption value="all">{t("patches.scope.all")}</NativeSelectOption>
        </NativeSelect>
      )}
    </Field>
  );
}
