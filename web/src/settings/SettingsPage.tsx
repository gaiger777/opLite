import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Navigate, useLocation, useSearchParams } from "react-router";

import { useList, useSettings } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { CA_LOCK_FEATURE, ClusterCaSection } from "@/settings/ClusterCaSection";
import { CLUSTER_RENAME_FEATURE, ClusterNameSection } from "@/settings/ClusterNameSection";
import { SEALED_SECRETS_FEATURE, StoredSecretsSection } from "@/settings/StoredSecretsSection";
import { CpuSettingsSection } from "@/cpu/CpuSettingsSection";
import { clusterHas, DPM_FEATURE, POWER_FEATURE } from "@/energy/model";
import { loadEnergyStrings } from "@/energy/strings";
import { readPref, readUserPref, writePref, writeUserPref } from "@/lib/prefs";
import { EXEC_WATCH_FEATURE, trustCapable } from "@/nodes/trust";
import { ClusterUpgradeSection } from "@/settings/ClusterUpgradeSection";
import { SaveBar, SettingsDraftProvider } from "@/settings/draft";
import { HaSection } from "@/settings/HaSection";
import { AUDIT_HARDENING_FEATURE, AuditSection } from "@/settings/AuditSection";
import { HostTrustSection } from "@/settings/HostTrustSection";
import { PDU_FEATURE } from "@/settings/pdu";
import { PduSection } from "@/settings/PduSection";
import { LOCKDOWN_FEATURE, LockdownSection } from "@/settings/LockdownSection";
import { MigrationSection } from "@/settings/MigrationSection";
import { MemoryReclaimSection } from "@/settings/MemoryReclaimSection";
import { OvercommitSection } from "@/settings/OvercommitSection";
import { PrometheusSection } from "@/settings/PrometheusSection";
import { revealSetting, SettingsSearch } from "@/settings/SettingsSearch";
import { GUIDE_KEY, SetupGuide, useSetupSteps } from "@/settings/SetupGuide";
import { SdnLine } from "@/settings/SetupSdnLine";
import { StateBackupSection } from "@/settings/StateBackupSection";
import { TelemetrySection } from "@/settings/TelemetrySection";
import { UpdatesSection } from "@/settings/UpdatesSection";
import { VotersSection } from "@/settings/VotersSection";

/**
 * 처음 설정 도우미를 숨겼는지(사용자별, 이 브라우저). `?guide=1`(팔레트 "처음 설정 도우미 다시 보기")로 들어오면 숨긴
 * 것을 풀고 모두 끝났어도 보인다.
 */
function useGuide() {
  const user = useOptionalPrincipal()?.user;
  const [params, setParams] = useSearchParams();
  const wanted = params.get("guide") === "1";
  const [hidden, setHidden] = useState(
    () => (user ? readUserPref(user, GUIDE_KEY) : readPref(GUIDE_KEY)) === "hidden",
  );
  // 모두 끝나도 "다시 보기"로 연 것은 보인다.
  const [reopened, setReopened] = useState(false);
  const write = (value: string) =>
    user ? writeUserPref(user, GUIDE_KEY, value) : writePref(GUIDE_KEY, value);
  useEffect(() => {
    if (wanted) {
      if (user) {
        writeUserPref(user, GUIDE_KEY, "shown");
      } else {
        writePref(GUIDE_KEY, "shown");
      }
    }
  }, [wanted, user]);
  return {
    hidden: hidden && !wanted,
    reopened: reopened || wanted,
    show() {
      write("shown");
      setHidden(false);
      setReopened(true);
    },
    hide() {
      write("hidden");
      setHidden(true);
      setReopened(false);
      if (wanted) {
        setParams(
          (p) => {
            p.delete("guide");
            return p;
          },
          { replace: true },
        );
      }
    },
  };
}

// 에너지 카드(계획 93-7 — 탄소·DPM)는 모든 노드가 기능을 알 때만 받는 조각이다(문구와 함께)
const EnergySection = lazy(() =>
  Promise.all([import("@/settings/EnergySection"), loadEnergyStrings()]).then(([m]) => ({
    default: m.EnergySection,
  })),
);

/** 에너지 카드 자리: 모든 노드가 기능을 알 때만 조각을 받는다(다른 카드와 같은 때 노드 목록을 묻는다) */
function EnergySlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  const carbon = clusterHas(nodes.data, POWER_FEATURE);
  const dpm = clusterHas(nodes.data, DPM_FEATURE);
  if (!carbon && !dpm) return null;
  return (
    <Suspense fallback={null}>
      <EnergySection write={write} order={order} carbon={carbon} dpm={dpm} />
    </Suspense>
  );
}

/** 잠금 모드 카드(계획 104): 모든 노드가 기능 `lockdown`을 알 때만 */
function LockdownSlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  if (!clusterHas(nodes.data, LOCKDOWN_FEATURE)) return null;
  return <LockdownSection write={write} order={order} />;
}

/** 감사 기록 카드(계획 151): 모든 노드가 기능 `audit-hardening`을 알 때만 */
function AuditSlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  if (!clusterHas(nodes.data, AUDIT_HARDENING_FEATURE)) return null;
  return <AuditSection write={write} order={order} />;
}

/** 클러스터 이름 카드(계획 174): 관리자이고 모든 노드가 기능 `cluster-rename`을 알 때만 */
function ClusterNameSlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  if (!write || !clusterHas(nodes.data, CLUSTER_RENAME_FEATURE)) return null;
  return <ClusterNameSection order={order} />;
}

/** 클러스터 CA 카드(계획 171): 관리자이고 모든 노드가 기능 `ca-lock`을 알 때만 */
function ClusterCaSlot({ write }: { write: boolean }) {
  const nodes = useList("node");
  if (!write || !clusterHas(nodes.data, CA_LOCK_FEATURE)) return null;
  return <ClusterCaSection />;
}

/** 저장된 비밀 카드(계획 172): 관리자이고 모든 노드가 기능 `sealed-secrets`를 알 때만 */
function StoredSecretsSlot({ write }: { write: boolean }) {
  const nodes = useList("node");
  if (!write || !clusterHas(nodes.data, SEALED_SECRETS_FEATURE)) return null;
  return <StoredSecretsSection />;
}

/** 스마트 PDU 카드(계획 123): 관리자이고 모든 노드가 기능 `pdu-power`를 알 때만 */
function PduSlot({ write }: { write: boolean }) {
  const nodes = useList("node");
  if (!write || !clusterHas(nodes.data, PDU_FEATURE)) return null;
  return <PduSection />;
}

/** 호스트 신뢰 카드(계획 105): 위트니스 아닌 모든 노드가 기능 `host-trust`를 알 때만 */
function HostTrustSlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  if (!trustCapable(nodes.data)) return null;
  const execNodes = clusterHas(nodes.data, EXEC_WATCH_FEATURE) ? (nodes.data ?? []) : null;
  return <HostTrustSection write={write} order={order} execNodes={execNodes} />;
}

/** 설정 장(계획 110-9, 설계 D6 — 긴 한 화면을 주제별 짧은 화면으로): 주소 → 그 장의 카드 */
export const CHAPTERS = {
  "/settings": ["cluster-name", "general", "monitoring", "energy-carbon", "energy-dpm", "pdus"],
  // 업데이트 채널과 클러스터 업그레이드(계획 118)
  "/settings/updates": ["updates", "cluster-upgrade"],
  "/settings/ha": ["ha", "quorum"],
  // 클러스터 상태 백업(계획 143-2c)
  "/settings/state-backup": ["state-backup"],
  "/settings/resources": ["overcommit", "memory-reclaim", "cpu", "migration"],
  "/settings/hardening": ["lockdown", "host-trust", "cluster-ca", "stored-secrets", "audit"],
} as const;
export type Chapter = keyof typeof CHAPTERS;

/** 카드가 있는 장(옛 `/settings#card-…` 링크·설정 찾기가 그 장으로 간다) */
export function chapterOf(card: string): Chapter | undefined {
  return (Object.keys(CHAPTERS) as Chapter[]).find((c) =>
    (CHAPTERS[c] as readonly string[]).includes(card),
  );
}

/** "바꾼 것만"(`?changed=1`)일 때 보이는 줄 수·모든 줄 수(카드는 늦게 그려지기도 해 DOM을 지켜본다) */
function useRowCounts(root: HTMLElement | null) {
  const [counts, setCounts] = useState({ all: -1, changed: 0 });
  useEffect(() => {
    if (!root) return;
    const count = () =>
      setCounts((prev) => {
        const all = root.querySelectorAll("[data-setting]").length;
        const changed = root.querySelectorAll("[data-setting][data-setting-changed]").length;
        return prev.all === all && prev.changed === changed ? prev : { all, changed };
      });
    count();
    const watch = new MutationObserver(count);
    watch.observe(root, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["data-setting-changed"],
    });
    return () => watch.disconnect();
  }, [root]);
  return counts;
}

/**
 * 설정의 장 하나(계획 80-8 — 설계 §6, 계획 110-9 — 설계 D6): 일반(`/settings` — 처음 설정 도우미·보고·모니터링·에너지),
 * 업데이트(`/settings/updates` — 채널·클러스터 업그레이드, 계획 118), 고가용성(`/settings/ha` — HA·과반), 자원·CPU
 * (`/settings/resources` — 할당 한도·CPU 모델·이동 입장 제어), 잠금·신뢰·감사
 * (`/settings/hardening`). 카드 안 줄(현재 값·기본값/권장/바꿈 배지·바꾸기), 아래 저장 막대 하나, 설정 찾기(`/` — 다른 장의 줄이면
 * 그 장으로 가서 연다), "바꾼 것만"(`?changed=1` — 기본값과 다른 줄만). 왼쪽 목차는 `SettingsLayout`이 그린다. 누구나 읽고
 * admin만 바꾼다. 구독은 따로 화면이다.
 */
export function SettingsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const settings = useSettings();
  const { hash, pathname, state } = useLocation();
  const [params, setParams] = useSearchParams();
  const path = pathname.replace(/\/+$/, "") as Chapter;
  const chapter: readonly string[] = CHAPTERS[path] ?? CHAPTERS["/settings"];
  const has = (card: string) => chapter.includes(card);
  const write = perms.can("write", "settings");
  const guide = useGuide();
  const steps = useSetupSteps();
  const loaded = settings.data !== undefined;
  const onlyChanged = params.get("changed") === "1";
  const [cards, setCards] = useState<HTMLElement | null>(null);
  const counts = useRowCounts(cards);
  // `/settings#card-…`(설정 찾기·처음 설정 도우미·옛 링크): 카드를 그린 뒤 그리로 간다. 목차에는 화면만 있다(구획은 없다).
  const card = hash.startsWith("#card-") ? hash.slice("#card-".length) : null;
  const elsewhere = card ? chapterOf(card) : undefined;
  useEffect(() => {
    if (loaded && card && (!elsewhere || elsewhere === path)) {
      document.getElementById(`card-${card}`)?.scrollIntoView?.({ block: "start" });
    }
  }, [loaded, card, elsewhere, path]);
  // 다른 장에서 설정 찾기로 온 줄을 연다
  const reveal = (state as { reveal?: string } | null)?.reveal;
  useEffect(() => {
    if (loaded && reveal) {
      const timer = window.setTimeout(() => revealSetting(reveal));
      return () => window.clearTimeout(timer);
    }
  }, [loaded, reveal]);

  // 옛 `/settings#card-ha` 같은 링크는 그 카드가 있는 장으로(계획 110-9)
  if (elsewhere && elsewhere !== path) {
    return <Navigate to={`${elsewhere}${hash}`} replace />;
  }
  if (!settings.data) {
    return <ListPending error={settings.error} />;
  }
  const allDone = steps !== null && steps.every((s) => s.done);
  const guideShown =
    path === "/settings" &&
    write &&
    steps !== null &&
    !guide.hidden &&
    (!allDone || guide.reopened);
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          nav={CHAPTERS[path] ? path : "/settings"}
          help="settings"
          description={t("settingsUi.description")}
          actions={
            <>
              {path === "/settings" && write && steps !== null && !guideShown && (
                <Button type="button" variant="ghost" size="sm" onClick={guide.show}>
                  {t("settingsUi.guide.show")}
                </Button>
              )}
              <label className="flex items-center gap-2 text-sm whitespace-nowrap">
                <Switch
                  checked={onlyChanged}
                  onCheckedChange={(on) =>
                    setParams(
                      (p) => {
                        if (on) p.set("changed", "1");
                        else p.delete("changed");
                        return p;
                      },
                      { replace: true },
                    )
                  }
                />
                {t("settingsUi.changedOnly")}
              </label>
              <SettingsSearch />
            </>
          }
        />
        {!write && <p className="text-sm text-muted-foreground">{t("settings.adminOnly")}</p>}
        {guideShown && !onlyChanged && (
          <SetupGuide steps={steps} onHide={guide.hide}>
            <SdnLine />
          </SetupGuide>
        )}
        {onlyChanged && counts.all > 0 && counts.changed === 0 && (
          <p className="text-sm text-muted-foreground">{t("settingsUi.changedNone")}</p>
        )}
        {counts.all === 0 && (
          <p className="text-sm text-muted-foreground">{t("settingsUi.chapterEmpty")}</p>
        )}
        <div
          ref={setCards}
          data-only-changed={onlyChanged ? "" : undefined}
          className="flex flex-col gap-3.5"
        >
          {has("cluster-name") && <ClusterNameSlot write={write} order={0} />}
          {has("general") && <TelemetrySection write={write} order={1} />}
          {has("updates") && <UpdatesSection write={write} order={2} />}
          {has("cluster-upgrade") && <ClusterUpgradeSection write={write} />}
          {has("ha") && <HaSection write={write} order={3} />}
          {has("quorum") && <VotersSection write={write} order={4} />}
          {has("state-backup") && <StateBackupSection write={write} order={12} />}
          {has("overcommit") && <OvercommitSection write={write} order={5} />}
          {has("memory-reclaim") && <MemoryReclaimSection write={write} order={14} />}
          {has("cpu") && <CpuSettingsSection write={write} order={6} />}
          {has("migration") && <MigrationSection write={write} order={11} />}
          {has("monitoring") && <PrometheusSection write={write} order={7} />}
          {has("energy-carbon") && <EnergySlot write={write} order={8} />}
          {has("pdus") && <PduSlot write={write} />}
          {has("lockdown") && <LockdownSlot write={write} order={9} />}
          {has("host-trust") && <HostTrustSlot write={write} order={10} />}
          {has("cluster-ca") && <ClusterCaSlot write={write} />}
          {has("stored-secrets") && <StoredSecretsSlot write={write} />}
          {has("audit") && <AuditSlot write={write} order={13} />}
        </div>
        <SaveBar />
      </div>
    </SettingsDraftProvider>
  );
}
