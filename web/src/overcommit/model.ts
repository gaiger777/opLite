// 오버커밋률(계획 86): 웹이 함께 쓰는 값·셈. 서버 `orbivisor-types/src/overcommit.rs`의 상수와 같다(설계 §4.2). 설정 섹션·노드
// 배율 대화상자(늦게 읽음)와 홈·노드 카드·용량 화면(문구만)이 쓴다 — 그리기는 없다.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { readPref, readUserPref, writePref, writeUserPref } from "@/lib/prefs";

type Schemas = components["schemas"];
export type NodeLimits = Schemas["NodeLimits"];
export type LimitTotals = Schemas["LimitTotals"];
export type OvercommitSettings = Schemas["OvercommitSettings"];
export type OvercommitPreview = Schemas["OvercommitPreview"];
export type OvercommitPreviewRequest = Schemas["OvercommitPreviewRequest"];
export type MemoryRiskAck = Schemas["MemoryRiskAck"];

/** 모든 노드가 알아야 설정을 쓰는 기능(서버 `node::OVERCOMMIT`) */
export const OVERCOMMIT_FEATURE = "overcommit";

export interface PctRange {
  min: number;
  max: number;
  default: number;
  /** 입력 칸의 한 걸음(%) */
  step: number;
}

/** CPU: 공유 스레드 하나에 내주는 vCPU(%, ×1.0–×16.0, 기본 ×4.0) */
export const CPU_PCT: PctRange = { min: 100, max: 1600, default: 400, step: 50 };
/** 메모리: 보통 메모리(hugepages 뺀 것) 대비(%, ×0.5–×1.5, 기본 ×1.0) — ×1.0 초과는 위험 확인 */
export const MEMORY_PCT: PctRange = { min: 50, max: 150, default: 100, step: 10 };

/** % → 배수 글: 400 → "4.0", 125 → "1.25" (소수 첫째 자리까지, 더 있으면 둘째 자리까지) */
export function ratioText(pct: number): string {
  return (pct / 100).toFixed(pct % 10 === 0 ? 1 : 2);
}

/** 배수 글 → %(정수). 숫자가 아니거나 소수 셋째 자리가 있거나 범위 밖이면 null */
export function parseRatio(text: string, range: PctRange): number | null {
  const s = text.trim();
  if (!/^\d+(\.\d{1,2})?$/.test(s)) {
    return null;
  }
  const pct = Math.round(Number(s) * 100);
  return pct >= range.min && pct <= range.max ? pct : null;
}

/** 모든 노드가 기능 `overcommit`을 안다(아니면 설정 섹션·노드 배율을 숨긴다 — 옛 서버) */
export function supportsOvercommit(nodes: readonly Node[] | undefined): boolean {
  return (
    !!nodes &&
    nodes.length > 0 &&
    nodes.every((n) => (n.status.features ?? []).includes(OVERCOMMIT_FEATURE))
  );
}

/**
 * 이 설정(과 노드 덮어쓰기)에서 가장 큰 메모리 %와 그것에 위험 확인이 더 필요한지(서버 §4.3과 같은 판단: ×1.0을 넘는데 지금
 * 확인이 없거나 확인한 최대보다 크다). `known`(노드 id)을 주면 지운 노드에 남은 덮어쓰기는 세지 않는다 — 서버도 걷어 낸다.
 */
export function memoryRisk(
  memoryPct: number,
  nodes: OvercommitSettings["nodes"] | undefined,
  ack: MemoryRiskAck | undefined,
  known?: readonly string[],
): { max: number; needsAck: boolean } {
  const overrides = Object.entries(nodes ?? {})
    .filter(([id]) => !known || known.includes(id))
    .map(([, n]) => n.memory_pct ?? 0);
  const max = Math.max(memoryPct, ...overrides);
  return { max, needsAck: max > 100 && (!ack || ack.max_pct < max) };
}

/** 권유(`overcommit_suggested`)를 닫았는지 — 사용자마다, 이 브라우저. 설정 화면과 홈이 같은 열쇠를 쓴다. */
export const NUDGE_KEY = "overcommit.nudge";

export function useNudge(suggested: boolean | undefined) {
  const user = useOptionalPrincipal()?.user;
  const [dismissed, setDismissed] = useState(
    () => (user ? readUserPref(user, NUDGE_KEY) : readPref(NUDGE_KEY)) === "dismissed",
  );
  return {
    shown: !!suggested && !dismissed,
    dismiss() {
      if (user) {
        writeUserPref(user, NUDGE_KEY, "dismissed");
      } else {
        writePref(NUDGE_KEY, "dismissed");
      }
      setDismissed(true);
    },
  };
}

/** 미리 보기를 묻기 전 기다리는 시간(마지막 입력 뒤) */
export const PREVIEW_DELAY_MS = 400;

/**
 * 제안의 미리 보기(`POST /overcommit/preview` — 쓰지 않음). 입력이 멈춘 뒤 한 번 묻고(`PREVIEW_DELAY_MS`), 묻는 동안 앞 답을
 * 그대로 보인다. `body`가 null이면 묻지 않는다.
 */
export function useOvercommitPreview(body: OvercommitPreviewRequest | null) {
  const api = useApi();
  const key = body === null ? null : JSON.stringify(body);
  const [debounced, setDebounced] = useState(key);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(key), PREVIEW_DELAY_MS);
    return () => clearTimeout(timer);
  }, [key]);
  const query = useQuery({
    queryKey: ["overcommit", "preview", debounced],
    queryFn: ({ signal }) =>
      call(
        api.POST("/overcommit/preview", {
          body: JSON.parse(debounced!) as OvercommitPreviewRequest,
          signal,
        }),
      ),
    enabled: debounced !== null,
    placeholderData: keepPreviousData,
    // 서버는 주체마다 미리 보기 하나만 셈한다(429 `busy` — 앞 요청을 끊어도 서버 셈은 끝까지 돈다): 잠시 뒤 다시 묻는다.
    retry: (count, err) => err instanceof ApiError && err.status === 429 && count < 3,
    retryDelay: 1000,
    staleTime: 10_000,
  });
  return { ...query, waiting: key !== null && (debounced !== key || query.isFetching) };
}
