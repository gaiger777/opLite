import { Archive, Bell, Check, HardDrive, Network } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useNotificationTargets } from "@/alerts/alerts";
import { usePermissions } from "@/auth/usePermissions";
import { SETUP_STEPS, type SetupStep } from "@/components/setupMode";
import { Button } from "@/components/ui/button";

export interface GuideStep {
  id: SetupStep;
  done: boolean;
  /** "시작"이 가는 곳: 만들기 대화상자가 있으면 그것을 마법사 모드로 연다(`?create=1&setup=`) */
  to: string;
  /** 이 사용자가 그 단계를 할 수 있는지 */
  allowed: boolean;
}

/** 단계 아이콘(설정 화면 도우미·대시보드 한 줄) */
export const SETUP_ICONS: Record<SetupStep, typeof Check> = {
  pool: HardDrive,
  network: Network,
  backup: Archive,
  notify: Bell,
};

/** 도우미를 숨겼는지의 사용자 설정 키(설정 화면 "숨기기"·대시보드 한 줄 카드가 함께 본다) */
export const GUIDE_KEY = "settings.setupGuide";

/**
 * 처음 설정 도우미의 4단계 판정(설계 §6). 이미 받는 목록으로 판정하고 저장하지 않는다(계획 77 `FirstSteps` 방식). 목록을
 * 다 읽기 전에는 null이다(깜박이지 않게).
 */
export function useSetupSteps(): GuideStep[] | null {
  const perms = usePermissions();
  const pools = useList("storage-pool");
  const networks = useList("network");
  const jobs = useList("backup-job");
  const admin = perms.can("read", "notification-target");
  const targets = useNotificationTargets(admin);
  if (!pools.data || !networks.data || !jobs.data || (admin && !targets.data)) {
    return null;
  }
  const done: Record<SetupStep, boolean> = {
    pool: pools.data.length > 0,
    network: networks.data.length > 0,
    backup: jobs.data.length > 0,
    notify: (targets.data ?? []).length > 0,
  };
  const target: Record<SetupStep, [string, boolean]> = {
    // 풀 만들기는 루트 `cluster.admin`만(계획 62 리뷰 1)
    pool: ["/storage-pools?create=1&setup=pool", perms.has("cluster.admin")],
    network: ["/networks?create=1&setup=network", perms.can("write", "network")],
    backup: ["/backup-jobs?create=1&setup=backup", perms.has("backup.job")],
    notify: ["/settings/notifications?create=1&setup=notify", admin],
  };
  return SETUP_STEPS.map((id) => ({
    id,
    done: done[id],
    to: target[id][0],
    allowed: target[id][1],
  }));
}

/**
 * 설정 화면 위 처음 설정 도우미 카드: 진행 막대 n/4 + 남은 단계 칩(끝난 단계는 체크 줄 하나). 남은 단계의 "시작 →"은 그 화면의 만들기 대화상자를 마법사
 * 모드로 연다(만들면 여기로 돌아온다). "숨기기"는 이 브라우저의 이 사용자에게 기억한다.
 */
export function SetupGuide({
  steps,
  onHide,
  children,
}: {
  steps: GuideStep[];
  onHide(): void;
  /** 단계 위 상태 줄(설정 화면의 SDN 줄 — 계획 92-4. 대시보드가 이 모듈을 받으므로 줄은 설정 화면 조각에 둔다) */
  children?: React.ReactNode;
}) {
  const { t } = useTranslation();
  const done = steps.filter((s) => s.done).length;
  const total = steps.length;
  return (
    <section
      id="setup-guide"
      aria-labelledby="setup-guide-title"
      data-setup-guide
      className="flex flex-col gap-3 rounded-xl bg-[linear-gradient(120deg,var(--brand-soft),var(--card)_60%)] px-4 py-4 shadow-sm ring-1 ring-border sm:px-[18px]"
    >
      <div className="flex items-center gap-2">
        <h2 id="setup-guide-title" className="text-[15px] font-semibold">
          {t("settingsUi.guide.title")}
        </h2>
        <span className="rounded-full bg-brand-soft px-2 py-0.5 text-xs font-semibold text-brand-fg tabular-nums">
          {t("settingsUi.guide.progress", { done, total })}
        </span>
        <span className="flex-1" />
        <Button type="button" variant="ghost" size="sm" onClick={onHide}>
          {t("settingsUi.guide.hide")}
        </Button>
      </div>
      {children}
      <div
        role="progressbar"
        aria-label={t("settingsUi.guide.progressLabel", { done, total })}
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={done}
        className="h-1.5 overflow-hidden rounded-full bg-alloc-track"
      >
        <div className="h-full bg-brand" style={{ width: `${(done / total) * 100}%` }} />
      </div>
      {done === total && <p className="text-sm">{t("settingsUi.guide.allDone")}</p>}
      {done < total && (
        <ol className="grid grid-cols-1 gap-2 text-[13px] sm:grid-cols-2">
          {steps
            .filter((step) => !step.done)
            .map((step) => {
              const Icon = SETUP_ICONS[step.id];
              const name = t(`setupMode.steps.${step.id}`);
              return (
                <li
                  key={step.id}
                  data-step={step.id}
                  className="flex min-h-10 items-center gap-2 rounded-lg border border-dashed bg-card px-2.5 py-2"
                >
                  <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1">{name}</span>
                  {step.allowed && (
                    <Link
                      to={step.to}
                      aria-label={t("settingsUi.guide.startOf", { name })}
                      className="shrink-0 rounded text-[12.5px] font-medium text-brand-fg underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      {t("settingsUi.guide.start")} →
                    </Link>
                  )}
                </li>
              );
            })}
        </ol>
      )}
      {/* 끝난 단계는 체크 줄 하나로 접는다(리뷰 1 중요 3 — 휴대폰에서 첫 화면을 다 차지하지 않게) */}
      {done > 0 && (
        <p
          data-done-steps
          className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground"
        >
          <span className="sr-only">{t("settingsUi.guide.done")}:</span>
          {steps
            .filter((step) => step.done)
            .map((step) => (
              <span key={step.id} data-step={step.id} className="inline-flex items-center gap-1">
                <Check aria-hidden className="size-3.5 text-success" />
                {t(`setupMode.steps.${step.id}`)}
              </span>
            ))}
        </p>
      )}
    </section>
  );
}
