import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList } from "@/api/live";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useCreateWatch } from "@/flows/api";
import { type Scope, SCOPE_KINDS, type ScopeKind, watchScopeOf } from "@/flows/model";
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

/**
 * 관측 만들기(`POST /flow-watches`): 범위(흐름 화면의 범위로 채움)·기간(기본 7일, 30일까지)·무엇을 기록하나(허용·막힘)·메모.
 * 관측은 그 범위의 NIC에 새 연결 기록을 켠다 — 범위·기간을 정해 켜고 끝나면 저절로 꺼진다(설계 §5).
 */
export function WatchDialog({ initial, onClose }: { initial: Scope; onClose(): void }) {
  const { t } = useTranslation();
  const create = useCreateWatch();
  const [scope, setScope] = useState<Scope>(
    initial.kind === "all" ? { kind: "folder", id: "" } : initial,
  );
  const [days, setDays] = useState("7");
  const [allowed, setAllowed] = useState(true);
  const [denied, setDenied] = useState(true);
  const [note, setNote] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found: Record<string, string> = {};
    const n = Number(days);
    const target = watchScopeOf(scope);
    if (!target || (scope.kind !== "all" && scope.id === "")) {
      found.scope = "flows.watch.errors.scope";
    }
    if (!Number.isInteger(n) || n < 1 || n > MAX_WATCH_DAYS) {
      found.days = "flows.watch.errors.days";
    }
    if (!allowed && !denied) {
      found.log = "flows.watch.errors.log";
    }
    setErrors(found);
    if (Object.keys(found).length > 0 || !target) {
      return false;
    }
    const until = Math.floor(Date.now() / 1000) + n * 86_400;
    await create({
      scope: target,
      until,
      log: { allowed, denied },
      ...(note.trim() !== "" && { note: note.trim() }),
    });
    toast.success(t("flows.watch.created", { count: n, days: n }));
  }

  return (
    <CreateSheet
      title={t("flows.watch.title")}
      description={t("flows.watch.description")}
      submitLabel={t("flows.watch.submit")}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="watch-scope" label={t("flows.watch.scope")} error={errors.scope}>
        <ScopePicker id="watch-scope" scope={scope} onChange={setScope} allowAll={false} />
      </Field>
      <Field
        id="watch-days"
        label={t("flows.watch.days")}
        error={errors.days}
        help={t("flows.watch.daysHelp")}
      >
        {(a11y) => (
          <Input
            id="watch-days"
            type="number"
            min={1}
            max={MAX_WATCH_DAYS}
            className="w-28"
            value={days}
            onChange={(e) => setDays(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("flows.watch.log")}</legend>
        <div className="flex items-center gap-2">
          <Checkbox
            id="watch-allowed"
            checked={allowed}
            onCheckedChange={(v) => setAllowed(v === true)}
          />
          <Label htmlFor="watch-allowed">{t("flows.watch.allowed")}</Label>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id="watch-denied"
            checked={denied}
            onCheckedChange={(v) => setDenied(v === true)}
          />
          <Label htmlFor="watch-denied">{t("flows.watch.denied")}</Label>
        </div>
        {errors.log && <p className="text-xs text-destructive">{t(errors.log)}</p>}
      </fieldset>
      <Field id="watch-note" label={t("flows.watch.note")}>
        {(a11y) => (
          <Input
            id="watch-note"
            value={note}
            maxLength={256}
            onChange={(e) => setNote(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </CreateSheet>
  );
}
