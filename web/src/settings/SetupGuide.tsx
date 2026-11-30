import { cn } from "cn";
import { Archive, Bell, Check, Clock, HardDrive, Network, Server } from "lucide-react";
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

const ICONS: Record<SetupStep, typeof Check> = {
  cluster: Clock,
  mgmt: Server,
  pool: HardDrive,
  network: Network,
  backup: Archive,
  notify: Bell,
};

/**
 * 처음 설정 도우미의 6단계 판정(설계 §6). 이미 받는 목록으로 판정하고 저장하지 않는다(계획 77 `FirstSteps` 방식). 클러스터
 * 이름·시간대는 아직 서버 설정이 없어(다음 계획) 클러스터가 꾸려졌으면(노드가 있으면) 끝난 것으로 본다. 목록을 다 읽기
 * 전에는 null이다(깜박이지 않게).
 */
export function useSetupSteps(): GuideStep[] | null {
  const perms = usePermissions();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const networks = useList("network");
  const jobs = useList("backup-job");
  const admin = perms.can("read", "notification-target");
  const targets = useNotificationTargets(admin);
  if (!nodes.data || !pools.data || !networks.data || !jobs.data || (admin && !targets.data)) {
    return null;
  }
  const members = nodes.data.filter((n) => !n.spec.witness);
  const done: Record<SetupStep, boolean> = {
    cluster: nodes.data.length > 0,
    mgmt: members.length > 0 && members.every((n) => n.spec.address !== ""),
    pool: pools.data.length > 0,
    network: networks.data.length > 0,
    backup: jobs.data.length > 0,
    notify: (targets.data ?? []).length > 0,
  };
  const target: Record<SetupStep, [string, boolean]> = {
    cluster: ["/cluster", perms.reads("node")],
    mgmt: ["/nodes", perms.reads("node")],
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
 * 설정 화면 위 처음 설정 도우미 카드: 진행 막대 n/6 + 단계 칩. 남은 단계의 "시작 →"은 그 화면의 만들기 대화상자를 마법사
 * 모드로 연다(만들면 여기로 돌아온다). "숨기기"는 이 브라우저의 이 사용자에게 기억한다.
 */
export function SetupGuide({ steps, onHide }: { steps: GuideStep[]; onHide(): void }) {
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
      <ol className="grid grid-cols-1 gap-2 text-[13px] sm:grid-cols-3">
        {steps.map((step) => {
          const Icon = step.done ? Check : ICONS[step.id];
          const name = t(`setupMode.steps.${step.id}`);
          return (
            <li
              key={step.id}
              data-step={step.id}
              className={cn(
                "flex min-h-10 items-center gap-2 rounded-lg border bg-card px-2.5 py-2",
                !step.done && "border-dashed",
              )}
            >
              <Icon
                aria-hidden
                className={cn(
                  "size-4 shrink-0",
                  step.done ? "text-success" : "text-muted-foreground",
                )}
              />
              <span className="min-w-0 flex-1">{name}</span>
              {step.done ? (
                <span className="sr-only">{t("settingsUi.guide.done")}</span>
              ) : (
                step.allowed && (
                  <Link
                    to={step.to}
                    aria-label={t("settingsUi.guide.startOf", { name })}
                    className="shrink-0 rounded text-[12.5px] font-medium text-brand-fg underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {t("settingsUi.guide.start")} →
                  </Link>
                )
              )}
            </li>
          );
        })}
      </ol>
    </section>
  );
}
