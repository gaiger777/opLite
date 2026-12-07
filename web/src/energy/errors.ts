import type { TFunction } from "i18next";

import { ApiError } from "@/api/client";
import { refusalOf } from "@/energy/model";
import { codeMessage, errorMessage } from "@/i18n/errors";

/** 전원 관리 오류: 거절(409 `dpm_refused`)은 규칙 글 + 서버 까닭, 그 밖은 `energy.errors.<code>` 또는 공통 문구 */
export function energyError(t: TFunction, err: unknown): string {
  if (err instanceof ApiError) {
    const code = err.code === "dpm_refused" ? refusalOf(err.details) : undefined;
    if (code) {
      const detail = (err.details as { detail?: string }).detail;
      return `${t(`energy.refusal.${code}`)}${detail ? ` — ${detail}` : ""}`;
    }
    return codeMessage(t, err.code, err.message, "energy.errors");
  }
  return errorMessage(t, err);
}
