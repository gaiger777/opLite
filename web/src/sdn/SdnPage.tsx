import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import type { SdnPlan } from "@/sdn/create/SdnSetup";
import { sdnBuiltin, useSdn } from "@/sdn/sdn";
import { SdnStatusView } from "@/sdn/SdnStatusView";
import { WIRE_ENCRYPTION_FEATURE, WireCard } from "@/sdn/WireCard";
import { clusterHas } from "@/storage/san";

const setup = () => import("@/sdn/create/load").then((m) => m.loadSdnSetup());
const SdnCompose = lazy(() => setup().then((m) => ({ default: m.SdnCompose })));
const SdnRun = lazy(() => setup().then((m) => ({ default: m.SdnRun })));

/**
 * 네트워크 › SDN(가상 네트워크)(계획 65): Orbivisor가 설치하는 OVN. 설정 전이면 admin에게 세우기 서랍(만들기 개편 CX-11 —
 * 중앙·연결할 노드를 고르고 지금 차례로 실행)을, 설정 뒤에는 상태(중앙·Raft 역할·northd·동기화·chassis)를 보인다. 세우기를
 * 시작하면 끝내기 전까지 진행 카드를 그대로 둔다(Ceph와 같다). 계획 92-4: 모든 노드가 `sdn-builtin`을 알면 빈 상태는 "SDN 켜기"
 * 제안이고 서랍은 자동 관리가 기본이다 — 켜면 상태 화면이 `GET /sdn`의 자동 기록으로 진행을 그린다. `?create=1`(처음 설정
 * 도우미의 "SDN 켜기")이면 서랍을 열고 연다.
 */
export function SdnPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const sdn = useSdn(true);
  const nodes = useList("node");
  const [params, setParams] = useSearchParams();
  const [plan, setPlan] = useState<SdnPlan | null>(null);
  const [opened, setOpened] = useState(params.get("create") === "1");
  const admin = perms.can("write", "sdn");
  const unset = sdn.data !== undefined && sdn.data.phase === undefined;
  const builtin = sdnBuiltin(nodes.data);
  const wire = clusterHas(nodes.data, WIRE_ENCRYPTION_FEATURE);
  const close = () => {
    setOpened(false);
    if (params.has("create")) {
      setParams(
        (p) => {
          p.delete("create");
          return p;
        },
        { replace: true },
      );
    }
  };

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        nav="/sdn"
        help="sdn"
        intro={t("help.sdn.intro")}
        actions={
          // 설정 전에만: 세우기 서랍을 연다
          admin &&
          unset &&
          !plan && (
            <Button onClick={() => setOpened(true)}>
              {builtin ? t("sdnAuto.empty.start") : t("sdn.empty.start")}
            </Button>
          )
        }
      />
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
            description={
              admin && builtin
                ? t("sdnAuto.empty.admin")
                : t(admin ? "sdn.empty.admin" : "sdn.none")
            }
          />
          {opened && admin && (
            <Suspense fallback={null}>
              <SdnCompose
                onRun={(next) => {
                  setPlan(next);
                  close();
                }}
                onAuto={close}
                onClose={close}
              />
            </Suspense>
          )}
        </>
      ) : (
        <SdnStatusView sdn={sdn.data} admin={admin} />
      )}
      {/* 계획 182: SDN이 없어도 VXLAN 네트워크가 쓴다 */}
      {wire && <WireCard admin={perms.has("cluster.admin")} />}
    </div>
  );
}
