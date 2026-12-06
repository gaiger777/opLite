// 새 보안 그룹 제안 빠른 카드(만들기 개편 CX-7, 설계 §10 줄 31 — Q): 옛 두 단계(범위·기간 → 묶기·선택)를 한 카드로. 칸은 범위
// (종류 + 찾아 고르는 대상)와 지난 날 수, 묶기(자동)·나가기 규칙·막힌 흐름·이름(서버가 지음)은 칩. 만들면 셈 Task가 돌고, 이름을
// 주었으면 그 상세로 간다(`POST /flow-suggestions` 본문은 옛 대화상자 그대로).
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { type CreateSuggestion, useSuggestionWrites } from "@/flows/api";
import {
  scopeOfTarget,
  TargetFields,
  type TargetValues,
  targetOf,
  useTargets,
} from "@/flows/create/target";
import {
  DAY_MS,
  type FlowWatchScope,
  PREFERRED_LABELS,
  type Scope,
  watchScopeOf,
} from "@/flows/model";
import { validName } from "@/vms/form";

/** 제안 기간 상한(서버 — 흐름 보관 90일 안에서 30일) */
const MAX_DAYS = 30;
const GROUP_BYS = [
  "auto",
  "folder",
  "behavior",
  "none",
  ...PREFERRED_LABELS.map((k) => `label:${k}`),
];

interface Values extends TargetValues {
  days: string;
  groupBy: string;
  egress: boolean;
  includeDenied: boolean;
  name: string;
}

/** 옛 대화상자의 본문 그대로 */
export function suggestionBody(
  scope: FlowWatchScope,
  days: number,
  v: Pick<Values, "groupBy" | "egress" | "includeDenied" | "name">,
  now = Date.now(),
): CreateSuggestion {
  const to = Math.floor(now / 1000);
  return {
    scope,
    window: { from: to - Math.round((days * DAY_MS) / 1000), to },
    group_by: v.groupBy,
    ...(v.egress && { egress: v.egress }),
    ...(v.includeDenied && { include_denied: v.includeDenied }),
    ...(v.name !== "" && { name: v.name }),
  };
}

export function SuggestionCard({
  scope = { kind: "folder", id: "" },
  open,
  onOpenChange,
}: {
  scope?: Scope;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const writes = useSuggestionWrites();
  const targets = useTargets();
  const byName = (g: string) =>
    g.startsWith("label:")
      ? t("flows.graph.byLabel", { key: g.slice("label:".length) })
      : t(`flows.create.by.${g}`);
  const check = (
    id: string,
    label: string,
    help: string,
    on: boolean,
    set: (on: boolean) => void,
  ) => (
    <div className="flex items-start gap-2">
      <Checkbox id={id} checked={on} onCheckedChange={(x) => set(x === true)} className="mt-0.5" />
      <Label htmlFor={id} className="flex-col items-start gap-0.5">
        {label}
        <span className="text-xs font-normal text-muted-foreground">{help}</span>
      </Label>
    </div>
  );
  return (
    <QuickCreate<Values>
      title={t("flows.create.title")}
      openLabel={t("flows.create.open")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({
        ...targetOf(scope),
        days: "7",
        groupBy: "auto",
        egress: false,
        includeDenied: false,
        name: "",
      })}
      fields={(v, set) => (
        <>
          <TargetFields id="suggest" v={v} set={set} targets={targets} />
          <Field id="suggest-days" label={t("flows.create.days")} help={t("flows.create.daysHelp")}>
            {(a11y) => (
              <Input
                id="suggest-days"
                inputMode="numeric"
                value={v.days}
                onChange={(e) => set({ days: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </>
      )}
      chips={(v, set) => [
        {
          id: "group",
          label: t("flows.create.groupBy"),
          value: byName(v.groupBy),
          why: v.groupBy === "auto" ? t("flows.create.groupByHelp") : undefined,
          field: (
            <Field id="suggest-group-by" label={t("flows.create.groupBy")}>
              {(a11y) => (
                <NativeSelect
                  id="suggest-group-by"
                  className="w-full"
                  value={v.groupBy}
                  onChange={(e) => set({ groupBy: e.target.value })}
                  {...a11y}
                >
                  {GROUP_BYS.map((g) => (
                    <NativeSelectOption key={g} value={g}>
                      {byName(g)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ),
        },
        {
          id: "options",
          label: t("flows.quick.options"),
          value:
            [
              v.egress && t("flows.create.egress"),
              v.includeDenied && t("flows.create.includeDenied"),
            ]
              .filter(Boolean)
              .join(" · ") || t("flows.quick.inboundOnly"),
          field: (
            <div className="flex flex-col gap-2">
              {check(
                "suggest-egress",
                t("flows.create.egress"),
                t("flows.create.egressHelp"),
                v.egress,
                (egress) => set({ egress }),
              )}
              {check(
                "suggest-denied",
                t("flows.create.includeDenied"),
                t("flows.create.includeDeniedHelp"),
                v.includeDenied,
                (includeDenied) => set({ includeDenied }),
              )}
            </div>
          ),
        },
        {
          id: "name",
          label: t("common.name"),
          value: v.name || t("flows.quick.nameAuto"),
          field: (
            <Field id="suggest-name" label={t("flows.create.name")}>
              {(a11y) => (
                <Input
                  id="suggest-name"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const n = Number(v.days);
        return scopeOfTarget(v, targets).id === ""
          ? t("flows.watch.errors.scope")
          : !Number.isInteger(n) || n < 1 || n > MAX_DAYS
            ? t("flows.create.errors.days")
            : v.name !== "" && !validName(v.name)
              ? t("forms.name")
              : null;
      }}
      onCreate={async (v) => {
        const target = watchScopeOf(scopeOfTarget(v, targets))!;
        await writes.create(suggestionBody(target, Number(v.days), v));
        toast.success(t("flows.create.started"));
        if (v.name !== "") {
          void navigate(`/flow-suggestions/${encodeURIComponent(v.name)}`);
        }
        return t("flows.create.started");
      }}
    />
  );
}
