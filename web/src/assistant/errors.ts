// 도우미의 오류·알림을 사람 말로(계획 84 §8.3). 서버 문구(영어)는 아는 코드면 번역으로 바꾸고, 모르는 코드면 그대로 보인다.
import type { TFunction } from "i18next";

import { ApiError } from "@/api/client";
import i18n from "@/i18n";
import { errorMessage } from "@/i18n/errors";
import { formatTime } from "@/lib/format";

/** 하루 예산이 다시 채워지는 때(다음 UTC 자정) */
export function budgetReset(now: number): Date {
  const d = new Date(now);
  return new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1));
}

/** 오류 코드의 설명. 번역이 없는 코드면 서버 문구다. */
export function explainCode(t: TFunction, code: string, message: string, now = Date.now()): string {
  if (code === "ai_budget") {
    return t("assistant.errors.ai_budget", {
      time: formatTime(budgetReset(now), i18n.language),
    });
  }
  const key = `assistant.errors.${code}`;
  return i18n.exists(key) ? t(key) : message;
}

/** API 오류(질문 보내기·승인·설정 저장)의 설명 */
export function explainError(t: TFunction, error: unknown): string {
  if (error instanceof ApiError && i18n.exists(`assistant.errors.${error.code}`)) {
    return explainCode(t, error.code, error.message);
  }
  return errorMessage(t, error);
}

/** 공급자 쪽 오류(서버 문구에 공급자가 준 까닭이 들어 있을 수 있다 — 관리자에게만 온다) */
export const PROVIDER_CODES = [
  "ai_provider_auth",
  "ai_provider_request",
  "ai_provider_unavailable",
  "ai_response_too_large",
];
