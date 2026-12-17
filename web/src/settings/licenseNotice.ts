import type { LicenseStatus } from "@/api/types";

const DAY_MS = 24 * 60 * 60 * 1000;
/** 끝이나 부족이 이만큼 남으면 미리 알린다(홈 안내·설정의 부족 경고). */
const SOON_MS = 90 * DAY_MS;

/** 이 시각(유닉스 초)이 미리 알릴 만큼 가까운가 — 이미 지난 것도 가깝다. */
export const licenseSoon = (at: number, now: number) => at * 1000 - now <= SOON_MS;

export type LicenseNotice =
  "none" | "invalid" | "expired" | "over_limit" | "blocked" | "expiring" | "shortfall";

/** 홈에 보일 라이선스 안내와 그 문구 값(계획 119). 유효하고 90일 안에 끝나거나 모자라지 않으면 없다. */
export function licenseNotice(
  status: LicenseStatus,
  now: number,
): { notice: LicenseNotice; at?: number; used: number; limit: number } | null {
  const base = { used: status.used, limit: status.entitled };
  if (status.state !== "active") {
    if ((status.state === "over_limit" || status.state === "expired") && status.join_blocked) {
      return { notice: "blocked", ...base };
    }
    return status.state === "expired"
      ? { notice: "expired", at: status.over_since, ...base }
      : { notice: status.state, ...base };
  }
  const soon = (at: number) => licenseSoon(at, now);
  const short = status.shortfalls?.find((s) => soon(s.at));
  if (short) {
    return { notice: "shortfall", at: short.at, used: short.used, limit: short.entitled };
  }
  if (status.ends_at !== undefined && soon(status.ends_at)) {
    return { notice: "expiring", at: status.ends_at, ...base };
  }
  return null;
}
