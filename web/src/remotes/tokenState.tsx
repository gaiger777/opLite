// 원격 연결 토큰의 경고(계획 122): 리더가 원격의 whoami로 적은 상태(`status.token`)에서 — 곧 끝나는데 자동 교체가 안 되면(교체할
// 수 없는 토큰·교체 실패) 남은 날, 자동 교체 최대 기간이 30일 안이면 그 날, 이미 지났으면 만료. 서버 경보
// `remote_token_expiring`과 같은 기준이다(14일·30일). 자동 교체가 잘 되는 토큰은 아무것도 보이지 않는다.
import type { TFunction } from "i18next";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

import { StatusChip } from "@/components/StatusChip";
import type { RemoteView } from "@/remotes/remotes";

const DAY = 86_400;
/** 교체가 안 되는 토큰을 알리는 남은 날(서버 경보 기본과 같다) */
export const EXPIRY_WARN_DAYS = 14;
/** 자동 교체 최대 기간을 알리는 남은 날(서버 `ROTATION_END_WARN_SECS`) */
export const ROTATION_END_WARN_DAYS = 30;

export type TokenProblem =
  | { kind: "expired" }
  | { kind: "expiring"; days: number; error?: string }
  | { kind: "rotationEnding"; days: number };

/** 경고할 것(없으면 null) */
export function tokenProblem(
  remote: Pick<RemoteView, "status">,
  now = Date.now(),
): TokenProblem | null {
  const tok = remote.status.token;
  if (!tok) {
    return null;
  }
  const secs = Math.floor(now / 1000);
  const left = (at: number) => Math.max(0, Math.ceil((at - secs) / DAY));
  if (tok.expires_at != null && tok.expires_at <= secs) {
    return { kind: "expired" };
  }
  const stuck = !tok.rotatable || tok.error != null;
  if (stuck && tok.expires_at != null && tok.expires_at - secs <= EXPIRY_WARN_DAYS * DAY) {
    return { kind: "expiring", days: left(tok.expires_at), error: tok.error ?? undefined };
  }
  if (tok.rotation_ends_at != null && tok.rotation_ends_at - secs <= ROTATION_END_WARN_DAYS * DAY) {
    return { kind: "rotationEnding", days: left(tok.rotation_ends_at) };
  }
  return null;
}

/** 무엇이 문제이고 무엇을 하면 되는지 */
const problemText = (t: TFunction, p: TokenProblem) =>
  p.kind === "expired"
    ? t("remotes.tokenState.expired")
    : p.kind === "expiring"
      ? t("remotes.tokenState.expiring", { count: p.days })
      : t("remotes.tokenState.rotationEnding", { count: p.days });

/** 목록의 작은 칩 */
export function TokenChip({ remote }: { remote: Pick<RemoteView, "status"> }) {
  const { t } = useTranslation();
  const p = tokenProblem(remote);
  if (!p) {
    return null;
  }
  return (
    <StatusChip
      tone={p.kind === "expired" ? "danger" : "warning"}
      icon={TriangleAlert}
      hint={problemText(t, p)}
    >
      {p.kind === "expired"
        ? t("remotes.tokenState.expiredChip")
        : p.kind === "expiring"
          ? t("remotes.tokenState.expiringChip", { count: p.days })
          : t("remotes.tokenState.rotationEndingChip", { count: p.days })}
    </StatusChip>
  );
}

/** 카드·고치기 대화상자의 띠: 무엇이 문제이고 무엇을 하면 되는지 */
export function TokenWarning({ remote }: { remote: Pick<RemoteView, "status"> }) {
  const { t } = useTranslation();
  const p = tokenProblem(remote);
  if (!p) {
    return null;
  }
  const text = problemText(t, p);
  return (
    <div
      role="status"
      className={
        p.kind === "expired"
          ? "rounded-md bg-danger-soft px-3 py-2 text-sm text-danger-fg"
          : "rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg"
      }
    >
      <p>{text}</p>
      {p.kind === "expiring" && p.error && (
        <p className="mt-1 text-xs opacity-80">{t("remotes.tokenState.why", { error: p.error })}</p>
      )}
    </div>
  );
}
