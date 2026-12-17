// API 토큰 만료 고르기(계획 122): 없음·30일·90일·1년·날짜 직접. 기본 90일. "없음"은 클러스터 정책이 허락할 때만, 정책 최대
// 기한보다 긴 고르기는 빼고 보인다(서버가 다시 확인한다 — 400 `token_expiry_too_long`·`token_expiry_required`). 토큰 만들기 카드와
// 원격 연결의 "아이디·암호로 토큰 받기"가 함께 쓴다.
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";

export type TokenPolicy = components["schemas"]["ApiTokenPolicy"];
export type ExpiryChoice = "none" | "30" | "90" | "365" | "date";

export interface Expiry {
  choice: ExpiryChoice;
  /** `date`일 때 그날(YYYY-MM-DD, 그날 끝까지) */
  date: string;
}

const DAY = 86_400;
const PRESETS = ["30", "90", "365"] as const;

/** 정책이 없을 때(옛 서버)의 기본 — 서버 기본과 같다 */
const DEFAULT_POLICY: TokenPolicy = {
  max_days: 365,
  allow_no_expiry: false,
  rotation_max_days: 365,
};

/** 고를 수 있는 것(정책 최대보다 긴 미리 정한 기한·허락하지 않은 "없음"은 뺀다) */
export function expiryChoices(policy: TokenPolicy = DEFAULT_POLICY): ExpiryChoice[] {
  return [
    ...(policy.allow_no_expiry ? (["none"] as const) : []),
    ...PRESETS.filter((d) => Number(d) <= policy.max_days),
    "date",
  ];
}

/** 기본: 90일(정책 최대가 더 짧으면 그 안의 가장 긴 것, 없으면 날짜) */
export function defaultExpiry(policy: TokenPolicy = DEFAULT_POLICY): Expiry {
  const presets = expiryChoices(policy).filter((c) => c !== "none" && c !== "date");
  const choice = presets.includes("90") ? "90" : (presets.at(-1) ?? "date");
  return { choice, date: "" };
}

/** 날짜 칸의 그날 끝(그 지역 시각 23:59:59)의 유닉스 초 */
function dateEnd(date: string): number {
  return Math.floor(new Date(`${date}T23:59:59`).getTime() / 1000);
}

/** 요청에 넣을 만료(`no_expiry` 또는 `expires_at`) */
export function expiryBody(
  e: Expiry,
  now = Date.now(),
): { expires_at?: number; no_expiry?: boolean } {
  switch (e.choice) {
    case "none":
      return { no_expiry: true };
    case "date":
      return { expires_at: dateEnd(e.date) };
    default:
      return { expires_at: Math.floor(now / 1000) + Number(e.choice) * DAY };
  }
}

/** 고른 만료의 문제(문구 키) — 없으면 null */
export function expiryProblem(
  e: Expiry,
  policy: TokenPolicy = DEFAULT_POLICY,
  now = Date.now(),
): string | null {
  if (e.choice !== "date") {
    return null;
  }
  if (!/^\d{4}-\d{2}-\d{2}$/.test(e.date) || Number.isNaN(dateEnd(e.date))) {
    return "tokens.expiry.dateMissing";
  }
  const at = dateEnd(e.date);
  const nowSecs = Math.floor(now / 1000);
  if (at <= nowSecs) {
    return "tokens.expiry.past";
  }
  // 서버는 하루를 더 봐 준다(그날 끝까지)
  if (at > nowSecs + (policy.max_days + 1) * DAY) {
    return "tokens.expiry.tooLong";
  }
  return null;
}

export function ExpiryField({
  id,
  value,
  onChange,
  policy = DEFAULT_POLICY,
}: {
  id: string;
  value: Expiry;
  onChange(value: Expiry): void;
  policy?: TokenPolicy;
}) {
  const { t } = useTranslation();
  const problem = expiryProblem(value, policy);
  return (
    <Field
      id={id}
      label={t("tokens.expires")}
      help={
        policy.allow_no_expiry
          ? t("tokens.expiry.help")
          : t("tokens.expiry.helpRequired", { days: policy.max_days })
      }
      error={problem ?? undefined}
      errorValues={{ days: String(policy.max_days) }}
    >
      {(a11y) => (
        <div className="flex flex-wrap gap-2">
          <NativeSelect
            id={id}
            value={value.choice}
            onChange={(e) => onChange({ ...value, choice: e.target.value as ExpiryChoice })}
            {...a11y}
          >
            {expiryChoices(policy).map((c) => (
              <NativeSelectOption key={c} value={c}>
                {t(`tokens.expiry.choice.${c}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          {value.choice === "date" && (
            <Input
              type="date"
              aria-label={t("tokens.expiry.date")}
              className="w-auto"
              value={value.date}
              onChange={(e) => onChange({ ...value, date: e.target.value })}
            />
          )}
        </div>
      )}
    </Field>
  );
}
