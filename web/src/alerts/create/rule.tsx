// 경보 규칙 작성기 서랍(만들기 개편 CX-7, 설계 §10 줄 27·§11): 만들기와 고치기가 같은 작성기다(넓은 서랍 `full`). 패널은 이름 ·
// 조건(묶음별 종류 목록 → 종류의 작은 폼, 또는 규칙 나무 — 지금 `RuleBuilder`를 그대로 넣음) · 대상(노드·VM·복구 계획 여럿 고르기) ·
// 심각도·지속 · 알림(대상 여럿 고르기 — 없으면 창 안 빠른 카드로 웹훅 대상 만들기). rail은 간단 모드에서도 서버 "지금 평가"
// (`-preview`)로 "지금이면 몇이 울림"을 보인다(규칙 나무는 조건 창 안의 "지금 평가"). 값 꼴·검사·요청은 지금 것 그대로(`RuleForm`·`checkRuleForm`·`ruleSpecOf` — 바이트 같음),
// 프리셋은 `rules/templates.ts` 여덟 개.
import { Plus } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import {
  type AlertCondition,
  type AlertRule,
  type AlertRuleSpec,
  useNotificationTargets,
} from "@/alerts/alerts";
import { conditionText } from "@/alerts/AlertRulesTab";
import { AlertRulePreview } from "@/alerts/create/RulePreview";
import { QuickTarget } from "@/alerts/create/target";
import {
  applyRoot,
  initialState,
  LEADER_EVENTS,
  previewSpecOf,
  type RulePrefill,
  type RuleValue,
  ruleValueOf,
  specOf,
  startBuilder,
  startHw,
} from "@/alerts/RuleForm";
import {
  checkRuleForm,
  conditionOf,
  CONDITION_KINDS,
  DEFAULT_REPEAT_SECS,
  filtersOf,
  HA_ALERT_LEVELS,
  integer,
  isBackupStore,
  isCapacity,
  isDr,
  isEvent,
  isSdn,
  LINK_ROLES,
  NODE_METRICS,
  OVERCOMMIT_RESOURCES,
  type RuleForm,
  RUNWAY_RESOURCES,
  splitNames,
  SUGGESTED_SEVERITY,
  VM_METRICS,
} from "@/alerts/rules";
import { SEVERITIES } from "@/alerts/severity";
import { type ApiClient, ApiError, call, toApiError, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type Choice, ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { usePlans } from "@/dr/api";
import { FLOW_OBSERVE, useClusterFeature } from "@/flows/feature";
import { useFlowStrings } from "@/flows/strings";
import { durText, kindName } from "@/rules/describe";
import { ExprError, parseRule, printRule } from "@/rules/expr";
import { RuleBuilder } from "@/rules/RuleTree";
import { TemplateMenu, templateTree, useHardwareReady } from "@/rules/TemplateMenu";
import { TEMPLATES } from "@/rules/templates";
import {
  type GroupKind,
  type Block,
  blocksInMessage,
  builderOf,
  HW_KINDS,
  idsIn,
  isEventKind,
  type Leaf,
  type LeafKind,
  shapeProblems,
  soleLeaf,
  toCondition,
} from "@/rules/tree";

type PreviewResponse = components["schemas"]["AlertPreviewResponse"];

/** 이름을 사람이 고치기 전(조건을 바꾸면 이름도 따라 바뀜) */
export interface RuleValues extends RuleValue {
  nameAuto: boolean;
}

/** 저장이 400으로 돌아온 트리(같은 트리인 동안 그 블록과 조건 패널에 서버 문구) */
interface Failed {
  key: string;
  ids: string[];
  message: string;
}

export interface RuleWorld {
  rule: AlertRule | null;
  taken: string[];
  /** 알림 대상 이름(저장된 규칙이 가리키지만 없는 것은 값에서 더함) */
  targets: string[] | null;
  /** 조건 트리를 모르는 노드(있으면 빌더를 펼 수 없음) */
  oldNodes: string[];
  nodesReady: boolean;
  hwReady: boolean;
  canMakeTarget: boolean;
  failed: Failed | null;
}

type Ctx = CreateCtx<RuleWorld>;
type Picker = PickerProps<RuleValues, RuleWorld>;

const treeReady = (w: RuleWorld) => w.nodesReady && w.oldNodes.length === 0;

/** 검사 오류 키 → 패널·칸 */
const PLACE: Record<string, [panel: string, field: string]> = {
  name: ["name", "rule-name"],
  value: ["condition", "rule-value"],
  percent: ["condition", "rule-percent"],
  ports: ["condition", "rule-ports"],
  runwayDays: ["condition", "rule-runway-days"],
  flowMin: ["condition", "rule-flow-min"],
  flowWithin: ["condition", "rule-flow-within"],
  plans: ["scope", "rule-plans"],
  forSecs: ["timing", "rule-for"],
  repeatSecs: ["timing", "rule-repeat"],
  targets: ["notify", "rule-targets"],
};

/** 이름의 밑(조건에서): `node-cpu`·`vm-mem-percent`·`pool-usage`, 묶음이면 `rule` */
function nameBase(v: RuleValue): string {
  if (v.builder) {
    return "rule";
  }
  const f = v.form;
  return f.kind === "node_metric"
    ? `node-${f.nodeMetric}`
    : f.kind === "vm_metric"
      ? `vm-${f.vmMetric}`
      : f.kind;
}

/** 이름을 사람이 고치기 전이면 조건에서 다시 짓는다 */
function named(v: RuleValues, w: RuleWorld): RuleValues {
  return v.nameAuto ? { ...v, form: { ...v.form, name: uniqueName(nameBase(v), w.taken) } } : v;
}

/** 지금 값의 칸 오류(만들기 전에는 빈 이름을 감춤) */
function errorsOf(v: RuleValues, w: RuleWorld, tried = false): Record<string, string> {
  const errors = checkRuleForm(v.form, w.rule ? null : w.taken);
  if (!tried && v.form.name === "") {
    delete errors.name;
  }
  return errors;
}

/** 조건의 종류 이름 */
function kindLabel(t: TFunction, kind: AlertCondition["kind"]): string {
  return (HW_KINDS as readonly string[]).includes(kind)
    ? kindName(t, kind as LeafKind)
    : t(kind === "flow_denied" ? "flows.alert.kind" : `alerts.kind.${kind}`);
}

/** 종류의 작은 폼 칸이 있는지(없으면 고르면 바로 닫힘) */
function hasFields(kind: AlertCondition["kind"]): boolean {
  return [
    "node_metric",
    "vm_metric",
    "pool_usage",
    "task_failed",
    "node_link_down",
    "ha_capacity_insufficient",
    "flow_denied",
    "overcommit_exceeded",
    "capacity_runway",
  ].includes(kind);
}

/** 조건 한 줄(패널 요약) */
function conditionSummary(t: TFunction, v: RuleValue): string {
  const b = v.builder;
  if (b) {
    if (b.mode === "expr") {
      return b.text.trim();
    }
    try {
      const only = soleLeaf(b.root);
      return only
        ? kindName(t, (only.cond as Leaf).kind)
        : printRule(toCondition(b.root), integer(v.form.forSecs) ?? 0);
    } catch {
      return t("alertCreate.rule.tree");
    }
  }
  const errors = checkRuleForm(v.form, null);
  return ["value", "percent", "ports", "runwayDays", "flowMin", "flowWithin"].some((k) => errors[k])
    ? kindLabel(t, v.form.kind)
    : conditionText(t, conditionOf(v.form));
}

/** 지금 값의 문제(폼 검사·빌더 검사·식·저장이 돌려준 400) */
export function ruleProblems(v: RuleValues, w: RuleWorld): Problem[] {
  const out: Problem[] = Object.entries(checkRuleForm(v.form, w.rule ? null : w.taken)).map(
    ([key, message]) => {
      const [at, field] = PLACE[key] ?? ["condition", undefined];
      return { at, key: message, level: "error", source: "browser", field };
    },
  );
  const b = v.builder;
  if (b?.mode === "expr") {
    try {
      parseRule(b.text);
    } catch (e) {
      if (e instanceof ExprError) {
        out.push({
          at: "condition",
          key: "rules.exprError",
          values: { column: e.column, message: e.message },
          level: "error",
          source: "browser",
          field: "rule-expr",
        });
      } else {
        throw e;
      }
    }
  } else if (b) {
    const alive = idsIn(b.root);
    if (b.bad.some((k) => alive.includes(k.split(".")[0]!)) || shapeProblems(b.root).size > 0) {
      out.push({ at: "condition", key: "rules.fixFirst", level: "error", source: "browser" });
    }
    if (w.failed && w.failed.key === JSON.stringify(b.root)) {
      out.push({
        at: "condition",
        key: "invalid_request",
        message: w.failed.message,
        level: "warn",
        source: "server",
      });
    }
  }
  return out;
}

/** 지금 평가: 429면 `Retry-After`만큼 기다렸다 다시(사용자마다 5초에 한 번) */
async function preview(
  api: ApiClient,
  spec: AlertRuleSpec,
  signal: AbortSignal,
): Promise<PreviewResponse> {
  for (;;) {
    const { data, error, response } = await api.POST("/alert-rules/-preview", {
      body: { spec },
      signal,
    });
    if (response.status === 429) {
      const secs = Number(response.headers.get("Retry-After")) || 5;
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(resolve, secs * 1000);
        signal.addEventListener("abort", () => {
          clearTimeout(timer);
          reject(new DOMException("aborted", "AbortError"));
        });
      });
      continue;
    }
    if (!response.ok || !data) {
      throw toApiError(response.status, error);
    }
    return data;
  }
}

function TextField({
  id,
  label,
  value,
  error,
  help,
  info,
  placeholder,
  readOnly,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  error?: string;
  help?: string;
  info?: string;
  placeholder?: string;
  readOnly?: boolean;
  onChange(value: string): void;
}) {
  return (
    <Field id={id} label={label} error={error} help={help} info={info}>
      {(a11y) => (
        <Input
          id={id}
          autoComplete="off"
          spellCheck={false}
          readOnly={readOnly}
          placeholder={placeholder}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
}

function Select<T extends string>({
  id,
  label,
  value,
  options,
  help,
  info,
  onChange,
}: {
  id: string;
  label: string;
  value: T;
  options: readonly { value: T; label: string }[];
  help?: string;
  info?: string;
  onChange(value: T): void;
}) {
  return (
    <Field id={id} label={label} help={help} info={info}>
      {(a11y) => (
        <NativeSelect
          id={id}
          className="w-full"
          value={value}
          onChange={(e) => onChange(e.target.value as T)}
          {...a11y}
        >
          {options.map((o) => (
            <NativeSelectOption key={o.value} value={o.value}>
              {o.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
}

/** 이름(작은 폼) */
function NamePicker({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.form.name);
  const editing = ctx.world.rule !== null;
  const error = errorsOf({ ...v, form: { ...v.form, name } }, ctx.world, tried).name;
  return (
    <PickerForm
      onApply={() =>
        choose({ ...v, nameAuto: v.nameAuto && name === v.form.name, form: { ...v.form, name } })
      }
    >
      <TextField
        id="rule-name"
        label={t("common.name")}
        value={name}
        error={error}
        help={t("alertCreate.rule.help.name")}
        readOnly={editing}
        onChange={setName}
      />
    </PickerForm>
  );
}

/** 간단 모드의 종류 칸(지표·문턱·포트 …) */
function KindFields({
  f,
  change,
  errors,
  flowStrings,
}: {
  f: RuleForm;
  change(part: Partial<RuleForm>): void;
  errors: Record<string, string>;
  flowStrings: boolean;
}) {
  const { t } = useTranslation();
  const metric = f.kind === "node_metric" || f.kind === "vm_metric";
  return (
    <>
      {metric && (
        <>
          <div className="grid grid-cols-[1fr_auto_1fr] items-end gap-2">
            <Select
              id="rule-metric"
              label={t("alerts.rules.metric")}
              help={t("alertCreate.rule.help.metric")}
              value={f.kind === "node_metric" ? f.nodeMetric : f.vmMetric}
              options={(f.kind === "node_metric" ? NODE_METRICS : VM_METRICS).map((m) => ({
                value: m,
                label: t(`alerts.metric.${m}`),
              }))}
              onChange={(m) =>
                change(
                  f.kind === "node_metric"
                    ? { nodeMetric: m as RuleForm["nodeMetric"] }
                    : { vmMetric: m as RuleForm["vmMetric"] },
                )
              }
            />
            <Select
              id="rule-op"
              label={t("alerts.rules.op")}
              help={t("alertCreate.rule.help.op")}
              value={f.op}
              options={[
                { value: "gt" as const, label: t("alerts.rules.gt") },
                { value: "lt" as const, label: t("alerts.rules.lt") },
              ]}
              onChange={(op) => change({ op })}
            />
            <TextField
              id="rule-value"
              label={t("alertCreate.rule.value")}
              help={t("alertCreate.rule.help.value")}
              value={f.value}
              error={errors.value}
              onChange={(value) => change({ value })}
            />
          </div>
          <p className="-mt-2 text-xs text-muted-foreground">{t("alertCreate.rule.unitHint")}</p>
        </>
      )}
      {f.kind === "pool_usage" && (
        <TextField
          id="rule-percent"
          label={t("alerts.rules.percent")}
          help={t("alertCreate.rule.help.percent")}
          value={f.percent}
          error={errors.percent}
          onChange={(percent) => change({ percent })}
        />
      )}
      {f.kind === "task_failed" && (
        <TextField
          id="rule-ops"
          label={t("alerts.rules.ops")}
          help={t("alertCreate.rule.opsHint")}
          value={f.ops}
          onChange={(ops) => change({ ops })}
        />
      )}
      {f.kind === "node_link_down" && (
        <>
          <Select
            id="rule-role"
            label={t("alerts.rules.role")}
            help={t("alertCreate.rule.help.role")}
            value={f.role}
            options={LINK_ROLES.map((r) => ({ value: r, label: t(`alerts.rules.roles.${r}`) }))}
            onChange={(role) => change({ role })}
          />
          <TextField
            id="rule-ports"
            label={t("alerts.rules.ports")}
            help={t("alertCreate.rule.portsHint")}
            value={f.ports}
            error={errors.ports}
            onChange={(ports) => change({ ports })}
          />
        </>
      )}
      {f.kind === "ha_capacity_insufficient" && (
        <Select
          id="rule-ha-level"
          label={t("alertCreate.rule.haLevel")}
          help={t("alertCreate.rule.haLevelHint")}
          value={f.haLevel}
          options={HA_ALERT_LEVELS.map((l) => ({
            value: l,
            label: t(`alertCreate.rule.haLevels.${l}`),
          }))}
          onChange={(haLevel) => change({ haLevel })}
        />
      )}
      {f.kind === "flow_denied" && flowStrings && (
        <>
          <Select
            id="rule-flow-verdict"
            label={t("flows.alert.verdict")}
            help={t("flows.alert.verdictHint")}
            value={f.flowVerdict}
            options={[
              { value: "deny" as const, label: t("flows.verdict.deny") },
              { value: "would_deny" as const, label: t("flows.verdict.would_deny") },
            ]}
            onChange={(flowVerdict) => change({ flowVerdict })}
          />
          <div className="grid grid-cols-2 gap-2">
            <TextField
              id="rule-flow-min"
              label={t("flows.alert.min")}
              help={t("flows.alert.minHint")}
              value={f.flowMin}
              error={errors.flowMin}
              onChange={(flowMin) => change({ flowMin })}
            />
            <TextField
              id="rule-flow-within"
              label={t("flows.alert.within")}
              help={t("flows.alert.withinHint")}
              value={f.flowWithin}
              error={errors.flowWithin}
              onChange={(flowWithin) => change({ flowWithin })}
            />
          </div>
        </>
      )}
      {f.kind === "overcommit_exceeded" && (
        <Select
          id="rule-oc-resource"
          label={t("alertCreate.rule.ocResource")}
          help={t("alertCreate.rule.ocResourceHint")}
          value={f.ocResource}
          options={OVERCOMMIT_RESOURCES.map((r) => ({
            value: r,
            label: t(`alertCreate.rule.ocResources.${r}`),
          }))}
          onChange={(ocResource) => change({ ocResource })}
        />
      )}
      {f.kind === "capacity_runway" && (
        <>
          <TextField
            id="rule-runway-days"
            label={t("alertCreate.rule.runwayDays")}
            help={t("alertCreate.rule.runwayDaysHint")}
            value={f.runwayDays}
            error={errors.runwayDays}
            onChange={(runwayDays) => change({ runwayDays })}
          />
          <fieldset className="flex flex-col gap-2">
            <legend className="mb-1 text-sm font-medium">
              {t("alertCreate.rule.runwayResources")}
            </legend>
            <p className="text-xs text-muted-foreground">
              {t("alertCreate.rule.runwayResourcesHint")}
            </p>
            {RUNWAY_RESOURCES.map((r) => (
              <div key={r} className="flex items-center gap-2">
                <Checkbox
                  id={`rule-resource-${r}`}
                  checked={f.runwayResources.includes(r)}
                  onCheckedChange={(on) =>
                    change({
                      runwayResources:
                        on === true
                          ? [...f.runwayResources, r]
                          : f.runwayResources.filter((x) => x !== r),
                    })
                  }
                />
                <Label htmlFor={`rule-resource-${r}`}>{t(`alerts.rules.resources.${r}`)}</Label>
              </div>
            ))}
          </fieldset>
        </>
      )}
    </>
  );
}

/**
 * 조건(간단 모드): 묶음별 종류 목록(찾기·↑↓) → 그 종류의 작은 폼(적용·Enter). 칸이 없는 종류는 고르면 닫힌다. 하드웨어 종류는 규칙
 * 나무의 카드 하나로. 아래에 "조건 더하기"(그리고·또는 나무로)와 템플릿.
 */
function ConditionPicker({ v, ctx, set, choose, tried }: Picker) {
  const { t } = useTranslation();
  const w = ctx.world;
  const [f, setF] = useState(v.form);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const change = (part: Partial<RuleForm>) => setF((x) => ({ ...x, ...part }));
  const flow = f.kind === "flow_denied";
  const flowFeature = useClusterFeature(FLOW_OBSERVE);
  const flowStrings = useFlowStrings(flowFeature === "yes" || flow);
  const flowOption = flowStrings && (flowFeature === "yes" || flow);
  const ready = treeReady(w);
  const leaderEvent = LEADER_EVENTS.includes(f.kind);
  const capacity = isCapacity(f.kind);
  const shown = { ...errorsOf({ ...v, form: f }, w, tried), ...errors };
  const commit = (next: RuleValues) => choose(named(next, w));

  const group = (kind: AlertCondition["kind"]) =>
    isSdn(kind)
      ? t("alerts.sdnGroup")
      : isBackupStore(kind)
        ? t("alerts.backupGroup")
        : isDr(kind)
          ? t("alerts.drGroup")
          : isCapacity(kind)
            ? t("alerts.capacityGroup")
            : t("alertCreate.rule.general");
  const pickKind = (kind: AlertCondition["kind"]) => {
    // 권하는 심각도가 있는 조건(dr_source_returned → critical)은 고를 때 그것으로 바꾼다(고칠 수 있다).
    const severity = SUGGESTED_SEVERITY[kind];
    const next = { ...f, kind, ...(severity && { severity }) };
    setErrors({});
    if (hasFields(kind)) {
      setF(next);
    } else {
      commit({ ...v, form: next });
    }
  };
  const main = CONDITION_KINDS.filter(
    (k) =>
      !isSdn(k) &&
      !isBackupStore(k) &&
      !isDr(k) &&
      !isCapacity(k) &&
      (k !== "flow_denied" || flowOption),
  );
  const choices: Choice[] = [
    ...[
      ...main,
      ...CONDITION_KINDS.filter(isSdn),
      ...CONDITION_KINDS.filter(isBackupStore),
      ...CONDITION_KINDS.filter(isDr),
      ...CONDITION_KINDS.filter(isCapacity),
    ].map((kind) => ({
      id: kind,
      label: kindLabel(t, kind),
      group: group(kind),
      current: f.kind === kind,
      onChoose: () => pickKind(kind),
    })),
    // 하드웨어 묶음(계획 82-6) — 모든 노드가 하드웨어 감시를 알아야 한다
    ...HW_KINDS.map((kind) => ({
      id: kind,
      label: kindName(t, kind),
      group: t("rules.hwGroup"),
      reason: w.hwReady ? undefined : t("rules.hwOld"),
      onChoose: () => set(named({ ...v, ...startHw(f, kind) }, w)),
    })),
  ];
  const addHint = !w.nodesReady
    ? null
    : w.oldNodes.length > 0
      ? t("alertCreate.rule.builderOld", { nodes: w.oldNodes.join(", ") })
      : leaderEvent
        ? t("alertCreate.rule.builderEvent")
        : capacity
          ? t("alertCreate.rule.builderCapacity")
          : flow && flowStrings
            ? t("flows.alert.builder")
            : t("alertCreate.rule.addConditionHint");

  function addCondition(kind: GroupKind) {
    const found = checkRuleForm(f, null);
    const wrong = Object.fromEntries(
      Object.entries(found).filter(([k]) => ["value", "percent", "ports", "plans"].includes(k)),
    );
    if (Object.keys(wrong).length > 0) {
      setErrors(wrong);
      return;
    }
    set(named({ ...v, ...startBuilder(f, kind) }, w));
  }

  return (
    <>
      <ChoiceList label={t("alertCreate.rule.condition")} choices={choices} />
      {hasFields(f.kind) && (
        <PickerForm onApply={() => commit({ ...v, form: f })}>
          <KindFields f={f} change={change} errors={shown} flowStrings={flowStrings} />
        </PickerForm>
      )}
      <div className="flex flex-wrap items-center gap-2 border-t pt-3">
        {(["all", "any"] as const).map((kind) => (
          <Button
            key={kind}
            type="button"
            variant="outline"
            size="sm"
            disabled={!ready || leaderEvent || capacity || flow}
            onClick={() => addCondition(kind)}
          >
            <Plus />
            {t(`rules.joinAdd.${kind}`)}
          </Button>
        ))}
        <TemplateMenu
          hwReady={w.hwReady}
          disabled={!ready}
          onPick={(tpl) => {
            const { root, forSecs } = templateTree(tpl);
            set(
              named(
                {
                  ...v,
                  form: { ...f, kind: "all", forSecs: String(forSecs) },
                  builder: builderOf(root),
                },
                w,
              ),
            );
          }}
        />
        {addHint && <span className="text-xs text-muted-foreground">{addHint}</span>}
      </div>
    </>
  );
}

/**
 * 조건(규칙 나무): 지금 `RuleBuilder`를 그대로 — 콜백이 한 손짓에 여럿 불리므로(템플릿: 지속 시간 → 상태 → 나무) 늘 가장 새 값에서
 * 셈한다. 저장이 400을 돌려준 같은 나무면 그 블록에 서버 문구.
 */
function TreePicker({ v, ctx, set }: Picker) {
  const { t } = useTranslation();
  const latest = useRef(v);
  useEffect(() => {
    latest.current = v;
  });
  // 바뀐 것이 없으면 넣지 않는다(빌더는 그릴 때 칸마다 "틀리지 않음"을 알린다 — 되돌리기 기록이 늘지 않게)
  const put = (next: (now: RuleValues) => RuleValues) => {
    const now = latest.current;
    const changed = next(now);
    if (changed === now) {
      return;
    }
    const value = named(changed, ctx.world);
    latest.current = value;
    set(value);
  };
  const b = v.builder!;
  const failed = ctx.world.failed;
  const state =
    failed && !b.server && failed.key === JSON.stringify(b.root)
      ? { ...b, server: { ids: failed.ids, message: failed.message } }
      : b;
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <RuleBuilder
        state={state}
        onState={(part) =>
          put((now) => {
            const cur = now.builder;
            if (!cur || Object.entries(part).every(([k, x]) => cur[k as keyof typeof cur] === x)) {
              return now;
            }
            return { ...now, builder: { ...cur, ...part } };
          })
        }
        onBad={(key, bad) =>
          put((now) => {
            const cur = now.builder;
            if (!cur || cur.bad.includes(key) === bad) {
              return now;
            }
            const rest = cur.bad.filter((k) => k !== key);
            return { ...now, builder: { ...cur, bad: bad ? [...rest, key] : rest } };
          })
        }
        onRoot={(root) => put((now) => ({ ...now, ...applyRoot(now, root) }))}
        ruleForSecs={integer(v.form.forSecs)}
        onRuleForSecs={(secs) =>
          put((now) => ({ ...now, form: { ...now.form, forSecs: String(secs) } }))
        }
        previewSpec={previewSpecOf(v)}
      />
      <p className="text-xs text-muted-foreground">{t("alertCreate.rule.treeHint")}</p>
    </div>
  );
}

/** 이름 목록 칸(여럿 고르기 — 비면 모두) */
function NamesPick({
  id,
  label,
  help,
  items,
  value,
  error,
  onChange,
}: {
  id: string;
  label: string;
  help: string;
  items: readonly string[];
  value: string;
  error?: string;
  onChange(text: string): void;
}) {
  const { t } = useTranslation();
  const chosen = splitNames(value);
  const all = [...new Set([...items, ...chosen])].sort();
  return (
    <fieldset id={id} tabIndex={-1} className="flex min-w-0 flex-col gap-1.5 outline-none">
      <legend className="mb-1 text-sm font-medium">{label}</legend>
      <MultiPick
        label={label}
        items={all.map((name) => ({ id: name, label: name }))}
        value={chosen}
        focus={false}
        onChange={(next) => onChange(next.join(", "))}
      />
      <p className="text-xs text-muted-foreground">{help}</p>
      {error && <p className="text-xs text-destructive">{t(error)}</p>}
    </fieldset>
  );
}

/** 무엇을 지켜보나: 노드·VM·복구 계획(조건이 받는 것만, 비면 모두) */
function ScopePicker({ v, ctx, set, tried }: Picker) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const filters = filtersFor(v);
  const dr = isDr(v.form.kind) && !v.builder;
  const nodes = useList("node");
  const vms = useList("vm");
  const plans = usePlans(dr && perms.has("cluster.read"));
  const errors = errorsOf(v, ctx.world, tried);
  const change = (part: Partial<RuleForm>) => set({ ...v, form: { ...v.form, ...part } });
  return (
    <>
      {filters.nodes && (
        <NamesPick
          id="rule-nodes"
          label={t("alertCreate.rule.nodes")}
          help={t("alertCreate.rule.namesHint")}
          items={(nodes.data ?? []).map((n) => n.name)}
          value={v.form.nodes}
          onChange={(nodes) => change({ nodes })}
        />
      )}
      {filters.vms && (
        <NamesPick
          id="rule-vms"
          label={t("alertCreate.rule.vms")}
          help={t("alertCreate.rule.namesHint")}
          items={(vms.data ?? []).map((n) => n.name)}
          value={v.form.vms}
          onChange={(vms) => change({ vms })}
        />
      )}
      {dr && (
        <NamesPick
          id="rule-plans"
          label={t("alerts.rules.plans")}
          help={t("alertCreate.rule.namesHint")}
          items={(plans.data ?? []).map((p) => p.name)}
          value={v.form.plans}
          error={errors.plans}
          onChange={(plans) => change({ plans })}
        />
      )}
    </>
  );
}

/** 조건이 받는 거르기(빌더의 식이 틀렸으면 노드만) */
function filtersFor(v: RuleValue): { nodes: boolean; vms: boolean } {
  try {
    return filtersOf(specOf(v).condition);
  } catch {
    return { nodes: true, vms: false };
  }
}

/** 하나짜리 이벤트(지속·다시 알리기·풀림 알림이 없음) */
function eventRule(v: RuleValue): boolean {
  const b = v.builder;
  if (!b) {
    return isEvent(v.form.kind);
  }
  const only = b.mode === "blocks" ? soleLeaf(b.root) : null;
  return !!only && isEventKind((only.cond as Leaf).kind);
}

/** 심각도·지속(작은 폼) */
function TimingPicker({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [f, setF] = useState(v.form);
  const change = (part: Partial<RuleForm>) => setF((x) => ({ ...x, ...part }));
  const errors = errorsOf({ ...v, form: f }, ctx.world, tried);
  const event = eventRule(v);
  const suggested = v.builder ? undefined : SUGGESTED_SEVERITY[v.form.kind];
  return (
    <PickerForm onApply={() => choose({ ...v, form: f })}>
      <Select
        id="rule-severity"
        label={t("alerts.rules.severity")}
        info="alertRules.severity"
        help={
          suggested
            ? `${t("alertCreate.rule.help.severity")} ${t("alertCreate.rule.suggestedSeverity", {
                severity: t(`alerts.severity.${suggested}`),
              })}`
            : t("alertCreate.rule.help.severity")
        }
        value={f.severity}
        options={SEVERITIES.map((s) => ({ value: s, label: t(`alerts.severity.${s}`) }))}
        onChange={(severity) => change({ severity })}
      />
      {!event && v.builder?.mode !== "expr" && (
        <TextField
          id="rule-for"
          label={t("alertCreate.rule.forSecs")}
          help={t("alertCreate.rule.forSecsHint")}
          info="alertRules.forSecs"
          value={f.forSecs}
          error={errors.forSecs}
          onChange={(forSecs) => change({ forSecs })}
        />
      )}
      {!event && (
        <TextField
          id="rule-repeat"
          label={t("alertCreate.rule.repeatSecs")}
          help={t("alertCreate.rule.repeatSecsHint")}
          info="alertRules.repeatSecs"
          // 다시 알리기를 비워 두면 서버 기본값(4시간)이다
          placeholder={String(DEFAULT_REPEAT_SECS)}
          value={f.repeatSecs}
          error={errors.repeatSecs}
          onChange={(repeatSecs) => change({ repeatSecs })}
        />
      )}
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
        {!event && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="rule-send-resolved"
              checked={f.sendResolved}
              onCheckedChange={(on) => change({ sendResolved: on === true })}
            />
            <Label htmlFor="rule-send-resolved">{t("alertCreate.rule.sendResolved")}</Label>
          </div>
        )}
        <div className="flex items-center gap-2">
          <Checkbox
            id="rule-enabled"
            checked={f.enabled}
            onCheckedChange={(on) => change({ enabled: on === true })}
          />
          <Label htmlFor="rule-enabled">{t("alertCreate.rule.enabled")}</Label>
        </div>
      </div>
    </PickerForm>
  );
}

/** 알림 대상(여럿 고르기). 대상이 하나도 없으면 창 안 빠른 카드로 웹훅 대상을 만들고 바로 고른다(한 겹만). */
function NotifyPicker({ v, ctx, set, tried }: Picker) {
  const { t } = useTranslation();
  const w = ctx.world;
  const names = [...new Set([...(w.targets ?? []), ...v.form.targets])].sort();
  const error = errorsOf(v, w, tried).targets;
  return (
    <div id="rule-targets" tabIndex={-1} className="flex min-w-0 flex-col gap-2 outline-none">
      <p className="text-xs text-muted-foreground">{t("alertCreate.rule.screenOnlyHint")}</p>
      {names.length > 0 ? (
        <MultiPick
          label={t("alerts.rules.targets")}
          items={names.map((name) => ({ id: name, label: name }))}
          value={v.form.targets}
          onChange={(targets) => set({ ...v, form: { ...v.form, targets } })}
        />
      ) : (
        <p className="text-sm text-muted-foreground">
          {w.targets === null ? t("common.loading") : t("alerts.rules.noTargets")}
        </p>
      )}
      {error && <p className="text-xs text-destructive">{t(error)}</p>}
      {w.targets !== null && w.targets.length === 0 && w.canMakeTarget && (
        <QuickTarget
          taken={w.targets}
          onCreated={(name) =>
            set({ ...v, form: { ...v.form, targets: [...v.form.targets, name] } })
          }
        />
      )}
    </div>
  );
}

const isDefault = (f: RuleForm) =>
  f.severity === "warning" &&
  f.forSecs === "300" &&
  f.repeatSecs === String(DEFAULT_REPEAT_SECS) &&
  f.sendResolved &&
  f.enabled;

function ruleSpec(
  api: ApiClient,
  t: TFunction,
  first: RuleValues,
  rule: AlertRule | null,
  onFailed: (failed: Failed | null) => void,
  onDone: () => Promise<unknown>,
): ComposerSpec<
  RuleValues,
  { name: string; spec: AlertRuleSpec } | { labels: AlertRule["labels"]; spec: AlertRuleSpec },
  RuleWorld,
  AlertRuleSpec,
  PreviewResponse
> {
  const editing = rule !== null;
  // 저장할 때 보낸 나무(400 경로를 블록으로 — `submit`은 요청만 받는다): 요청을 지을 때 적어 둔다
  let sent: Block | null = null;
  return {
    id: "alert-rule",
    title: () =>
      editing
        ? t("alertCreate.rule.editTitle", { name: rule.name })
        : t("alertCreate.rule.createTitle"),
    initial: () => first,
    cols: 2,
    panels: [
      {
        id: "name",
        title: t("common.name"),
        required: !editing,
        at: { col: 1, row: 1 },
        summary: (v) => v.form.name,
        auto: (v) => (v.nameAuto && v.form.name ? t("alertCreate.rule.autoName") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "condition",
        title: t("alertCreate.rule.condition"),
        required: true,
        wide: "xl",
        at: { col: 2, row: 1 },
        summary: (v) => conditionSummary(t, v),
        picker: (p) => (p.v.builder ? <TreePicker {...p} /> : <ConditionPicker {...p} />),
      },
      {
        id: "scope",
        title: t("alertCreate.rule.scope"),
        wide: true,
        at: { col: 1, row: 2 },
        visible: (v) => {
          const f = filtersFor(v);
          return f.nodes || f.vms || (isDr(v.form.kind) && !v.builder);
        },
        summary: (v) => {
          const f = filtersFor(v);
          const parts = [
            f.nodes && v.form.nodes.trim(),
            f.vms && v.form.vms.trim(),
            isDr(v.form.kind) && !v.builder && v.form.plans.trim(),
          ].filter(Boolean);
          return parts.length > 0 ? parts.join(" · ") : t("alertCreate.rule.everything");
        },
        auto: (v) =>
          [v.form.nodes, v.form.vms, v.form.plans].every((s) => s.trim() === "")
            ? t("alertCreate.rule.everythingWhy")
            : null,
        picker: (p) => <ScopePicker {...p} />,
      },
      {
        id: "timing",
        title: t("alertCreate.rule.timing"),
        wide: true,
        at: { col: 2, row: 2 },
        summary: (v) => {
          const severity = t(`alerts.severity.${v.form.severity}`);
          const secs = integer(v.form.forSecs);
          return eventRule(v) || !secs
            ? severity
            : t("alertCreate.rule.timingSummary", { severity, d: durText(t, secs) });
        },
        auto: (v) => (isDefault(v.form) ? t("alertCreate.rule.defaults") : null),
        picker: (p) => <TimingPicker {...p} />,
      },
      {
        id: "notify",
        title: t("alertCreate.rule.notify"),
        wide: true,
        at: { col: 1, row: 3, span: 2 },
        summary: (v) =>
          v.form.targets.length > 0 ? v.form.targets.join(", ") : t("alertCreate.rule.screenOnly"),
        picker: (p) => <NotifyPicker {...p} />,
      },
    ],
    links: [
      { from: "condition", to: "timing" },
      { from: "scope", to: "notify" },
    ],
    problems: (v, ctx) => ruleProblems(v, ctx.world),
    request: (v) => {
      sent = v.builder?.mode === "blocks" ? v.builder.root : null;
      const spec = specOf(v);
      return rule ? { labels: rule.labels, spec } : { name: v.form.name, spec };
    },
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로(이름이 없으면 기본값)
    fromRequest: (body, v) => {
      const read = ruleValueOf(body as AlertRule);
      return {
        ...read,
        nameAuto: false,
        form: { ...read.form, name: read.form.name || v.form.name },
      };
    },
    submit: async (body) => {
      onFailed(null);
      try {
        if (rule) {
          await call(
            api.PUT("/alert-rules/{key}", {
              params: { path: { key: rule.id }, header: { "If-Match": rule.revision } },
              body: body as { labels: AlertRule["labels"]; spec: AlertRuleSpec },
            }),
          );
          toast.success(t("alertCreate.rule.saved", { name: rule.name }));
        } else {
          const name = (body as { name: string }).name;
          await call(
            api.POST("/alert-rules", { body: body as { name: string; spec: AlertRuleSpec } }),
          );
          toast.success(t("alertCreate.rule.created", { name }));
        }
      } catch (e) {
        // 서버 오류의 경로(`condition.of[1].of[0]: …`)를 그 블록에 단다(조건 패널에도 보인다).
        if (e instanceof ApiError && e.status === 400 && sent) {
          onFailed({
            key: JSON.stringify(sent),
            ids: blocksInMessage(sent, e.message),
            message: e.message,
          });
        }
        throw e;
      }
      await onDone();
      return { name: rule?.name ?? (body as { name: string }).name };
    },
    sentence: (v) =>
      t("alertCreate.rule.sentence", {
        condition: conditionSummary(t, v) || "…",
        severity: t(`alerts.severity.${v.form.severity}`),
        targets:
          v.form.targets.length > 0 ? v.form.targets.join(", ") : t("alertCreate.rule.screenOnly"),
      }),
    // 간단 모드도 늘 미리 본다. 규칙 나무는 조건 창 안의 "지금 평가"(블록마다 칠함)가 하므로 rail은 묻지 않는다 — 둘이 사용자마다
    // 5초 한도를 다투지 않게.
    serverCheck: {
      body: (v) => (v.builder ? null : previewSpecOf(v)),
      run: (spec, signal) => preview(api, spec, signal),
      problems: (r) => {
        const firing = r.subjects.filter((s) => s.truth === "true").length;
        return firing > 0
          ? [
              {
                at: "condition",
                key: "alertCreate.rule.firing",
                values: { count: firing, total: r.subjects.length },
                level: "warn",
                source: "server",
              },
            ]
          : [];
      },
      supported: (ctx) => treeReady(ctx.world),
      // 지금 평가 결과(계획 120 — 조건을 바꿀 때마다 다시)
      view: (r) => <AlertRulePreview t={t} preview={r} />,
    },
    presets: TEMPLATES.map((tpl) => ({
      id: tpl.id,
      label: t(`rules.templates.${tpl.id}.name`),
      apply: (v, ctx) => {
        if (!treeReady(ctx.world) || (tpl.hw && !ctx.world.hwReady)) {
          return v;
        }
        const { root, forSecs } = templateTree(tpl);
        return named(
          {
            ...v,
            form: { ...v.form, kind: "all", forSecs: String(forSecs) },
            builder: builderOf(root),
          },
          ctx.world,
        );
      },
    })),
  };
}

export function RuleComposer({
  rule,
  prefill,
  seed,
  taken,
  onClose,
  onDone,
}: {
  /** 고칠 규칙(없으면 만들기) */
  rule: AlertRule | null;
  /** 미리 채운 새 규칙(`/alerts/rules/-new?when=&nodes=&name=`) */
  prefill?: RulePrefill;
  /** 비슷하게 만들기의 원본 */
  seed?: AlertRule;
  taken: string[];
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const targets = useNotificationTargets();
  const nodes = useList("node");
  const hwReady = useHardwareReady();
  const [failed, setFailed] = useState<Failed | null>(null);
  const [spec] = useState(() => {
    const start = initialState(rule, prefill);
    if (start.error) {
      toast.error(t("rules.prefillError", { message: start.error }));
    }
    let first: RuleValues;
    if (seed) {
      const v = ruleValueOf(seed);
      first = { ...v, nameAuto: false, form: { ...v.form, name: uniqueName(seed.name, taken) } };
    } else {
      first = { form: start.form, builder: start.builder, nameAuto: !rule && !prefill?.name };
      if (first.nameAuto) {
        first = named(first, { taken } as RuleWorld);
      }
    }
    return ruleSpec(api, t, first, rule, setFailed, onDone);
  });
  // 목록은 이름으로 비교한다(다시 읽어도 같으면 같은 값 — 작성기의 검사·서버 확인을 다시 하지 않게)
  const oldKey = (nodes.data ?? [])
    .filter((n) => !(n.status.features ?? []).includes("rule-builder"))
    .map((n) => n.name)
    .join("\n");
  const targetKey = targets.data ? targets.data.map((x) => x.name).join("\n") : null;
  const nodesReady = nodes.isSuccess;
  const canMakeTarget = perms.can("write", "notification-target");
  const ctx = useMemo<Ctx>(
    () => ({
      world: {
        rule,
        taken,
        targets: targetKey === null ? null : targetKey.split("\n").filter(Boolean),
        oldNodes: oldKey.split("\n").filter(Boolean),
        nodesReady,
        hwReady,
        canMakeTarget,
        failed,
      },
      perms,
      folder: "",
      ready: true,
    }),
    [rule, taken, targetKey, oldKey, nodesReady, hwReady, canMakeTarget, perms, failed],
  );
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      size="full"
      edit={rule !== null}
      onClose={onClose}
      draft={prefill?.draft}
    />
  );
}
