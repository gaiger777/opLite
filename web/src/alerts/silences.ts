import { useQuery } from "@tanstack/react-query";

import type { AlertView } from "@/alerts/alerts";
import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type AlertSilence = Schemas["Resource_AlertSilenceSpec_AlertSilenceStatus"];
export type AlertSilenceSpec = Schemas["AlertSilenceSpec"];

/** 무음 목록의 캐시 키 */
export const SILENCES_KEY = ["alert-silences"] as const;

/** 무음(계획 111-2): 켜짐 먼저, 그다음 예정, 끝남은 늦게 끝난 것부터. 루트 `alert.read`가 읽는다. */
export function useAlertSilences(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: SILENCES_KEY,
    queryFn: () => call(api.GET("/alert-silences")),
    select: (list) => sortSilences(list.items, Date.now()),
    refetchInterval: 30_000,
    enabled,
  });
}

export type SilenceState = "active" | "pending" | "ended";

/** `now`(ms)에 무음이 켜짐·예정·끝남 가운데 무엇인지 */
export function silenceState(spec: AlertSilenceSpec, now: number): SilenceState {
  if (now < spec.starts_at) {
    return "pending";
  }
  return now < spec.ends_at ? "active" : "ended";
}

const ORDER: Record<SilenceState, number> = { active: 0, pending: 1, ended: 2 };

export function sortSilences(items: AlertSilence[], now: number): AlertSilence[] {
  return [...items].sort((a, b) => {
    const sa = silenceState(a.spec, now);
    const sb = silenceState(b.spec, now);
    if (sa !== sb) {
      return ORDER[sa] - ORDER[sb];
    }
    return sa === "ended" ? b.spec.ends_at - a.spec.ends_at : a.spec.ends_at - b.spec.ends_at;
  });
}

/** 길이 고르기(ms) — "직접"은 시간 수를 적는다 */
export const SILENCE_PRESETS = [
  { id: "1h", ms: 3_600_000 },
  { id: "4h", ms: 4 * 3_600_000 },
  { id: "1d", ms: 86_400_000 },
] as const;
/** 서버 상한(30일) */
export const MAX_SILENCE_HOURS = 30 * 24;

/** 무음 대화상자가 채우는 것 */
export interface SilenceDraft {
  name: string;
  /** 비면 모든 규칙 */
  rule?: string;
  subjectKind?: AlertView["subject"]["kind"];
  /** 비면 모든 대상 */
  subject?: string;
  hours: number;
  comment: string;
}

/** 경보 한 줄에서 만드는 무음 — 그 규칙·대상(이름은 규칙-대상, 63자까지) */
export function draftFor(alert: AlertView): SilenceDraft {
  const raw = `${alert.rule_name}-${alert.subject.name}`
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .slice(0, 63)
    .replace(/^-+|-+$/g, "");
  return {
    name: raw || "silence",
    rule: alert.rule_name,
    subjectKind: alert.subject.kind,
    subject: alert.subject.name,
    hours: 1,
    comment: "",
  };
}

/** `POST /alert-silences` 본문 */
export function silenceBody(d: SilenceDraft, now: number) {
  const spec: AlertSilenceSpec = {
    starts_at: now,
    ends_at: now + Math.round(d.hours * 3_600_000),
    comment: d.comment.trim(),
  };
  if (d.rule) {
    spec.rules = [d.rule];
  }
  if (d.subjectKind) {
    spec.subject_kind = d.subjectKind;
  }
  if (d.subject) {
    spec.subjects = [d.subject];
  }
  return { name: d.name, spec };
}

/** 무음이 고르는 것(빈 칸은 모두) — 목록·대화상자의 한 줄 글 */
export function matcherParts(spec: AlertSilenceSpec): string[] {
  return [
    ...(spec.rules ?? []).map((r) => `rule=${r}`),
    ...(spec.subject_kind ? [`kind=${spec.subject_kind}`] : []),
    ...(spec.subjects ?? []).map((s) => `subject=${s}`),
    ...(spec.nodes ?? []).map((n) => `node=${n}`),
  ];
}
