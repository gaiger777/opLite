import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLocation, useSearchParams } from "react-router";

import { useList, useSettings } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { CpuSettingsSection } from "@/cpu/CpuSettingsSection";
import { clusterHas, DPM_FEATURE, POWER_FEATURE } from "@/energy/model";
import { loadEnergyStrings } from "@/energy/strings";
import { readPref, readUserPref, writePref, writeUserPref } from "@/lib/prefs";
import { trustCapable } from "@/nodes/trust";
import { SaveBar, SettingsDraftProvider } from "@/settings/draft";
import { HaSection } from "@/settings/HaSection";
import { HostTrustSection } from "@/settings/HostTrustSection";
import { LOCKDOWN_FEATURE, LockdownSection } from "@/settings/LockdownSection";
import { OvercommitSection } from "@/settings/OvercommitSection";
import { PrometheusSection } from "@/settings/PrometheusSection";
import { SettingsSearch } from "@/settings/SettingsSearch";
import { GUIDE_KEY, SetupGuide, useSetupSteps } from "@/settings/SetupGuide";
import { SdnLine } from "@/settings/SetupSdnLine";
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

/** 호스트 신뢰 카드(계획 105): 위트니스 아닌 모든 노드가 기능 `host-trust`를 알 때만 */
function HostTrustSlot({ write, order }: { write: boolean; order: number }) {
  const nodes = useList("node");
  if (!trustCapable(nodes.data)) return null;
  return <HostTrustSection write={write} order={order} />;
}

/**
 * 설정 › 일반(계획 80-8 — 설계 §6): 처음 설정 도우미, 카드 안 줄(현재 값·기본값/권장 배지·바꾸기·선택 카드), 아래 저장
 * 막대 하나, 설정 찾기(`/`). 왼쪽 목차는 `SettingsLayout`이 그린다. 누구나 읽고 admin만 바꾼다. 구독은 따로 화면이다.
 */
export function SettingsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const settings = useSettings();
  const { hash } = useLocation();
  const write = perms.can("write", "settings");
  const guide = useGuide();
  const steps = useSetupSteps();
  const loaded = settings.data !== undefined;
  // `/settings#card-…`(설정 찾기·처음 설정 도우미·옛 링크): 카드를 그린 뒤 그리로 간다. 목차에는 화면만 있다(구획은 없다).
  useEffect(() => {
    if (loaded && hash.startsWith("#card-")) {
      document.getElementById(hash.slice(1))?.scrollIntoView?.({ block: "start" });
    }
  }, [loaded, hash]);

  if (!settings.data) {
    return <ListPending error={settings.error} />;
  }
  const allDone = steps !== null && steps.every((s) => s.done);
  const guideShown = write && steps !== null && !guide.hidden && (!allDone || guide.reopened);
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          nav="/settings"
          help="settings"
          description={t("settingsUi.description")}
          actions={
            <>
              {write && steps !== null && !guideShown && (
                <Button type="button" variant="ghost" size="sm" onClick={guide.show}>
                  {t("settingsUi.guide.show")}
                </Button>
              )}
              <SettingsSearch />
            </>
          }
        />
        {!write && <p className="text-sm text-muted-foreground">{t("settings.adminOnly")}</p>}
        {guideShown && (
          <SetupGuide steps={steps} onHide={guide.hide}>
            <SdnLine />
          </SetupGuide>
        )}
        <TelemetrySection write={write} order={1} />
        <UpdatesSection write={write} order={2} />
        <HaSection write={write} order={3} />
        <VotersSection write={write} order={4} />
        <OvercommitSection write={write} order={5} />
        <CpuSettingsSection write={write} order={6} />
        <PrometheusSection write={write} order={7} />
        <EnergySlot write={write} order={8} />
        <LockdownSlot write={write} order={9} />
        <HostTrustSlot write={write} order={10} />
        <SaveBar />
      </div>
    </SettingsDraftProvider>
  );
}
