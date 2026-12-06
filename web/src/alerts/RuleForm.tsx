import { Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useMemo, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useNotificationTargets, type AlertCondition, type AlertRule } from "@/alerts/alerts";
import {
  aboutVms,
  checkRuleForm,
  conditionFields,
  conditionOf,
  CONDITION_KINDS,
  DEFAULT_REPEAT_SECS,
  emptyRuleForm,
  filtersOf,
  integer,
  HA_ALERT_LEVELS,
  OVERCOMMIT_RESOURCES,
  isBackupStore,
  isCapacity,
  isDr,
  isEvent,
  isSdn,
  LINK_ROLES,
  NODE_METRICS,
  ruleFormOf,
  ruleSpecOf,
  RUNWAY_RESOURCES,
  SUGGESTED_SEVERITY,
  takesNodes,
  VM_METRICS,
  type RuleForm,
} from "@/alerts/rules";
import { SEVERITIES } from "@/alerts/severity";
import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { CreateSheet, FormSection } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { FLOW_OBSERVE, useClusterFeature } from "@/flows/feature";
import { useFlowStrings } from "@/flows/strings";
import { kindName } from "@/rules/describe";
import { ExprError, parseRule } from "@/rules/expr";
import { TemplateMenu, templateTree, useHardwareReady } from "@/rules/TemplateMenu";
import {
  type Block,
  blocksInMessage,
  builderOf,
  type BuilderState,
  defaultLeaf,
  fromTerm,
  groupBlock,
  HW_KINDS,
  idsIn,
  isEventKind,
  isGroup,
  type Leaf,
  type LeafKind,
  leafBlock,
  leafOfKind,
  MAX_FOR_SECS,
  needsBuilder,
  shapeProblems,
  soleLeaf,
  toCondition,
  update,
} from "@/rules/tree";

// 경보 규칙 만들기·고치기 폼(계획 85-6 — `AlertRulesTab.tsx`에서 나눔): 간단 폼(조건 하나)과 조건 빌더(계획 82).

/** 조건 빌더(계획 82-3): "조건 더하기"를 누르거나 묶음 규칙을 열 때만 받는다(문구도 함께). */
const RuleBuilder = lazy(() =>
  Promise.all([
    import("@/rules/RuleTree"),
    import("@/rules/strings").then((s) => s.loadRuleStrings()),
  ]).then(([m]) => ({ default: m.RuleBuilder })),
);

/** 조건 트리(계획 82 — 그리고·또는·아님)인지 */
export function isTree(c: AlertCondition): boolean {
  return c.kind === "all" || c.kind === "any" || c.kind === "not";
}

/** 트리에 넣지 못하는 조건: 리더가 한 번 보내는 이벤트(서버 400) */
const LEADER_EVENTS: readonly AlertCondition["kind"][] = [
  "backup_job_failed",
  "sdn_gateway_failover",
  "dr_run_failed",
  "ha_check_observed",
];

/** 받은 트리를 빌더의 맨 위 묶음으로(맨 위가 묶음이 아니면 감싼다 — 검사가 알린다) */
function rootOf(c: AlertCondition): Block {
  const root = fromTerm(c);
  return isGroup(root.cond) && !root.not ? root : groupBlock("all", [root]);
}

/** 미리 채운 새 규칙(계획 82-6 — `/alerts/rules/-new?when=<식>&nodes=<노드,…>&name=<이름>`, 하드웨어 탭이 쓴다) */
export interface RulePrefill {
  when?: string;
  nodes?: string;
  name?: string;
}

/** 받은 조건이 간단 폼으로 고칠 수 없는지(조건 트리, 하드웨어 조건 — 계획 82-6) */
function wantsBuilder(c: AlertCondition): boolean {
  return isTree(c) || needsBuilder(c as Leaf);
}

/** 대화상자를 열 때의 폼·빌더(고치기, 새로 만들기, 미리 채운 새로 만들기 — 식을 못 읽으면 빈 편집기와 그 오류) */
function initialState(
  rule: AlertRule | null,
  prefill: RulePrefill | undefined,
): { form: RuleForm; builder: BuilderState | null; error: string | null } {
  if (rule) {
    const c = rule.spec.condition;
    return wantsBuilder(c)
      ? {
          form: { ...ruleFormOf(rule), kind: isTree(c) ? c.kind : "all" },
          builder: builderOf(rootOf(c)),
          error: null,
        }
      : { form: ruleFormOf(rule), builder: null, error: null };
  }
  const form: RuleForm = {
    ...emptyRuleForm(),
    name: prefill?.name ?? "",
    nodes: prefill?.nodes ?? "",
  };
  if (!prefill?.when) {
    return { form, builder: null, error: null };
  }
  try {
    const { condition, forSecs } = parseRule(prefill.when);
    if (!wantsBuilder(condition) && CONDITION_KINDS.includes(condition.kind)) {
      return {
        form: { ...form, ...conditionFields(condition), forSecs: String(forSecs) },
        builder: null,
        error: null,
      };
    }
    return {
      form: { ...form, kind: "all", forSecs: String(forSecs) },
      builder: builderOf(rootOf(condition)),
      error: null,
    };
  } catch (e) {
    if (e instanceof ExprError) {
      return { form, builder: null, error: e.message };
    }
    throw e;
  }
}

/**
 * 규칙 만들기(`rule`이 null)와 고치기 — 옆 서랍(계획 85 틀 T3-B, `xl`: 1440에서도 칸이 두 줄로 나란히 들어 서랍 안 스크롤이
 * 없다). 구획: 조건 → 알림 → 범위. 열 때만 그린다.
 */
export function RuleSheet({
  rule,
  prefill,
  taken,
  returnFocus,
  onClose,
  onDone,
}: {
  rule: AlertRule | null;
  prefill?: RulePrefill;
  taken: string[];
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onDone(): Promise<void>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const targets = useNotificationTargets();
  const [initial] = useState(() => initialState(rule, prefill));
  const [form, setForm] = useState<RuleForm>(initial.form);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const change = (part: Partial<RuleForm>) => setForm((f) => ({ ...f, ...part }));
  // 조건 트리(계획 82): 묶음 규칙·하드웨어 조건이면 처음부터, 아니면 "조건 더하기"로 빌더를 편다. 묶음은 모든 노드가
  // `rule-builder`를 알아야 한다.
  const [builder, setBuilder] = useState<BuilderState | null>(initial.builder);
  useEffect(() => {
    if (initial.error) {
      toast.error(t("rules.prefillError", { message: initial.error }));
    }
  }, [initial, t]);
  const hwReady = useHardwareReady();
  const patchBuilder = (part: Partial<BuilderState>) =>
    setBuilder((b) => (b ? { ...b, ...part } : b));
  const nodes = useList("node");
  const oldNodes = (nodes.data ?? [])
    .filter((n) => !(n.status.features ?? []).includes("rule-builder"))
    .map((n) => n.name);
  const treeReady = nodes.isSuccess && oldNodes.length === 0;
  const leaderEvent = LEADER_EVENTS.includes(form.kind);
  // 용량 조건(계획 81)도 트리에 넣지 못한다(서버 400 — 리더가 따로 정한 때에 본다).
  const capacity = isCapacity(form.kind);
  // 막힌 연결(계획 89-8)도 트리에 넣지 못한다(서버 400 — 노드 분 칸에만 있어 리더가 못 봄). 고르기는 모든 노드가 흐름 관측을
  // 알 때만(이미 그 조건인 규칙은 늘), 문구는 늦게 받는 묶음(`flows.alert`).
  const flow = form.kind === "flow_denied";
  const flowFeature = useClusterFeature(FLOW_OBSERVE);
  const flowStrings = useFlowStrings(flowFeature === "yes" || flow);
  const flowOption = flowStrings && (flowFeature === "yes" || flow);
  const addHint = !nodes.isSuccess
    ? null
    : oldNodes.length > 0
      ? t("alerts.rules.builderOld", { nodes: oldNodes.join(", ") })
      : leaderEvent
        ? t("alerts.rules.builderEvent")
        : capacity
          ? t("alerts.rules.builderCapacity")
          : flow && flowStrings
            ? t("flows.alert.builder")
            : t("alerts.rules.addConditionHint");

  /** 간단 모드의 조건 하나를 첫 블록으로 두고 새 조건을 더해 빌더를 편다. */
  function startBuilder() {
    const found = checkRuleForm(form, null);
    const wrong = Object.fromEntries(
      Object.entries(found).filter(([k]) => ["value", "percent", "ports", "plans"].includes(k)),
    );
    if (Object.keys(wrong).length > 0) {
      setErrors(wrong);
      return;
    }
    const first = fromTerm(conditionOf(form));
    const root = groupBlock("all", [first, defaultLeaf(groupBlock("all", [first]))]);
    // 트리는 상태 규칙이다(이벤트 잎은 "지난 N분 안에"로) — 이벤트 규칙의 숨은 지속 시간은 0으로.
    change({ kind: "all", ...(isEvent(form.kind) && { forSecs: "0" }) });
    setErrors({});
    setBuilder(builderOf(root));
  }

  /** 하드웨어 조건 하나로 빌더를 편다(카드 하나 — 간단 폼에는 칸이 없다) */
  function startHw(kind: LeafKind) {
    change({ kind: "all", forSecs: "0" });
    setErrors({});
    setBuilder(builderOf(groupBlock("all", [leafBlock(leafOfKind(kind))])));
  }

  /** 빌더가 바꾼 트리. 맨 위에 하나만 남으면 그것으로 — 잎이면 간단 모드로 돌아간다(지속 시간은 규칙에 더함). */
  function applyRoot(next: Block) {
    let root = next;
    if (isGroup(root.cond) && !root.not && root.cond.of.length === 1) {
      let only = root.cond.of[0]!;
      // 하나 남은 잎은 그 자체가 규칙의 대상이다 — VM 규칙에서 붙었던 "호스트"를 뗀다.
      if (!isGroup(only.cond) && only.host) {
        only = { ...only, host: false };
        root = { ...root, cond: { ...root.cond, of: [only] } };
      }
      const forSecs = (extra: number) =>
        String(Math.min(MAX_FOR_SECS, (integer(form.forSecs) ?? 0) + extra));
      if (isGroup(only.cond) && !only.not) {
        change({ forSecs: forSecs(only.forSecs) });
        root = { ...only, forSecs: 0 };
      } else if (
        !isGroup(only.cond) &&
        !only.not &&
        only.within === undefined &&
        !needsBuilder(only.cond)
      ) {
        change({
          ...conditionFields(only.cond),
          forSecs: forSecs(only.forSecs),
        });
        setBuilder(null);
        setErrors({});
        return;
      } else if (!isGroup(only.cond) && only.forSecs > 0) {
        // 카드 하나에는 지속 시간 칸이 없다(규칙 칸 하나) — 카드의 것을 규칙에 옮긴다.
        change({ forSecs: forSecs(only.forSecs) });
        root = update(root, only.id, (b) => ({ ...b, forSecs: 0 }));
      }
    }
    setBuilder((b) => (b ? { ...b, root, server: null } : b));
  }

  /** 빌더의 조건과 규칙 지속 시간. 식 보기면 식을 읽는다(틀리면 던진다). */
  function treeOf(b: BuilderState): { condition: AlertCondition; forSecs: number } {
    if (b.mode === "expr") {
      return parseRule(b.text);
    }
    const ruleFor = integer(form.forSecs) ?? 0;
    // 카드 하나(하드웨어 조건 하나 — 간단 폼이 고치지 못함)는 묶음 없이 그 조건으로 보낸다.
    const only = soleLeaf(b.root);
    if (only) {
      const event = isEventKind((only.cond as Leaf).kind);
      return {
        condition: toCondition(only),
        forSecs: event ? 0 : Math.min(MAX_FOR_SECS, ruleFor + only.forSecs),
      };
    }
    return { condition: toCondition(b.root), forSecs: ruleFor };
  }

  // 지금 평가에 보낼 규칙(입력이 틀렸으면 없음)
  const previewSpec = useMemo(() => {
    if (!builder || (builder.mode === "blocks" && builder.bad.length > 0)) {
      return null;
    }
    if (Object.keys(checkRuleForm(form, null)).length > 0) {
      return null;
    }
    try {
      return ruleSpecOf(form, treeOf(builder));
    } catch {
      // 식 보기의 식이 틀렸다
      return null;
    }
    // treeOf는 form·builder만 읽는다.
  }, [form, builder]); // eslint-disable-line react-hooks/exhaustive-deps

  // 거르기 칸: 묶음이면 잎들로 정한다(식이 틀렸으면 노드만)
  const filters = (() => {
    if (!builder) {
      return { nodes: takesNodes(form.kind), vms: aboutVms(form.kind) };
    }
    try {
      return filtersOf(treeOf(builder).condition);
    } catch {
      return { nodes: true, vms: false };
    }
  })();
  const metric = form.kind === "node_metric" || form.kind === "vm_metric";
  // 빌더에 이벤트 카드 하나뿐이면 이벤트 규칙이다(서버가 지속 시간을 받지 않는다).
  const soleEvent = (() => {
    const only = builder?.mode === "blocks" ? soleLeaf(builder.root) : null;
    return !!only && isEventKind((only.cond as Leaf).kind);
  })();
  const event = isEvent(form.kind);
  // 저장된 규칙이 가리키지만 지금 없는 대상도 고를 수 있게 남긴다.
  const names = [
    ...new Set([...(targets.data ?? []).map((target) => target.name), ...form.targets]),
  ].sort();

  async function submit() {
    const found = checkRuleForm(form, rule ? null : taken);
    setErrors(found);
    let tree: { condition: AlertCondition; forSecs: number } | undefined;
    if (builder) {
      try {
        tree = treeOf(builder);
      } catch (e) {
        if (e instanceof ExprError) {
          patchBuilder({
            textError: t("rules.exprError", { column: e.column, message: e.message }),
          });
          return false;
        }
        throw e;
      }
      const alive = idsIn(builder.root);
      if (
        builder.mode === "blocks" &&
        (builder.bad.some((k) => alive.includes(k.split(".")[0]!)) ||
          shapeProblems(builder.root).size > 0)
      ) {
        return false;
      }
    }
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = ruleSpecOf(form, tree);
    try {
      await save(spec);
    } catch (e) {
      // 서버 오류의 경로(`condition.of[1].of[0]: …`)를 그 블록에 단다(위에도 보인다).
      if (builder?.mode === "blocks" && e instanceof ApiError && e.status === 400) {
        patchBuilder({
          server: { ids: blocksInMessage(builder.root, e.message), message: e.message },
        });
      }
      throw e;
    }
    await onDone();
  }

  async function save(spec: ReturnType<typeof ruleSpecOf>) {
    if (rule) {
      await call(
        api.PUT("/alert-rules/{key}", {
          params: { path: { key: rule.id }, header: { "If-Match": rule.revision } },
          body: { labels: rule.labels, spec },
        }),
      );
      toast.success(t("alerts.rules.saved", { name: rule.name }));
    } else {
      await call(api.POST("/alert-rules", { body: { name: form.name, spec } }));
      toast.success(t("alerts.rules.created", { name: form.name }));
    }
  }

  const input = (
    id: string,
    key:
      | "value"
      | "percent"
      | "ops"
      | "ports"
      | "forSecs"
      | "repeatSecs"
      | "nodes"
      | "vms"
      | "plans"
      | "runwayDays",
    label: string,
    hint?: string,
    info?: string,
  ) => (
    <Field id={id} label={label} error={errors[key]} help={hint} info={info}>
      {(a11y) => (
        <Input
          id={id}
          autoComplete="off"
          spellCheck={false}
          value={form[key]}
          // 다시 알리기를 비워 두면 서버 기본값(4시간)이다
          placeholder={key === "repeatSecs" ? String(DEFAULT_REPEAT_SECS) : undefined}
          onChange={(e) => change({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );

  // 구획 셋을 이름 붙여 두고 그릇 모양만 바꾼다(빌더가 펴지면 넓은 서랍에서 두 칸)
  const ruleTop = (
    <>
      <Field
        id="rule-name"
        label={t("common.name")}
        error={errors.name}
        help={t("help.alertRules.name")}
      >
        {(a11y) => (
          <Input
            id="rule-name"
            autoComplete="off"
            readOnly={rule !== null}
            value={form.name}
            onChange={(e) => change({ name: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      {builder ? (
        <div className="flex flex-col gap-2">
          <Suspense
            fallback={<p className="text-sm text-muted-foreground">{t("common.loading")}</p>}
          >
            <RuleBuilder
              state={builder}
              onState={patchBuilder}
              onBad={(key, bad) =>
                setBuilder((b) =>
                  b
                    ? {
                        ...b,
                        bad: bad
                          ? [...b.bad.filter((k) => k !== key), key]
                          : b.bad.filter((k) => k !== key),
                      }
                    : b,
                )
              }
              onRoot={applyRoot}
              ruleForSecs={integer(form.forSecs)}
              onRuleForSecs={(secs) => change({ forSecs: String(secs) })}
              previewSpec={previewSpec}
            />
          </Suspense>
        </div>
      ) : (
        <>
          <Field
            id="rule-kind"
            label={t("alerts.rules.condition")}
            help={t("help.alertRules.condition")}
            info="alertRules.condition"
          >
            {(a11y) => (
              <NativeSelect
                id="rule-kind"
                className="w-full"
                {...a11y}
                value={form.kind}
                onChange={(e) => {
                  const kind = e.target.value as RuleForm["kind"];
                  // 하드웨어 조건(계획 82-6)은 빌더의 카드 하나로 고친다.
                  if ((HW_KINDS as readonly string[]).includes(kind)) {
                    startHw(kind as LeafKind);
                    return;
                  }
                  // 권하는 심각도가 있는 조건(dr_source_returned → critical)은 고를 때 그것으로 바꾼다(고칠 수 있다).
                  const severity = SUGGESTED_SEVERITY[kind];
                  change({ kind, ...(severity && { severity }) });
                  setErrors({});
                }}
              >
                {CONDITION_KINDS.filter(
                  (kind) =>
                    !isSdn(kind) &&
                    !isBackupStore(kind) &&
                    !isDr(kind) &&
                    !isCapacity(kind) &&
                    (kind !== "flow_denied" || flowOption),
                ).map((kind) => (
                  <NativeSelectOption key={kind} value={kind}>
                    {t(kind === "flow_denied" ? "flows.alert.kind" : `alerts.kind.${kind}`)}
                  </NativeSelectOption>
                ))}
                {/* SDN 묶음(계획 67 §11) */}
                <optgroup label={t("alerts.sdnGroup")}>
                  {CONDITION_KINDS.filter(isSdn).map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {t(`alerts.kind.${kind}`)}
                    </NativeSelectOption>
                  ))}
                </optgroup>
                {/* 백업 저장소 묶음(계획 68) */}
                <optgroup label={t("alerts.backupGroup")}>
                  {CONDITION_KINDS.filter(isBackupStore).map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {t(`alerts.kind.${kind}`)}
                    </NativeSelectOption>
                  ))}
                </optgroup>
                {/* DR 묶음(계획 76) */}
                <optgroup label={t("alerts.drGroup")}>
                  {CONDITION_KINDS.filter(isDr).map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {t(`alerts.kind.${kind}`)}
                    </NativeSelectOption>
                  ))}
                </optgroup>
                {/* 용량 묶음(계획 81) */}
                <optgroup label={t("alerts.capacityGroup")}>
                  {CONDITION_KINDS.filter(isCapacity).map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {t(`alerts.kind.${kind}`)}
                    </NativeSelectOption>
                  ))}
                </optgroup>
                {/* 하드웨어 묶음(계획 82-6) — 모든 노드가 하드웨어 감시를 알아야 한다 */}
                <optgroup
                  label={
                    hwReady ? t("rules.hwGroup") : `${t("rules.hwGroup")} — ${t("rules.hwOld")}`
                  }
                  disabled={!hwReady}
                >
                  {HW_KINDS.map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {kindName(t, kind)}
                    </NativeSelectOption>
                  ))}
                </optgroup>
              </NativeSelect>
            )}
          </Field>
          {metric && (
            <div className="grid grid-cols-[1fr_auto_1fr] items-end gap-2">
              <Field
                id="rule-metric"
                label={t("alerts.rules.metric")}
                help={t("help.alertRules.metric")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="rule-metric"
                    className="w-full"
                    {...a11y}
                    value={form.kind === "node_metric" ? form.nodeMetric : form.vmMetric}
                    onChange={(e) =>
                      change(
                        form.kind === "node_metric"
                          ? { nodeMetric: e.target.value as RuleForm["nodeMetric"] }
                          : { vmMetric: e.target.value as RuleForm["vmMetric"] },
                      )
                    }
                  >
                    {(form.kind === "node_metric" ? NODE_METRICS : VM_METRICS).map((m) => (
                      <NativeSelectOption key={m} value={m}>
                        {t(`alerts.metric.${m}`)}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
              <Field id="rule-op" label={t("alerts.rules.op")} help={t("help.alertRules.op")}>
                {(a11y) => (
                  <NativeSelect
                    id="rule-op"
                    value={form.op}
                    onChange={(e) => change({ op: e.target.value as RuleForm["op"] })}
                    {...a11y}
                  >
                    <NativeSelectOption value="gt">{t("alerts.rules.gt")}</NativeSelectOption>
                    <NativeSelectOption value="lt">{t("alerts.rules.lt")}</NativeSelectOption>
                  </NativeSelect>
                )}
              </Field>
              {input("rule-value", "value", t("alerts.rules.value"), t("help.alertRules.value"))}
            </div>
          )}
          {metric && (
            <p className="-mt-2 text-xs text-muted-foreground">{t("alerts.rules.unitHint")}</p>
          )}
          {form.kind === "pool_usage" &&
            input(
              "rule-percent",
              "percent",
              t("alerts.rules.percent"),
              t("help.alertRules.percent"),
            )}
          {form.kind === "task_failed" &&
            input("rule-ops", "ops", t("alerts.rules.ops"), t("alerts.rules.opsHint"))}
          {form.kind === "node_link_down" && (
            <>
              <Field id="rule-role" label={t("alerts.rules.role")} help={t("help.alertRules.role")}>
                {(a11y) => (
                  <NativeSelect
                    id="rule-role"
                    className="w-full"
                    value={form.role}
                    onChange={(e) => change({ role: e.target.value as RuleForm["role"] })}
                    {...a11y}
                  >
                    {LINK_ROLES.map((r) => (
                      <NativeSelectOption key={r} value={r}>
                        {t(`alerts.rules.roles.${r}`)}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
              {input("rule-ports", "ports", t("alerts.rules.ports"), t("alerts.rules.portsHint"))}
            </>
          )}
        </>
      )}
    </>
  );
  const ruleRest = (
    <>
      {form.kind === "ha_capacity_insufficient" && (
        <Field
          id="rule-ha-level"
          label={t("alerts.rules.haLevel")}
          help={t("alerts.rules.haLevelHint")}
        >
          {(a11y) => (
            <NativeSelect
              id="rule-ha-level"
              className="w-full"
              value={form.haLevel}
              onChange={(e) => change({ haLevel: e.target.value as RuleForm["haLevel"] })}
              {...a11y}
            >
              {HA_ALERT_LEVELS.map((l) => (
                <NativeSelectOption key={l} value={l}>
                  {t(`alerts.rules.haLevels.${l}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {flow && flowStrings && (
        <>
          <Field
            id="rule-flow-verdict"
            label={t("flows.alert.verdict")}
            help={t("flows.alert.verdictHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="rule-flow-verdict"
                className="w-full"
                value={form.flowVerdict}
                onChange={(e) => change({ flowVerdict: e.target.value as RuleForm["flowVerdict"] })}
                {...a11y}
              >
                <NativeSelectOption value="deny">{t("flows.verdict.deny")}</NativeSelectOption>
                <NativeSelectOption value="would_deny">
                  {t("flows.verdict.would_deny")}
                </NativeSelectOption>
              </NativeSelect>
            )}
          </Field>
          <div className="grid grid-cols-2 gap-2">
            <Field
              id="rule-flow-min"
              label={t("flows.alert.min")}
              error={errors.flowMin}
              help={t("flows.alert.minHint")}
            >
              {(a11y) => (
                <Input
                  id="rule-flow-min"
                  inputMode="numeric"
                  value={form.flowMin}
                  onChange={(e) => change({ flowMin: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="rule-flow-within"
              label={t("flows.alert.within")}
              error={errors.flowWithin}
              help={t("flows.alert.withinHint")}
            >
              {(a11y) => (
                <Input
                  id="rule-flow-within"
                  inputMode="numeric"
                  value={form.flowWithin}
                  onChange={(e) => change({ flowWithin: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </div>
        </>
      )}
      {form.kind === "overcommit_exceeded" && (
        <Field
          id="rule-oc-resource"
          label={t("alerts.rules.ocResource")}
          help={t("alerts.rules.ocResourceHint")}
        >
          {(a11y) => (
            <NativeSelect
              id="rule-oc-resource"
              className="w-full"
              value={form.ocResource}
              onChange={(e) => change({ ocResource: e.target.value as RuleForm["ocResource"] })}
              {...a11y}
            >
              {OVERCOMMIT_RESOURCES.map((r) => (
                <NativeSelectOption key={r} value={r}>
                  {t(`alerts.rules.ocResources.${r}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {form.kind === "capacity_runway" && (
        <>
          {input(
            "rule-runway-days",
            "runwayDays",
            t("alerts.rules.runwayDays"),
            t("alerts.rules.runwayDaysHint"),
          )}
          <fieldset className="flex flex-col gap-2">
            <legend className="mb-1 text-sm font-medium">
              {t("alerts.rules.runwayResources")}
            </legend>
            <p className="text-xs text-muted-foreground">{t("alerts.rules.runwayResourcesHint")}</p>
            {RUNWAY_RESOURCES.map((r) => (
              <div key={r} className="flex items-center gap-2">
                <Checkbox
                  id={`rule-resource-${r}`}
                  checked={form.runwayResources.includes(r)}
                  onCheckedChange={(on) =>
                    change({
                      runwayResources:
                        on === true
                          ? [...form.runwayResources, r]
                          : form.runwayResources.filter((x) => x !== r),
                    })
                  }
                />
                <Label htmlFor={`rule-resource-${r}`}>{t(`alerts.rules.resources.${r}`)}</Label>
              </div>
            ))}
          </fieldset>
        </>
      )}
      {!event &&
        !soleEvent &&
        builder?.mode !== "expr" &&
        input(
          "rule-for",
          "forSecs",
          t("alerts.rules.forSecs"),
          t("alerts.rules.forSecsHint"),
          "alertRules.forSecs",
        )}
      {filters.nodes &&
        input("rule-nodes", "nodes", t("alerts.rules.nodes"), t("alerts.rules.namesHint"))}
      {filters.vms && input("rule-vms", "vms", t("alerts.rules.vms"), t("alerts.rules.namesHint"))}
      {isDr(form.kind) &&
        input("rule-plans", "plans", t("alerts.rules.plans"), t("alerts.rules.namesHint"))}
      {!builder && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!treeReady || leaderEvent || capacity || flow}
            onClick={startBuilder}
          >
            <Plus />
            {t("alerts.rules.addCondition")}
          </Button>
          <TemplateMenu
            hwReady={hwReady}
            disabled={!treeReady}
            onPick={(tpl) => {
              const { root, forSecs } = templateTree(tpl);
              change({ kind: "all", forSecs: String(forSecs) });
              setErrors({});
              setBuilder(builderOf(root));
            }}
          />
          {addHint && <span className="text-xs text-muted-foreground">{addHint}</span>}
        </div>
      )}
    </>
  );
  const notifySection = (
    <FormSection title={t("alerts.rules.notify")}>
      <Field
        id="rule-severity"
        label={t("alerts.rules.severity")}
        info="alertRules.severity"
        help={
          SUGGESTED_SEVERITY[form.kind]
            ? `${t("help.alertRules.severity")} ${t("alerts.rules.suggestedSeverity", {
                severity: t(`alerts.severity.${SUGGESTED_SEVERITY[form.kind]}`),
              })}`
            : t("help.alertRules.severity")
        }
      >
        {(a11y) => (
          <NativeSelect
            id="rule-severity"
            className="w-full"
            value={form.severity}
            onChange={(e) => change({ severity: e.target.value as RuleForm["severity"] })}
            {...a11y}
          >
            {SEVERITIES.map((s) => (
              <NativeSelectOption key={s} value={s}>
                {t(`alerts.severity.${s}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {!event &&
        input(
          "rule-repeat",
          "repeatSecs",
          t("alerts.rules.repeatSecs"),
          t("alerts.rules.repeatSecsHint"),
          "alertRules.repeatSecs",
        )}
      <fieldset
        className="flex flex-col gap-2"
        aria-invalid={errors.targets ? true : undefined}
        aria-describedby={errors.targets ? "rule-targets-error" : undefined}
      >
        <legend className="mb-1 text-sm font-medium">{t("alerts.rules.targets")}</legend>
        <p className="text-xs text-muted-foreground">{t("alerts.rules.screenOnlyHint")}</p>
        {names.length === 0 && (
          <p className="text-sm text-muted-foreground">
            {targets.isPending ? t("common.loading") : t("alerts.rules.noTargets")}
          </p>
        )}
        {/* 받을 곳이 많아도 한 줄에 여럿 — 서랍이 길어지지 않게 */}
        <div className="flex flex-wrap gap-x-5 gap-y-2">
          {names.map((name) => (
            <div key={name} className="flex items-center gap-2">
              <Checkbox
                id={`rule-target-${name}`}
                checked={form.targets.includes(name)}
                onCheckedChange={(on) =>
                  change({
                    targets:
                      on === true
                        ? [...form.targets, name]
                        : form.targets.filter((n) => n !== name),
                  })
                }
              />
              <Label htmlFor={`rule-target-${name}`}>{name}</Label>
            </div>
          ))}
        </div>
        {errors.targets && (
          <p id="rule-targets-error" className="text-xs text-destructive">
            {t(errors.targets)}
          </p>
        )}
      </fieldset>
      {/* 체크 둘은 한 줄에(서랍이 길어지지 않게) */}
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
        {!event && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="rule-send-resolved"
              checked={form.sendResolved}
              onCheckedChange={(on) => change({ sendResolved: on === true })}
            />
            <Label htmlFor="rule-send-resolved">{t("alerts.rules.sendResolved")}</Label>
            <InfoButton
              topic="alertRules.sendResolved"
              label={t("alerts.rules.sendResolved")}
              line={t("help.alertRules.sendResolved")}
            />
          </div>
        )}
        <div className="flex items-center gap-2">
          <Checkbox
            id="rule-enabled"
            checked={form.enabled}
            onCheckedChange={(on) => change({ enabled: on === true })}
          />
          <Label htmlFor="rule-enabled">{t("alerts.rules.enabled")}</Label>
        </div>
      </div>
    </FormSection>
  );

  return (
    <CreateSheet
      title={
        rule ? t("alerts.rules.editTitle", { name: rule.name }) : t("alerts.rules.createTitle")
      }
      submitLabel={rule ? t("common.save") : t("common.create")}
      returnFocus={returnFocus}
      // 넓은 서랍: 조건 빌더(트리·미리 보기)도, 간단 폼의 두 줄 칸도 1440에서 스크롤 없이 든다
      size={builder ? "full" : "xl"}
      onClose={onClose}
      onSubmit={submit}
    >
      {builder ? (
        // 넓은 화면: 왼쪽 조건 빌더, 오른쪽 기간·범위와 알림(서랍 안 스크롤 없이 — 1440에서도)
        <div className="grid gap-6 @[70rem]:grid-cols-[minmax(0,3fr)_minmax(0,2fr)] @[70rem]:items-start">
          <div className="@container min-w-0">
            <FormSection title={t("alerts.rules.ruleSection")}>{ruleTop}</FormSection>
          </div>
          <div className="@container flex min-w-0 flex-col gap-4">
            <FormSection title={t("alerts.rules.durationScope")}>{ruleRest}</FormSection>
            {notifySection}
          </div>
        </div>
      ) : (
        <>
          <FormSection title={t("alerts.rules.ruleSection")}>
            {ruleTop}
            {ruleRest}
          </FormSection>
          {notifySection}
        </>
      )}
    </CreateSheet>
  );
}
