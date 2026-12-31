// 승인형 AI 운영(계획 204 `ai-remediation`)의 질의와 순수 함수. watch에 넣지 않은 종류라 주기적으로 다시 읽는다.
import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { AiProposal } from "@/assistant/api";
import type { StatusTone } from "@/components/StatusChip";
import { validName } from "@/vms/form";

type Schemas = components["schemas"];
export type Policy = Schemas["Resource_RemediationPolicySpec_RemediationPolicyStatus"];
export type PolicySpec = Schemas["RemediationPolicySpec"];
export type Remediation = Schemas["Resource_RemediationSpec_RemediationStatus"];
export type Preview = Schemas["RemediationPreview"];
export type State = Schemas["RemediationState"];
export type Action = Schemas["RemediationAction"];
export type Language = Schemas["RemediationLanguage"];
export type Severity = Schemas["Severity"];

/** 노드의 기능(서버 `node::AI_REMEDIATION`) */
export const AI_REMEDIATION = "ai-remediation";
export const REMEDIATION_KEY = ["remediations"] as const;
const DAY = 86_400;

export function useRemediations() {
  return useQuery({
    queryKey: [...REMEDIATION_KEY, "list"],
    queryFn: () => call(api.GET("/remediations")),
    select: (list) => list.items,
    refetchInterval: 5_000,
  });
}

/** 하나를 근거까지. 목록에는 근거와, 끝난 것의 요청 본문이 없다. */
export function useRemediation(id: string) {
  return useQuery({
    queryKey: [...REMEDIATION_KEY, "one", id],
    queryFn: () => call(api.GET("/remediations/{key}", { params: { path: { key: id } } })),
    refetchInterval: 5_000,
  });
}

export function usePolicies(enabled: boolean) {
  return useQuery({
    queryKey: [...REMEDIATION_KEY, "policies"],
    queryFn: () => call(api.GET("/remediation-policies")),
    select: (list) => list.items,
    enabled,
  });
}

export const isOpen = (r: Remediation) => r.status.closed_at === undefined;

export const STATE_TONE: Record<State, StatusTone> = {
  investigating: "info",
  proposed: "warning",
  applying: "info",
  verifying: "info",
  resolved: "success",
  unresolved: "danger",
  failed: "danger",
  "no-action": "neutral",
  rejected: "neutral",
  expired: "neutral",
  cleared: "neutral",
};

/** 기다리거나 도는 상태 */
export const BUSY: ReadonlySet<State> = new Set(["investigating", "applying", "verifying"]);

/** 위험이 작은 것부터(서버 `RemediationAction`). 앞의 넷이 기본값이다. */
export const ACTIONS: readonly Action[] = [
  "vm-start",
  "vm-reboot",
  "vm-migrate",
  "history-restore",
  "vm-shutdown",
  "vm-stop",
  "node-drain",
  "apply",
];
const DEFAULT_ACTIONS = ACTIONS.slice(0, 4);

/** 설정을 바꾸는 조치면 경보가 그대로일 때 되돌리기를 권한다(서버 `changes_settings`). */
export const changesSettings = (r: Remediation) =>
  ["history-restore", "apply"].includes(r.status.proposal?.action ?? "");

/** 도우미의 제안 카드가 그리는 꼴로. 미리 보기는 지금 보는 사람의 권한으로 서버가 계산한 것이다. */
export function asProposal(r: Remediation, preview?: Preview): AiProposal {
  const p = r.status.proposal!;
  return {
    id: r.name,
    conversation: r.id,
    kind: p.kind,
    state: "pending",
    request: p.request,
    target: p.target,
    action: p.action.startsWith("vm-") ? p.action.slice(3) : undefined,
    preview: preview?.preview,
    blocked: preview?.blocked ?? false,
    preview_hash: preview?.preview_hash ?? "",
    warnings: preview?.warnings ?? [],
    created: p.at * 1000,
    expires: p.at * 1000 + DAY * 1000,
  };
}

// ---- 서버의 까닭(영어 한 줄) ----

const REASONS: Record<string, string> = {
  "the policy does not allow the proposed action": "notAllowed",
  "the proposed change is too large to review here": "tooLarge",
  "the model gave no answer": "noAnswer",
  "the model declined to investigate this": "declined",
  "the model stopped before finishing its answer": "cutOff",
  "the node that investigates did not finish": "stuck",
  "the policy was turned off or deleted": "policyOff",
  "applying started but no result was recorded; check the task list": "unknownOutcome",
  "the alert cleared before approval": "cleared",
  "nobody decided within 24 hours": "expired",
  "the node that evaluates the alert did not answer": "noNode",
  "the alert is still firing after the action": "stillFiring",
};

/** 서버의 까닭을 화면 언어로. 모르는 글(실패한 Task의 까닭, 거절한 사람의 메모)은 그대로 둔다. */
export function reasonText(t: TFunction, text: string): string {
  const task = /^the task failed: (.*)$/s.exec(text);
  if (task) {
    return t("remediation.reason.taskFailed", { error: task[1] });
  }
  return REASONS[text] ? t(`remediation.reason.${REASONS[text]}`) : text;
}

// ---- 정책 ----

/** 정책이 최근 30일에 낸 제안과 그 결과 */
export function track(policy: Policy, all: readonly Remediation[], now: number) {
  const mine = all.filter((r) => r.spec.policy === policy.id && r.spec.opened > now - 30 * DAY);
  return {
    proposed: mine.filter((r) => r.status.proposal).length,
    applied: mine.filter((r) => r.status.applied_at).length,
    resolved: mine.filter((r) => r.status.state === "resolved").length,
  };
}

export interface PolicyForm {
  name: string;
  enabled: boolean;
  account: string;
  rules: string[];
  minSeverity: Severity;
  actions: Action[];
  approvals: string;
  verifyMinutes: string;
  maxPerHour: string;
  language: Language;
}

export function newForm(language: Language): PolicyForm {
  return {
    name: "",
    enabled: false,
    account: "",
    rules: [],
    minSeverity: "warning",
    actions: [...DEFAULT_ACTIONS],
    approvals: "1",
    verifyMinutes: "10",
    maxPerHour: "4",
    language,
  };
}

export function formOf({ name, spec }: Policy): PolicyForm {
  return {
    name,
    enabled: spec.enabled ?? false,
    account: spec.account,
    rules: spec.rules ?? [],
    minSeverity: spec.min_severity ?? "warning",
    actions: spec.actions ?? [...DEFAULT_ACTIONS],
    approvals: String(spec.approvals ?? 1),
    verifyMinutes: String(spec.verify_minutes ?? 10),
    maxPerHour: String(spec.max_per_hour ?? 4),
    language: spec.language ?? "ko",
  };
}

const within = (text: string, min: number, max: number) =>
  /^\d+$/.test(text.trim()) && Number(text) >= min && Number(text) <= max;

/** 서버와 같은 검사. 값은 번역 키다. `taken`은 다른 정책의 이름이고 고치기면 null */
export function checkForm(f: PolicyForm, taken: readonly string[] | null): Record<string, string> {
  const found: Record<string, string> = {};
  if (taken && !validName(f.name)) {
    found.name = "forms.name";
  } else if (taken?.includes(f.name)) {
    found.name = "remediation.errors.exists";
  }
  if (!f.account) {
    found.account = "remediation.errors.account";
  }
  if (f.actions.length === 0) {
    found.actions = "remediation.errors.actions";
  }
  if (!within(f.verifyMinutes, 5, 120)) {
    found.verifyMinutes = "remediation.errors.verifyMinutes";
  }
  if (!within(f.maxPerHour, 1, 20)) {
    found.maxPerHour = "remediation.errors.maxPerHour";
  }
  return found;
}

export function specOf(f: PolicyForm): PolicySpec {
  return {
    enabled: f.enabled,
    account: f.account,
    rules: f.rules,
    min_severity: f.minSeverity,
    actions: ACTIONS.filter((a) => f.actions.includes(a)),
    approvals: Number(f.approvals),
    verify_minutes: Number(f.verifyMinutes),
    max_per_hour: Number(f.maxPerHour),
    language: f.language,
  };
}
