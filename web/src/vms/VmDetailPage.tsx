import { Suspense, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate, useLocation, useParams, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { useApiScope } from "@/api/client";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { useVmCan } from "@/auth/usePermissions";
import { LiveRestoreStrip } from "@/backups/LiveRestoreStrip";
import { VmBackups } from "@/backups/VmBackups";
import { CopyButton } from "@/components/CopyButton";
import { DetailTabsList } from "@/components/DetailTabsList";
import { ListPending } from "@/components/ListPending";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Tabs, TabsContent } from "@/components/ui/tabs";
import { VmGpuTab } from "@/gpu/tabs";
import { PermissionsPanel } from "@/permissions/lazyPanel";
import { strongContainer } from "@/vms/container";
import { HardwareTab } from "@/vms/detail/HardwareTab";
import { HistoryTab } from "@/vms/detail/HistoryTab";
import { OverviewTab } from "@/vms/detail/OverviewTab";
import { Replication } from "@/vms/detail/Replication";
import {
  BACKUPS_HASH,
  GPU_TAB,
  legacyTarget,
  RAW_PARAM,
  REMOTE_VM_TABS,
  VM_TABS,
} from "@/vms/detail/tabs";
import { VmRansomwareNotice } from "@/ransomware/VmNotice";
import { VmHeader } from "@/vms/detail/VmHeader";
import { VmGuestCard, VmGuestTab } from "@/vms/VmGuest";
import { VmLogs } from "@/vms/VmLogs";
import { VmMetrics } from "@/vms/VmMetrics";
import { VmSnapshots } from "@/vms/VmSnapshots";

/** 이름으로 VM을 찾는다. 목록이 아직 없으면 undefined, 없는 VM이면 null */
export function useVmByName(name: string): Vm | null | undefined {
  const vms = useList("vm");
  if (!vms.data) {
    return undefined;
  }
  return vms.data.find((vm) => vm.name === name) ?? null;
}

/**
 * VM 상세(계획 85-2 틀 T2): 머리(사실 한 줄·주 동작) + 탭 여덟 — 개요 · 모니터 · 하드웨어 · 스냅샷·백업 · 게스트 · 로그 · 기록 · 권한.
 * 탭마다의 화면은 `vms/detail/*`에 있다. 옛 `?tab=` 값(요약·지표·스냅샷·백업·작업·JSON·콘솔)은 새 자리로 넘긴다
 * (`detail/tabs.ts`). 원본(JSON)은 케밥의 "원본 보기" 서랍(`?raw=1`)이다.
 */
export function VmDetailPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const vms = useList("vm");
  const vm = useVmByName(name);
  const [params, setParams] = useSearchParams();
  const { search } = useLocation();
  const moved = legacyTarget(name, search);
  // 원격 들어가기(계획 90-4)에서는 권한 탭이 없다(원격의 grant — 원격 웹으로)
  const local = useApiScope() === null;
  // 로그 탭(계획 138-2)은 콘솔 권한(`vm.console`)이 있을 때만 — 직렬 콘솔 기록은 콘솔 화면과 같은 내용이다.
  const canConsole = useVmCan(vm)("vm.console");
  const base = (local ? VM_TABS : VM_TABS.filter((id) => REMOTE_VM_TABS.includes(id))).filter(
    (id) => id !== "logs" || canConsole,
  );
  // GPU 탭(계획 94-8a)은 VM이 GPU를 청하거나 쓸 때만 하드웨어 뒤에 있다(원격 들어가기에는 없다)
  const gpu = local && !!vm && !!(vm.spec.gpus?.length || vm.status.gpus?.length);
  const tabs: readonly string[] = gpu
    ? base.flatMap((id) => (id === "hardware" ? [id, GPU_TAB] : [id]))
    : base;
  const tab = tabs.find((id) => id === params.get("tab")) ?? "overview";
  const set = (key: string, value: string | null) =>
    // 다른 쿼리 값은 그대로 둔다.
    setParams(
      (p) => {
        if (value === null) {
          p.delete(key);
        } else {
          p.set(key, value);
        }
        return p;
      },
      { replace: true },
    );

  if (moved) {
    return <Navigate to={moved} replace />;
  }
  if (vm === undefined) {
    return <ListPending error={vms.error} />;
  }
  if (vm === null) {
    return (
      <div className="flex flex-col items-start gap-2">
        <h1 className="text-xl font-semibold">{t("vms.notFound", { name })}</h1>
        <Link to="/vms" className="text-sm underline">
          {t("vms.backToList")}
        </Link>
      </div>
    );
  }
  return (
    // 다른 VM으로 가면(뒤로 가기·팔레트) 탭 안의 상태 — 열린 서랍의 값, 콘솔 미리 보기, 고른 ISO — 를 버리고 새로 그린다
    <div key={vm.id} className="flex flex-col gap-4">
      <VmHeader vm={vm} onRaw={() => set(RAW_PARAM, "1")} />
      <VmRansomwareNotice vm={vm} />
      {vm.status.live_restore && <LiveRestoreStrip vm={vm} />}
      <Tabs value={tab} onValueChange={(value) => set("tab", value)}>
        {/* 휴대폰에서는 앞의 탭 5개까지 + "더 보기"(탭 줄을 옆으로 밀지 않는다 — 계획 85-8) */}
        <DetailTabsList
          tabs={tabs.map((id) => ({ id, label: t(`vms.tab.${id}`) }))}
          value={tab}
          onSelect={(value) => set("tab", value)}
          triggerClassName="flex-none px-2.5"
        />
        <TabsContent value="overview">
          <OverviewTab vm={vm} />
        </TabsContent>
        <TabsContent value="monitor">
          {/* 탭을 열 때만 읽는다. */}
          {tab === "monitor" && <VmMetrics vm={vm} />}
        </TabsContent>
        <TabsContent value="hardware">
          <HardwareTab vm={vm} />
        </TabsContent>
        {gpu && (
          <TabsContent value={GPU_TAB}>
            {tab === GPU_TAB && (
              <Suspense fallback={null}>
                <VmGpuTab vm={vm} />
              </Suspense>
            )}
          </TabsContent>
        )}
        <TabsContent value="recovery">
          <RecoveryTab vm={vm} />
        </TabsContent>
        <TabsContent value="guest">
          {/* 탭을 열 때만 묻는다. */}
          {tab === "guest" && vm.spec.container && (
            <p className="pt-2 text-sm text-muted-foreground">
              {t(strongContainer(vm) ? "vms.containerStrongGuest" : "vms.containerGuest")}
            </p>
          )}
          {tab === "guest" && !vm.spec.container && (
            <div className="flex flex-col gap-6 pt-2">
              <VmGuestCard vm={vm} />
              <VmGuestTab vm={vm} />
            </div>
          )}
        </TabsContent>
        {canConsole && (
          <TabsContent value="logs">
            {/* 탭을 열 때만 읽는다. */}
            {tab === "logs" && <VmLogs vm={vm} />}
          </TabsContent>
        )}
        <TabsContent value="history">
          <HistoryTab key={vm.id} vm={vm} />
        </TabsContent>
        <TabsContent value="permissions">
          {tab === "permissions" && (
            <Suspense fallback={null}>
              <PermissionsPanel target={objectTarget("vm", vm)} label={vm.name} quiet />
            </Suspense>
          )}
        </TabsContent>
      </Tabs>
      {params.has(RAW_PARAM) && <RawSheet vm={vm} onClose={() => set(RAW_PARAM, null)} />}
    </div>
  );
}

/** "스냅샷·백업" 탭: 되돌릴 지점 둘(위 스냅샷, 아래 백업)과 로컬 디스크 복제 */
function RecoveryTab({ vm }: { vm: Vm }) {
  const { hash } = useLocation();
  // 옛 `?tab=backups`와 개요의 "백업" 줄은 백업 표로 내려 준다.
  useEffect(() => {
    if (hash === BACKUPS_HASH || hash === "#replication") {
      document.getElementById(hash.slice(1))?.scrollIntoView?.({ block: "start" });
    }
  }, [hash]);
  return (
    <div className="flex flex-col gap-8">
      <VmSnapshots vm={vm} />
      <div id="backups" className="scroll-mt-4">
        <VmBackups vm={vm} />
      </div>
      <div id="replication" className="scroll-mt-4 empty:hidden">
        <Replication vm={vm} />
      </div>
    </div>
  );
}

/** 원본 보기 서랍: 서버가 준 VM 리소스 그대로(JSON). YAML은 케밥의 "YAML로 내보내기". */
function RawSheet({ vm, onClose }: { vm: Vm; onClose(): void }) {
  const { t } = useTranslation();
  const json = JSON.stringify(vm, null, 2);
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-0">
        <SheetHeader>
          <div className="flex items-center gap-2 pr-8">
            <SheetTitle>{t("vms.raw.title", { name: vm.name })}</SheetTitle>
            <CopyButton text={json} label={t("vms.raw.copy")} />
          </div>
          <SheetDescription>{t("vms.raw.description")}</SheetDescription>
        </SheetHeader>
        <pre
          tabIndex={0}
          aria-label={t("vms.raw.title", { name: vm.name })}
          className="min-h-0 flex-1 overflow-auto border-t bg-muted p-4 text-xs"
        >
          {json}
        </pre>
      </SheetContent>
    </Sheet>
  );
}
