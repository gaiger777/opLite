import { SDN_DEFAULTS } from "@/alerts/rules";
import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { TASK_LABELS } from "@/tasks/target";
import { prefKeys, readPref, readUserPref, removePref, writeUserPref } from "@/lib/prefs";
import { kindName, type Tf } from "@/rules/describe";
import type { LeafKind } from "@/rules/tree";

/**
 * "지금 볼 것"(계획 110-2): 홈 맨 위 한 목록에 손볼 것을 급한 순으로 모은다. 여기는 화면 없는 판단(묶기·순서·미루기)만 둔다.
 */
/** "지금 처리할 것" 제목의 id(머리 배지가 스크롤해 초점을 옮긴다) */
export const ATTENTION_ID = "home-attention";

export type AttentionTone = "danger" | "warning" | "todo" | "info";

const TONE_ORDER: Record<AttentionTone, number> = { danger: 0, warning: 1, todo: 2, info: 3 };

export interface AttentionItem {
  /** 미루기 기억의 키. 같은 일이 새로 생기면 바뀌게 짓는다(실패 작업은 마지막 작업 id까지). */
  id: string;
  tone: AttentionTone;
  title: string;
  reason?: string;
  action?: { label: string; to: string };
  /** 영향(같은 급 안의 순서): 0 클러스터·쿼럼·데이터, 1 여러 대상, 2 하나(없으면 2) */
  impact?: 0 | 1 | 2;
  /** 생긴 때(ms) — 같은 급·영향이면 최근 것이 위 */
  at: number;
  /** "나중에"로 미룰 수 있는지(경보는 경보 규칙이 다룬다) */
  snoozable: boolean;
  /** 화면 시험·사진이 찾는 표식(`data-attention-kind`) */
  kind: "alert" | "task" | "setup" | "subscription" | "health";
}

/** 급한 순 → 영향이 넓은 순 → 최근 것이 위(설계 115 §1 우선순위) */
export function orderItems(items: readonly AttentionItem[]): AttentionItem[] {
  return [...items].sort(
    (a, b) =>
      TONE_ORDER[a.tone] - TONE_ORDER[b.tone] || (a.impact ?? 2) - (b.impact ?? 2) || b.at - a.at,
  );
}

/** 짧은 원인의 최대 길이 */
const REASON_MAX = 80;
const PATH = /(^|\s)\/\S+/g;
const UUID = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi;

/**
 * 원문 오류의 짧은 원인(한 줄): 마지막 줄에서 경로·UUID를 빼고 `:`로 나눈 마지막 절. 마지막 절이 한 낱말이거나("timeout") 수로
 * 시작하면("1024 required.") 앞 절과 함께. 최대 80자(넘으면 "…"). 원문 전체는 상세(작업 서랍)에 있다.
 */
export function shortReason(raw: string): string {
  const line =
    raw
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean)
      .at(-1) ?? "";
  const clauses = line
    .replace(PATH, " ")
    .replace(UUID, "")
    .split(/:\s+|:$/)
    .map((c) => c.replace(/\s+/g, " ").trim())
    .filter(Boolean);
  const last = clauses.at(-1) ?? "";
  const prev = clauses.at(-2);
  const text = prev && (!last.includes(" ") || /^\d/.test(last)) ? `${prev}: ${last}` : last;
  return text.length > REASON_MAX ? `${text.slice(0, REASON_MAX - 1).trimEnd()}…` : text;
}

/** 새 VM을 만드는 작업 — 대상 VM이 목록에 없어도 지워진 것이 아니다 */
const CREATES_VM = new Set([
  "backup-restore",
  "backup-live-restore",
  "container-create",
  "vm-import",
  "vm-clone",
]);

/**
 * 대상이 이미 지워진 실패 작업인지: 원문이 "… was deleted"이거나, VM 작업인데 그 VM이 목록에 없다(`vms`를 아직 못 읽었으면
 * 모른다 — 거짓). 지금 할 일이 없으므로 "지금 처리할 것"에서 빼고 "지난 24시간"에만 둔다.
 */
export function targetGone(task: Task, vms: ReadonlySet<string> | undefined): boolean {
  if (/\bwas deleted\b/i.test(task.status.error ?? "")) return true;
  if (!vms || CREATES_VM.has(task.spec.op.kind)) return false;
  return task.labels?.[TASK_LABELS.targetKind] === "vm" && !vms.has(task.spec.target);
}

/** 지난 하루 */
export const FAILURE_WINDOW_MS = 24 * 60 * 60 * 1000;

export interface FailureGroup {
  key: string;
  latest: Task;
  count: number;
}

/**
 * 지난 `windowMs` 안의 실패 작업을 같은 일(`keyOf` — 작업 종류 + 대상)끼리 한 줄로 묶는다. 같은 일이 그 뒤에 성공했으면 손볼
 * 것이 아니므로 뺀다. 최근 실패 순.
 */
export function groupFailures(
  tasks: readonly Task[],
  now: number,
  keyOf: (task: Task) => string,
  windowMs = FAILURE_WINDOW_MS,
): FailureGroup[] {
  const groups = new Map<string, FailureGroup>();
  // 최근 것부터 본다(id가 UUIDv7이라 문자열 순서가 시간 순서)
  const recent = [...tasks]
    .filter((task) => now - uuidTime(task.id).getTime() <= windowMs)
    .sort((a, b) => (a.id < b.id ? 1 : -1));
  const settled = new Set<string>();
  for (const task of recent) {
    const key = keyOf(task);
    if (task.status.state === "succeeded") {
      // 이 성공보다 앞선 실패는 이미 풀렸다
      if (!groups.has(key)) {
        settled.add(key);
      }
      continue;
    }
    if (task.status.state !== "failed" || settled.has(key)) {
      continue;
    }
    const group = groups.get(key);
    if (group) {
      group.count += 1;
    } else {
      groups.set(key, { key, latest: task, count: 1 });
    }
  }
  return [...groups.values()];
}

/** 같은 종류·같은 원인의 실패 묶음(대상 여럿일 수 있다) */
export interface FailureBundle {
  key: string;
  /** 대상별 묶음(최근 것부터) */
  groups: FailureGroup[];
  latest: Task;
  /** 실패 수 합 */
  count: number;
  /** 대상 수 */
  targets: number;
}

/**
 * 대상별 실패 묶음(`groupFailures`)을 같은 작업 종류·같은 짧은 원인(`causeOf`)끼리 다시 묶는다("볼륨 만들기 실패 2건"). 최근 실패 순.
 */
export function bundleFailures(
  groups: readonly FailureGroup[],
  causeOf: (task: Task) => string,
): FailureBundle[] {
  const bundles = new Map<string, FailureBundle>();
  const newest = [...groups].sort((a, b) => (a.latest.id < b.latest.id ? 1 : -1));
  for (const group of newest) {
    const key = `${group.latest.spec.op.kind}|${causeOf(group.latest)}`;
    const bundle = bundles.get(key);
    if (bundle) {
      bundle.groups.push(group);
      bundle.count += group.count;
      bundle.targets += 1;
    } else {
      bundles.set(key, {
        key,
        groups: [group],
        latest: group.latest,
        count: group.count,
        targets: 1,
      });
    }
  }
  return [...bundles.values()];
}

/** "나중에" 한 번에 미루는 기간 */
export const SNOOZE_MS = 7 * 24 * 60 * 60 * 1000;

const snoozeKey = (id: string) => `attention.snooze.${id}`;

export function isSnoozed(user: string, id: string, now: number): boolean {
  return Number(readUserPref(user, snoozeKey(id)) ?? 0) > now;
}

export function snooze(user: string, id: string, now: number) {
  // 지난 미룸은 지운다(경보마다 하나라 그대로 두면 끝없이 쌓인다).
  for (const key of prefKeys(`${user}.${snoozeKey("")}`)) {
    if (Number(readPref(key) ?? 0) <= now) {
      removePref(key);
    }
  }
  writeUserPref(user, snoozeKey(id), String(now + SNOOZE_MS));
}

/** 경보 줄을 만드는 데 쓰는 경보 칸(`AlertView`의 일부) */
export interface AlertLike {
  rule: string;
  rule_name: string;
  condition: string;
  value?: number;
  since: number;
}

/**
 * 기본 안전 규칙(`default-…` — 리더가 깐 규칙)인지: 규칙 이름 대신 조건 종류의 말로 보인다(계획 120 §5 — "default-capacity-runway"는
 * 읽히지 않는다).
 */
export function isDefaultRule(alert: Pick<AlertLike, "rule_name">): boolean {
  return alert.rule_name.startsWith("default-");
}

/**
 * 경보 줄의 규칙 이름: 기본 안전 규칙과 "SDN 경보 켜기"가 만든 규칙은 규칙 화면과 같은 조건 종류의 말(`kindName`), 아니면 규칙 이름. 조건을 모르면(보낸 알림
 * 기록) 기본 규칙 이름에서 읽는다 — 리더가 `default-<조건>`(`_` → `-`)으로 짓는다(서버 `default_safety_rules`).
 */
export function alertRuleTitle(t: Tf, ruleName: string, condition?: string): string {
  const sdn = SDN_DEFAULTS.find((r) => r.name === ruleName);
  // 이름이 같아도 조건을 바꾼 규칙이면 제 이름으로
  if (sdn && (condition ?? sdn.kind) === sdn.kind) return kindName(t, sdn.kind as LeafKind);
  if (!isDefaultRule({ rule_name: ruleName })) return ruleName;
  const kind = condition ?? ruleName.slice("default-".length).replaceAll("-", "_");
  return kindName(t, kind as LeafKind);
}

/**
 * 같은 규칙의 경보를 한 묶음으로(계획 120 §5 — "용량 가득 예상 2곳"). 묶음 안은 들어온 순서 그대로, 묶음은 첫 경보가 나온 순서.
 */
export function groupAlerts<A extends AlertLike>(alerts: readonly A[]): A[][] {
  const byRule = new Map<string, A[]>();
  for (const a of alerts) {
    const list = byRule.get(a.rule);
    if (list) list.push(a);
    else byRule.set(a.rule, [a]);
  }
  return [...byRule.values()];
}

/** 용량 가득 예상의 남은 날(값이 있을 때만 — 노드가 판단한 값, 화면은 셈하지 않는다) */
export function runwayDays(alert: AlertLike): number | undefined {
  return alert.condition === "capacity_runway" && alert.value !== undefined
    ? Math.max(0, Math.round(alert.value))
    : undefined;
}
