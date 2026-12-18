import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { useCeph } from "@/ceph/ceph";
import { CephStatusView } from "@/ceph/CephStatusView";
import { CephRestartButton } from "@/ceph/lifecycle";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";

const CephSetup = lazy(() => import("@/ceph/create/load").then((m) => m.loadCephSetup()));

/**
 * Orbivisor가 관리하는 Ceph. 없으면 admin에게 세우기 작성기(만들기 개편 CX-11 — 노드 지도에 역할을 칠하고 지금 차례로 실행)를,
 * 있으면 상태를 보인다. `?create=1`(만들기 판의 "Ceph" 줄)이면 세우기를 열고 연다. 세우기를 시작하면 끝내기 전까지 진행
 * 지도를 그대로 둔다(만든 뒤에도 모니터·OSD·풀 단계가 이어진다).
 */
export function CephPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const ceph = useCeph(true);
  const [inWizard, setInWizard] = useState(false);
  // 머리의 시작 단추를 눌러(또는 만들기 판의 `?create=1`로) 세우기를 열었다.
  const [params, setParams] = useSearchParams();
  const [opened, setOpened] = useState(params.get("create") === "1");
  const admin = perms.can("write", "ceph");

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        nav="/ceph"
        help="ceph"
        intro={t("help.ceph.intro")}
        actions={
          // 설정 전에는 세우기를 열고, 준비된 뒤에는 데몬 차례 재시작(계획 130-3)
          admin && !inWizard && ceph.data === null && !opened ? (
            <Button onClick={() => setOpened(true)}>{t("ceph.empty.start")}</Button>
          ) : admin && !inWizard && ceph.data?.phase === "ready" ? (
            <CephRestartButton />
          ) : null
        }
      />
      {ceph.data === undefined ? (
        <ListPending error={ceph.error} />
      ) : inWizard || (ceph.data === null && opened && admin) ? (
        <Suspense fallback={<ListPending error={null} />}>
          <CephSetup
            ceph={ceph.data}
            onStarted={() => setInWizard(true)}
            onDone={() => {
              setInWizard(false);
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
            }}
          />
        </Suspense>
      ) : ceph.data === null ? (
        <EmptyState
          diagram="storageSharing"
          help="ceph.page"
          title={t("ceph.empty.title")}
          description={t(admin ? "ceph.empty.admin" : "ceph.none")}
        />
      ) : (
        <CephStatusView ceph={ceph.data} />
      )}
    </div>
  );
}
