// 경보 규칙의 값 꼴(계획 85-6·82 — 만들기 개편 CX-7에서 화면을 작성기 `alerts/create/rule.tsx`로 옮기고 여기는 값만 남김):
// 간단 폼(조건 하나 — `RuleForm`)과 조건 빌더(계획 82 — `BuilderState`)를 한 값으로 들고, 보낼 규칙·미리 보기 규칙·빌더 펴기/
// 접기를 순수 함수로 셈한다. 요청은 지금 그대로 `ruleSpecOf`.
import type { AlertCondition, AlertRule, AlertRuleSpec } from "@/alerts/alerts";
import {
  checkRuleForm,
  conditionFields,
  conditionOf,
  CONDITION_KINDS,
  emptyRuleForm,
  integer,
  isEvent,
  ruleFormOf,
  ruleSpecOf,
  type RuleForm,
} from "@/alerts/rules";
import { ExprError, parseRule } from "@/rules/expr";
import {
  type GroupKind,
  type Block,
  builderOf,
  type BuilderState,
  defaultLeaf,
  fromTerm,
  groupBlock,
  isEventKind,
  isGroup,
  type Leaf,
  type LeafKind,
  leafBlock,
  leafOfKind,
  MAX_FOR_SECS,
  needsBuilder,
  soleLeaf,
  toCondition,
  update,
} from "@/rules/tree";

/** 조건 트리(계획 82 — 그리고·또는·아님)인지 */
export function isTree(c: AlertCondition): boolean {
  return c.kind === "all" || c.kind === "any" || c.kind === "not";
}

/** 트리에 넣지 못하는 조건: 리더가 한 번 보내는 이벤트(서버 400) */
export const LEADER_EVENTS: readonly AlertCondition["kind"][] = [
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
  /** 비슷하게 만들기의 원본 규칙(id 또는 이름 — `&from=`) */
  from?: string;
  /** 도우미 초안 id(`&draft=` — CX-12) */
  draft?: string;
}

/** 규칙 작성기의 값: 간단 폼과 (펼쳤으면) 조건 빌더 */
export interface RuleValue {
  form: RuleForm;
  builder: BuilderState | null;
}

/** 받은 조건이 간단 폼으로 고칠 수 없는지(조건 트리, 하드웨어 조건 — 계획 82-6) */
function wantsBuilder(c: AlertCondition): boolean {
  return isTree(c) || needsBuilder(c as Leaf);
}

/** 규칙에서 값으로(고치기·비슷하게) */
export function ruleValueOf(rule: AlertRule): RuleValue {
  const c = rule.spec.condition;
  return wantsBuilder(c)
    ? {
        form: { ...ruleFormOf(rule), kind: isTree(c) ? c.kind : "all" },
        builder: builderOf(rootOf(c)),
      }
    : { form: ruleFormOf(rule), builder: null };
}

/** 작성기를 열 때의 값(고치기, 새로 만들기, 미리 채운 새로 만들기 — 식을 못 읽으면 빈 편집기와 그 오류) */
export function initialState(
  rule: AlertRule | null,
  prefill: RulePrefill | undefined,
): RuleValue & { error: string | null } {
  if (rule) {
    return { ...ruleValueOf(rule), error: null };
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

/** 빌더의 조건과 규칙 지속 시간. 식 보기면 식을 읽는다(틀리면 `ExprError`를 던진다). */
export function treeOf(
  form: RuleForm,
  b: BuilderState,
): { condition: AlertCondition; forSecs: number } {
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

/** 보낼 규칙(빌더면 그 트리). 식이 틀렸으면 `ExprError`를 던진다. */
export function specOf(v: RuleValue): AlertRuleSpec {
  return ruleSpecOf(v.form, v.builder ? treeOf(v.form, v.builder) : undefined);
}

/** 지금 평가(`-preview`)에 보낼 규칙 — 입력이 틀렸거나 맨 위 묶음이 비었으면 없음 */
export function previewSpecOf(v: RuleValue): AlertRuleSpec | null {
  const b = v.builder;
  if (
    b &&
    b.mode === "blocks" &&
    (b.bad.length > 0 || (isGroup(b.root.cond) && b.root.cond.of.length === 0))
  ) {
    return null;
  }
  if (Object.keys(checkRuleForm(v.form, null)).length > 0) {
    return null;
  }
  try {
    return specOf(v);
  } catch {
    // 식 보기의 식이 틀렸다
    return null;
  }
}

/** 간단 모드의 조건 하나를 첫 블록으로 두고 새 조건을 `kind`로 이어 빌더를 편다. */
export function startBuilder(form: RuleForm, kind: GroupKind): RuleValue {
  const first = fromTerm(conditionOf(form));
  const root = groupBlock(kind, [first, defaultLeaf(groupBlock("all", [first]))]);
  // 트리는 상태 규칙이다(이벤트 잎은 "지난 N분 안에"로) — 이벤트 규칙의 숨은 지속 시간은 0으로.
  return {
    form: { ...form, kind: "all", ...(isEvent(form.kind) && { forSecs: "0" }) },
    builder: builderOf(root),
  };
}

/** 하드웨어 조건 하나로 빌더를 편다(카드 하나 — 간단 폼에는 칸이 없다) */
export function startHw(form: RuleForm, kind: LeafKind): RuleValue {
  return {
    form: { ...form, kind: "all", forSecs: "0" },
    builder: builderOf(groupBlock("all", [leafBlock(leafOfKind(kind))])),
  };
}

/** 빌더가 바꾼 트리. 맨 위에 하나만 남으면 그것으로 — 잎이면 간단 모드로 돌아간다(지속 시간은 규칙에 더함). */
export function applyRoot(v: RuleValue, next: Block): RuleValue {
  let form = v.form;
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
      form = { ...form, forSecs: forSecs(only.forSecs) };
      root = { ...only, forSecs: 0 };
    } else if (
      !isGroup(only.cond) &&
      !only.not &&
      only.within === undefined &&
      !needsBuilder(only.cond)
    ) {
      return {
        form: { ...form, ...conditionFields(only.cond), forSecs: forSecs(only.forSecs) },
        builder: null,
      };
    } else if (!isGroup(only.cond) && only.forSecs > 0) {
      // 카드 하나에는 지속 시간 칸이 없다(규칙 칸 하나) — 카드의 것을 규칙에 옮긴다.
      form = { ...form, forSecs: forSecs(only.forSecs) };
      root = update(root, only.id, (b) => ({ ...b, forSecs: 0 }));
    }
  }
  return { form, builder: v.builder ? { ...v.builder, root, server: null } : v.builder };
}
