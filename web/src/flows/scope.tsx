// 흐름 범위 고르기(계획 89-8): 흐름 표의 범위 두 칸과 관측·제안 빠른 카드가 함께 쓰는 대상 목록(만들기 개편 CX-7에서
// `WatchDialog.tsx`에서 옮김).
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type Scope, SCOPE_KINDS, type ScopeKind } from "@/flows/model";
import { useFolderPaths } from "@/folders/useFolderPaths";

/** 관측 기간 상한(서버 — 지금부터 30일) */
export const MAX_WATCH_DAYS = 30;

/** 범위 고르기의 대상 목록(VM·VM 폴더·네트워크·보안 그룹 — 이미 받은 목록) */
export function useScopeTargets(kind: ScopeKind): { value: string; label: string }[] {
  const vms = useList("vm");
  const folders = useList("folder");
  const networks = useList("network");
  const groups = useList("security-group");
  const folderPath = useFolderPaths();
  const by = (a: { label: string }, b: { label: string }) => a.label.localeCompare(b.label);
  switch (kind) {
    case "vm":
      return (vms.data ?? [])
        .filter((v) => !v.spec.template)
        .map((v) => ({ value: v.id, label: v.name }))
        .sort(by);
    case "folder":
      return (folders.data ?? [])
        .filter((f) => f.spec.kind === "vm" || f.spec.kind === "workspace")
        .map((f) => ({ value: f.id, label: folderPath(f.id) }))
        .sort(by);
    case "network":
      return (networks.data ?? []).map((n) => ({ value: n.id, label: n.name })).sort(by);
    case "security_group":
      return (groups.data ?? []).map((g) => ({ value: g.id, label: g.name })).sort(by);
  }
}

/** 범위 고르기 두 칸(종류·대상). `allowAll`이면 종류에 "모두"가 있다(흐름 표) */
export function ScopePicker({
  id,
  scope,
  onChange,
  allowAll,
}: {
  id: string;
  scope: Scope;
  onChange(scope: Scope): void;
  allowAll: boolean;
}) {
  const { t } = useTranslation();
  const kind: ScopeKind = scope.kind === "all" ? "vm" : scope.kind;
  const targets = useScopeTargets(kind);
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <NativeSelect
        id={`${id}-kind`}
        aria-label={t("flows.scope.kind")}
        value={scope.kind}
        onChange={(e) => {
          const next = e.target.value as Scope["kind"];
          onChange(next === "all" ? { kind: "all" } : { kind: next, id: "" });
        }}
      >
        {allowAll && <NativeSelectOption value="all">{t("flows.scope.all")}</NativeSelectOption>}
        {SCOPE_KINDS.map((k) => (
          <NativeSelectOption key={k} value={k}>
            {t(`flows.scope.${k}`)}
          </NativeSelectOption>
        ))}
      </NativeSelect>
      {scope.kind !== "all" && (
        <NativeSelect
          id={`${id}-target`}
          aria-label={t(`flows.scope.${scope.kind}`)}
          className="max-w-56"
          value={scope.id}
          onChange={(e) => onChange({ kind: scope.kind as ScopeKind, id: e.target.value })}
        >
          <NativeSelectOption value="">{t("flows.scope.pick")}</NativeSelectOption>
          {targets.map((o) => (
            <NativeSelectOption key={o.value} value={o.value}>
              {o.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </div>
  );
}
