// 흐름 관측 빠른 카드(만들기 개편 CX-7, 설계 §10 줄 30 — Q): 범위(종류 + 찾아 고르는 대상 — 흐름 화면의 범위로 채움)가 칸,
// 기간(7일)·기록(허용·막힘)·메모는 "자동" 칩. Enter 한 번이면 관측을 켠다(`POST /flow-watches` 본문은 옛 대화상자 그대로).
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { QuickCreate } from "@/composer/QuickCreate";
import { type CreateWatch, useCreateWatch } from "@/flows/api";
import {
  scopeOfTarget,
  TargetFields,
  type TargetValues,
  targetOf,
  useTargets,
} from "@/flows/create/target";
import { type Scope, watchScopeOf } from "@/flows/model";
import { MAX_WATCH_DAYS } from "@/flows/scope";

interface Values extends TargetValues {
  days: string;
  allowed: boolean;
  denied: boolean;
  note: string;
}

/** 옛 대화상자의 본문 그대로 */
export function watchBody(
  scope: NonNullable<ReturnType<typeof watchScopeOf>>,
  days: number,
  allowed: boolean,
  denied: boolean,
  note: string,
  now = Date.now(),
): CreateWatch {
  return {
    scope,
    until: Math.floor(now / 1000) + days * 86_400,
    log: { allowed, denied },
    ...(note.trim() !== "" && { note: note.trim() }),
  };
}

export function WatchCard({
  scope,
  open,
  onOpenChange,
}: {
  /** 첫 범위(흐름 화면의 범위·VM) */
  scope: Scope;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const create = useCreateWatch();
  const targets = useTargets();
  const days = (v: Values) => Number(v.days);
  return (
    <QuickCreate<Values>
      title={t("flows.watch.title")}
      openLabel={t("flows.watch.open")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({
        ...targetOf(scope),
        days: "7",
        allowed: true,
        denied: true,
        note: "",
      })}
      fields={(v, set) => <TargetFields id="watch" v={v} set={set} targets={targets} />}
      chips={(v, set) => [
        {
          id: "days",
          label: t("flows.watch.days"),
          value: t("flows.quick.daysValue", { count: days(v) || 0 }),
          why: v.days === "7" ? t("flows.quick.daysWhy") : undefined,
          field: (
            <Field id="watch-days" label={t("flows.watch.days")} help={t("flows.watch.daysHelp")}>
              {(a11y) => (
                <Input
                  id="watch-days"
                  inputMode="numeric"
                  value={v.days}
                  onChange={(e) => set({ days: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
        {
          id: "log",
          label: t("flows.watch.log"),
          value: t(
            v.allowed && v.denied
              ? "flows.quick.logBoth"
              : v.allowed
                ? "flows.quick.logAllowed"
                : v.denied
                  ? "flows.quick.logDenied"
                  : "flows.quick.logNone",
          ),
          why: v.allowed && v.denied ? t("flows.quick.logWhy") : undefined,
          field: (
            <fieldset className="flex flex-col gap-2">
              <legend className="mb-1 text-sm font-medium">{t("flows.watch.log")}</legend>
              <div className="flex items-center gap-2">
                <Checkbox
                  id="watch-allowed"
                  checked={v.allowed}
                  onCheckedChange={(on) => set({ allowed: on === true })}
                />
                <Label htmlFor="watch-allowed">{t("flows.watch.allowed")}</Label>
              </div>
              <div className="flex items-center gap-2">
                <Checkbox
                  id="watch-denied"
                  checked={v.denied}
                  onCheckedChange={(on) => set({ denied: on === true })}
                />
                <Label htmlFor="watch-denied">{t("flows.watch.denied")}</Label>
              </div>
            </fieldset>
          ),
        },
        {
          id: "note",
          label: t("flows.watch.note"),
          value: v.note.trim() || "—",
          field: (
            <Field id="watch-note" label={t("flows.watch.note")}>
              {(a11y) => (
                <Input
                  id="watch-note"
                  value={v.note}
                  maxLength={256}
                  onChange={(e) => set({ note: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const n = days(v);
        const target = scopeOfTarget(v, targets);
        return target.id === ""
          ? t("flows.watch.errors.scope")
          : !Number.isInteger(n) || n < 1 || n > MAX_WATCH_DAYS
            ? t("flows.watch.errors.days")
            : !v.allowed && !v.denied
              ? t("flows.watch.errors.log")
              : null;
      }}
      onCreate={async (v) => {
        const n = days(v);
        const target = watchScopeOf(scopeOfTarget(v, targets))!;
        await create(watchBody(target, n, v.allowed, v.denied, v.note));
        const said = t("flows.watch.created", { count: n, days: n });
        toast.success(said);
        return said;
      }}
    />
  );
}
