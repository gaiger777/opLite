// 관측·제안 빠른 카드의 범위 두 칸(만들기 개편 CX-7): 종류(VM·폴더·네트워크·보안 그룹)와 대상. 대상은 치면 그 종류의 목록에서
// 찾아 주는 칸(`datalist`)이다 — 이름(폴더는 경로)으로 고르고, 보낼 때 id로 바꾼다.
import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type Scope, SCOPE_KINDS, type ScopeKind } from "@/flows/model";
import { useScopeTargets } from "@/flows/scope";

type Options = { value: string; label: string }[];
export type Targets = Record<ScopeKind, Options>;

/** 범위 칸의 값: 종류, 처음 대상 id, 친 글(null이면 처음 대상의 이름) */
export interface TargetValues {
  kind: ScopeKind;
  id: string;
  text: string | null;
}

export function useTargets(): Targets {
  return {
    vm: useScopeTargets("vm"),
    folder: useScopeTargets("folder"),
    network: useScopeTargets("network"),
    security_group: useScopeTargets("security_group"),
  };
}

/** 화면의 범위로 첫 값(모두면 폴더 — 옛 대화상자와 같음) */
export function targetOf(scope: Scope): TargetValues {
  return scope.kind === "all"
    ? { kind: "folder", id: "", text: null }
    : { kind: scope.kind, id: scope.id, text: null };
}

/** 친 글 → 범위(맞는 대상이 없으면 id가 빈 범위) */
export function scopeOfTarget(v: TargetValues, targets: Targets): { kind: ScopeKind; id: string } {
  if (v.text === null) {
    return { kind: v.kind, id: v.id };
  }
  const text = v.text.trim();
  const hit = targets[v.kind].find((o) => o.label === text || o.value === text);
  return { kind: v.kind, id: hit?.value ?? "" };
}

export function TargetFields({
  id,
  v,
  set,
  targets,
}: {
  id: string;
  v: TargetValues;
  set(patch: Partial<TargetValues>): void;
  targets: Targets;
}) {
  const { t } = useTranslation();
  const options = targets[v.kind];
  const text = v.text ?? options.find((o) => o.value === v.id)?.label ?? "";
  return (
    <>
      <Field id={`${id}-kind`} label={t("flows.scope.kind")}>
        {(a11y) => (
          <NativeSelect
            id={`${id}-kind`}
            className="w-full"
            value={v.kind}
            onChange={(e) => set({ kind: e.target.value as ScopeKind, id: "", text: "" })}
            {...a11y}
          >
            {SCOPE_KINDS.map((k) => (
              <NativeSelectOption key={k} value={k}>
                {t(`flows.scope.${k}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id={`${id}-target`}
        label={t(`flows.scope.${v.kind}`)}
        help={t("flows.quick.targetHelp", { count: options.length })}
      >
        {(a11y) => (
          <>
            <Input
              id={`${id}-target`}
              list={`${id}-targets`}
              autoComplete="off"
              spellCheck={false}
              placeholder={t("flows.scope.pick")}
              value={text}
              onChange={(e) => set({ text: e.target.value })}
              {...a11y}
            />
            <datalist id={`${id}-targets`}>
              {options.map((o) => (
                <option key={o.value} value={o.label} />
              ))}
            </datalist>
          </>
        )}
      </Field>
    </>
  );
}
