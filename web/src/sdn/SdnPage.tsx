import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";

import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import type { SdnPlan } from "@/sdn/create/SdnSetup";
import { useSdn } from "@/sdn/sdn";
import { SdnStatusView } from "@/sdn/SdnStatusView";

const setup = () => import("@/sdn/create/load").then((m) => m.loadSdnSetup());
const SdnCompose = lazy(() => setup().then((m) => ({ default: m.SdnCompose })));
const SdnRun = lazy(() => setup().then((m) => ({ default: m.SdnRun })));

/**
 * 네트워크 › SDN(가상 네트워크)(계획 65): Orbivisor가 설치하는 OVN. 설정 전이면 admin에게 세우기 서랍(만들기 개편 CX-11 —
 * 중앙·연결할 노드를 고르고 지금 차례로 실행)을, 설정 뒤에는 상태(중앙·Raft 역할·northd·동기화·chassis)를 보인다. 세우기를
 * 시작하면 끝내기 전까지 진행 카드를 그대로 둔다(Ceph와 같다).
 */
export function SdnPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const sdn = useSdn(true);
  const [plan, setPlan] = useState<SdnPlan | null>(null);
  const [opened, setOpened] = useState(false);
  const admin = perms.can("write", "sdn");
  const unset = sdn.data !== undefined && sdn.data.phase === undefined;

  return (
    <div className="flex flex-col gap-6">
      <PageHeader nav="/sdn" help="sdn" intro={t("help.sdn.intro")} />
      {sdn.data === undefined ? (
        <ListPending error={sdn.error} />
      ) : plan ? (
        <Suspense fallback={<ListPending error={null} />}>
          <SdnRun sdn={sdn.data} plan={plan} onDone={() => setPlan(null)} />
        </Suspense>
      ) : unset ? (
        <>
          <EmptyState
            diagram="sdn"
            help="sdn.page"
            title={t("sdn.empty.title")}
            description={t(admin ? "sdn.empty.admin" : "sdn.none")}
            action={
              admin && <Button onClick={() => setOpened(true)}>{t("sdn.empty.start")}</Button>
            }
          />
          {opened && admin && (
            <Suspense fallback={null}>
              <SdnCompose
                onRun={(next) => {
                  setPlan(next);
                  setOpened(false);
                }}
                onClose={() => setOpened(false)}
              />
            </Suspense>
          )}
        </>
      ) : (
        <SdnStatusView sdn={sdn.data} admin={admin} />
      )}
    </div>
  );
}
