import { QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { createBrowserRouter, type RouteObject, RouterProvider } from "react-router";

import { LiveProvider } from "@/api/LiveProvider";
import { createQueryClient } from "@/api/queryClient";
import { RemoteScope } from "@/api/scope";
import { TaskIndexProvider } from "@/api/taskIndex";
import { AuthProvider } from "@/auth/AuthProvider";
import { RequireAuth } from "@/auth/RequireAuth";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { AppLayout } from "@/layout/AppLayout";
import { LEGACY_FOLDER_PATHS, LEGACY_REDIRECTS } from "@/layout/nav";
import { FolderRedirect, Redirect } from "@/layout/Redirect";
import { RouteError } from "@/layout/RouteError";
import { ThemeProvider } from "@/lib/theme";
import { REMOTE_ROUTES } from "@/fleet/remoteRoutes";
import { DashboardPage } from "@/pages/DashboardPage";
import { NotFoundPage } from "@/pages/NotFoundPage";
import { TaskToasts } from "@/tasks/TaskToasts";
import { VmActionHost } from "@/vms/VmActionHost";

/**
 * 드물게 여는 화면은 열 때 내려받는다(설계 §9 묶음 크기). 모듈의 이름 붙은 내보내기를 경로의 `Component`로 준다.
 */
function page<M, K extends keyof M>(load: () => Promise<M>, name: K) {
  return async () => ({ Component: (await load())[name] as React.ComponentType });
}

/**
 * 이전·가져오기(계획 80-7)·VMware 이전(계획 72)의 보기 하나. 보기들은 한 조각(`migrate/pages`)이고 문구(첫 화면 묶음 밖)를
 * 더한 뒤 그린다.
 */
function migratePage(
  name: "MigrationsPage" | "NewMigrationPage" | "MigrationPage" | "SourcesPage",
) {
  return async () => {
    const m = await import("@/migrate/pages");
    await m.loadMigrateStrings();
    return { Component: m[name] };
  };
}

/** DR(계획 76)의 보기 하나. 목록·계획·실행은 한 조각(`dr/pages`)이고 문구(첫 화면 묶음 밖)를 더한 뒤 그린다. */
function drPage(name: "PlansPage" | "NewPlanPage" | "PlanPage" | "RunPage") {
  return async () => {
    const m = await import("@/dr/pages");
    await m.loadDrStrings();
    return { Component: m[name] };
  };
}

/**
 * 설정 기록·선언 묶음·인증서(계획 73)의 보기 하나. 세 영역의 보기는 한 조각(`history/pages`)이고 문구(첫 화면 묶음 밖)를 더한
 * 뒤 그린다.
 */
function declarativePage(
  name: "HistoryPage" | "ApplySetsPage" | "ApplySetPage" | "CertificatesPage",
) {
  return async () => {
    const m = await import("@/history/pages");
    await (name === "CertificatesPage" ? m.loadCertStrings() : m.loadDeclarativeStrings());
    return { Component: m[name] };
  };
}

/**
 * 방화벽(계획 89-8 — 보안 그룹·흐름·제안 탭)의 보기 하나. 보기들은 한 조각(`flows/pages`)이고 문구(첫 화면 묶음 밖)를 더한 뒤
 * 그린다.
 */
function flowPage(
  name:
    "SecurityGroupsPage" | "SecurityGroupPage" | "FlowsPage" | "SuggestionsPage" | "SuggestionPage",
) {
  return async () => {
    const m = await import("@/flows/pages");
    await m.loadFlowStrings();
    return { Component: m[name] };
  };
}

/** 전체 클러스터(계획 90-4)의 보기 하나. 보기들은 한 조각(`fleet/pages`)이고 문구(첫 화면 묶음 밖)를 더한 뒤 그린다. */
function fleetPage(
  name: "FleetPage" | "FleetSearchPage" | "MovesPage" | "RemoteScopeLayout" | "RemoteElsewherePage",
) {
  return async () => {
    const m = await import("@/fleet/pages");
    await m.loadFleetStrings();
    return { Component: m[name] };
  };
}

/**
 * 셸 화면들에 원격 들어가기(계획 90-4 — 설계 §7.3)를 더한다: 들어가기 표(`fleet/remoteRoutes.ts`)의 화면을 `/fleet/c/:remote`
 * 아래에 한 번 더 둔다(같은 화면이 중계 위에서 그려진다). 표에 없는 경로는 "원격 웹에서 열기" 화면이다.
 */
function withRemoteScope(pages: RouteObject[]): RouteObject[] {
  const drill = pages.filter((route) =>
    (REMOTE_ROUTES as readonly string[]).includes(route.index ? "" : (route.path ?? "-")),
  );
  return [
    ...pages,
    {
      // 범위 틀(캐시·API 범위·중계 watch)은 첫 화면 묶음의 것, 원격 띠·링크 바꾸기는 늦게 받는 조각
      path: "fleet/c/:remote",
      element: <RemoteScope />,
      children: [
        {
          lazy: fleetPage("RemoteScopeLayout"),
          children: [
            ...drill,
            // VM 만들기는 `vms/:name`이 아니다(원격 웹으로)
            { path: "vms/-new", lazy: fleetPage("RemoteElsewherePage") },
            { path: "*", lazy: fleetPage("RemoteElsewherePage") },
          ],
        },
      ],
    },
  ];
}

/** 앱의 경로 표. 넘기기 시험(`routes.test.tsx`)이 같은 표로 메모리 라우터를 만든다. */
export const appRoutes: RouteObject[] = [
  { path: "/login", lazy: page(() => import("@/pages/LoginPage"), "LoginPage") },
  {
    element: <RequireAuth />,
    // 바로 연 주소가 늦게 받는 화면이면 받을 때까지 아무것도 그리지 않는다.
    HydrateFallback: () => null,
    // 셸 자체가 깨지면 셸 없이 같은 오류 화면을 보인다.
    errorElement: <RouteError />,
    children: [
      {
        element: (
          <LiveProvider>
            <TaskIndexProvider>
              <TaskToasts />
              <VmActionHost>
                <AppLayout />
              </VmActionHost>
            </TaskIndexProvider>
          </LiveProvider>
        ),
        children: [
          {
            // 화면의 오류(받지 못한 조각 포함)는 셸(사이드바·머리) 안에 보인다.
            errorElement: <RouteError />,
            children: withRemoteScope([
              { index: true, element: <DashboardPage /> },
              { path: "vms", lazy: page(() => import("@/vms/VmListPage"), "VmListPage") },
              // 통합 폴더 화면(계획 83). 옛 폴더 보기 `/{vm,network,storage}-folders`는 넘기기(`LEGACY_REDIRECTS`), 옛 폴더
              // 상세 `/{…}-folders/:id`는 `FolderRedirect`다.
              {
                path: "inventory",
                lazy: async () => {
                  const m = await import("@/inventory/pages");
                  await m.loadInventoryStrings();
                  return { Component: m.InventoryPage };
                },
              },
              ...LEGACY_FOLDER_PATHS.map((path) => ({
                path: `${path.slice(1)}/:id`,
                element: <FolderRedirect />,
              })),
              // VM 이름은 `-`로 시작할 수 없으므로 "new"라는 VM과 겹치지 않는다.
              {
                // VM 만들기 한 화면(계획 77-5 — 폼과 빌더를 합침). 빌더·끌기 틀 문구는 첫 화면 묶음 밖이라 화면과 함께 받는다.
                path: "vms/-new",
                lazy: page(
                  () =>
                    Promise.all([
                      import("@/vmBuilder/BuilderPage"),
                      import("@/dnd/strings").then((s) => s.loadDndStrings()),
                      import("@/vmBuilder/strings").then((s) => s.loadBuilderStrings()),
                    ]).then(([m]) => m),
                  "BuilderPage",
                ),
              },
              { path: "vms/:name", lazy: page(() => import("@/vms/VmDetailPage"), "VmDetailPage") },
              {
                path: "vms/:name/edit",
                lazy: page(() => import("@/vms/VmFormPage"), "VmEditPage"),
              },
              {
                path: "vms/:name/console",
                lazy: page(() => import("@/vms/ConsolePage"), "ConsolePage"),
              },
              {
                path: "templates",
                lazy: page(() => import("@/templates/TemplatesPage"), "TemplatesPage"),
              },
              {
                path: "usage",
                // 사용량(계획 87-5): 화면과 문구를 열 때 받는다
                lazy: async () => {
                  const m = await import("@/usage/pages");
                  await m.loadUsageStrings();
                  return { Component: m.UsagePage };
                },
              },
              {
                path: "kubernetes",
                // 쿠버네티스 보기(계획 88-10): 화면과 문구를 열 때 받는다
                lazy: async () => {
                  const m = await import("@/kubernetes/pages");
                  await m.loadKubernetesStrings();
                  return { Component: m.KubernetesPage };
                },
              },
              { path: "images", lazy: page(() => import("@/images/ImagesPage"), "ImagesPage") },
              {
                path: "imports/:name",
                lazy: page(() => import("@/imports/ImportPage"), "ImportPage"),
              },
              // 이전·가져오기(계획 80-7 — 합친 목록·새 이전 마법사·원본 연결)와 VMware 이전 계획(계획 72): 문구는 첫 화면 묶음
              // 밖이라 화면과 함께 받는다. 옛 `/imports`·`/vmware-migrations`·`/vmware-sources`는 넘기기(`LEGACY_REDIRECTS`)다.
              { path: "migrations", lazy: migratePage("MigrationsPage") },
              { path: "migrations/-new", lazy: migratePage("NewMigrationPage") },
              { path: "migrations/sources", lazy: migratePage("SourcesPage") },
              {
                path: "vmware-migrations/:name",
                lazy: migratePage("MigrationPage"),
              },
              {
                path: "vm-exports",
                lazy: async () => {
                  const m = await import("@/exports/pages");
                  await m.loadExportStrings();
                  return { Component: m.ExportsPage };
                },
              },
              // 보안 기준 점검(계획 104): 화면과 문구를 열 때 받는다
              {
                path: "security",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/security/SecurityPage"),
                    import("@/security/strings").then((s) => s.loadSecurityStrings()),
                  ]);
                  return { Component: m.SecurityPage };
                },
              },
              {
                path: "patches",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/patches/PatchesPage"),
                    import("@/patches/strings").then((s) => s.loadPatchStrings()),
                    import("@/settings/strings").then((s) => s.loadSettingsStrings()),
                  ]);
                  return { Component: m.PatchesPage };
                },
              },
              {
                path: "shares",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/shares/SharesPage"),
                    import("@/shares/strings").then((s) => s.loadShareStrings()),
                  ]);
                  return { Component: m.SharesPage };
                },
              },
              // S3 버킷(계획 195)
              {
                path: "buckets",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/buckets/BucketsPage"),
                    import("@/buckets/strings").then((s) => s.loadBucketStrings()),
                  ]);
                  return { Component: m.BucketsPage };
                },
              },
              {
                path: "buckets/:name",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/buckets/BucketPage"),
                    import("@/buckets/strings").then((s) => s.loadBucketStrings()),
                  ]);
                  return { Component: m.BucketPage };
                },
              },
              { path: "volumes", lazy: page(() => import("@/storage/VolumesPage"), "VolumesPage") },
              {
                path: "storage-pools",
                lazy: page(() => import("@/storage/PoolsPage"), "PoolsPage"),
              },
              { path: "ceph", lazy: page(() => import("@/ceph/CephPage"), "CephPage") },
              // 모든 VM의 스냅샷과 예약
              {
                path: "snapshots",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/snapshots/SnapshotsPage"),
                    import("@/snapshots/strings").then((s) => s.loadSnapshotStrings()),
                  ]);
                  return { Component: m.SnapshotsPage };
                },
              },
              { path: "backups", lazy: page(() => import("@/backups/BackupsPage"), "BackupsPage") },
              // 백업 안 파일 찾아보기(계획 69): 백업 탭 아래 상세(사이드바 항목이 아니다)
              {
                path: "backups/:id/files",
                lazy: page(() => import("@/fileRestore/FileRestorePage"), "FileRestorePage"),
              },
              {
                path: "backup-jobs",
                lazy: page(() => import("@/backups/BackupJobsPage"), "BackupJobsPage"),
              },
              {
                path: "backup-stores",
                lazy: page(() => import("@/backupStores/BackupStoresPage"), "BackupStoresPage"),
              },
              // 정기 복구 테스트(계획 202) — 요일 표의 문구(`protectCreate`)도 함께 받는다
              {
                path: "recovery-proofs",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/recoveryProofs/RecoveryProofsPage"),
                    import("@/recoveryProofs/strings").then((s) => s.loadRecoveryProofStrings()),
                    import("@/backups/create/strings").then((s) => s.loadProtectStrings()),
                  ]);
                  return { Component: m.RecoveryProofsPage };
                },
              },
              // 랜섬웨어 대응(계획 203)
              {
                path: "ransomware",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/ransomware/RansomwarePage"),
                    import("@/ransomware/strings").then((s) => s.loadRansomwareStrings()),
                  ]);
                  return { Component: m.RansomwarePage };
                },
              },
              // 승인형 AI 운영(계획 204): 제안 카드의 문구는 AI 도우미의 것을 함께 쓴다
              {
                path: "remediations",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/remediations/RemediationsPage"),
                    import("@/remediations/strings").then((s) => s.loadRemediationStrings()),
                    import("@/assistant/strings").then((s) => s.loadAssistantStrings()),
                  ]);
                  return { Component: m.RemediationsPage };
                },
              },
              // DR 복구 계획·실행(계획 76): 데이터 보호 영역의 DR 탭(사이드바 항목이 아니다)
              { path: "dr-plans", lazy: drPage("PlansPage") },
              { path: "dr-plans/-new", lazy: drPage("NewPlanPage") },
              { path: "dr-plans/:name", lazy: drPage("PlanPage") },
              { path: "dr-runs/:id", lazy: drPage("RunPage") },
              {
                path: "networks",
                lazy: page(() => import("@/networks/NetworksPage"), "NetworksPage"),
              },
              // SDN 켜기·자동 관리 문구(계획 92-4)는 화면과 함께 받는다.
              {
                path: "sdn",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/sdn/SdnPage"),
                    import("@/sdn/auto/strings").then((s) => s.loadSdnAutoStrings()),
                  ]);
                  return { Component: m.SdnPage };
                },
              },
              {
                path: "routers",
                lazy: page(() => import("@/routing/RoutersPage"), "RoutersPage"),
              },
              {
                path: "floating-ips",
                lazy: page(() => import("@/routing/FloatingIpsPage"), "FloatingIpsPage"),
              },
              // 계획 67: 부하 분산기, 2.5D 네트워크 토폴로지(그림 코드는 이 조각에만 — 첫 화면 묶음에 없다)
              {
                path: "load-balancers",
                lazy: page(() => import("@/lb/LoadBalancersPage"), "LoadBalancersPage"),
              },
              {
                path: "tls-certificates",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/lb/tls/TlsCertificatesPage"),
                    import("@/lb/tls/strings").then((s) => s.loadTlsStrings()),
                  ]);
                  return { Component: m.TlsCertificatesPage };
                },
              },
              {
                path: "port-mirrors",
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/sdn/mirrors/PortMirrorsPage"),
                    import("@/sdn/mirrors/strings").then((s) => s.loadMirrorStrings()),
                    import("@/flows/strings").then((s) => s.loadFlowStrings()),
                  ]);
                  return { Component: m.PortMirrorsPage };
                },
              },
              {
                path: "networks/topology",
                lazy: page(() => import("@/topology/TopologyPage"), "TopologyPage"),
              },
              // 방화벽: 보안 그룹·흐름·제안 탭(계획 89-8 — 메뉴 항목 하나, 탭은 화면 조각이 그린다)
              { path: "security-groups", lazy: flowPage("SecurityGroupsPage") },
              { path: "security-groups/:name", lazy: flowPage("SecurityGroupPage") },
              { path: "flows", lazy: flowPage("FlowsPage") },
              { path: "flow-suggestions", lazy: flowPage("SuggestionsPage") },
              { path: "flow-suggestions/:name", lazy: flowPage("SuggestionPage") },
              { path: "nodes", lazy: page(() => import("@/nodes/NodesPage"), "NodesPage") },
              {
                path: "nodes/:name",
                lazy: page(() => import("@/nodes/NodeDetailPage"), "NodeDetailPage"),
              },
              {
                path: "capacity-planning",
                // 용량 계획(계획 81): 화면과 문구를 열 때 받는다
                lazy: async () => {
                  const m = await import("@/capacity/pages");
                  await m.loadCapacityStrings();
                  return { Component: m.CapacityPlanningPage };
                },
              },
              // GPU 개요·노드 그룹(계획 94-8a — 노드와 클러스터 항목의 탭): 화면과 문구를 열 때 받는다
              {
                path: "gpu",
                lazy: async () => {
                  const m = await import("@/gpu/pages");
                  await Promise.all([m.loadGpuStrings(), m.loadNodeGroupStrings()]);
                  return { Component: m.GpuPage };
                },
              },
              {
                path: "node-groups",
                lazy: async () => {
                  const m = await import("@/nodeGroups/pages");
                  await m.loadNodeGroupStrings();
                  return { Component: m.NodeGroupsPage };
                },
              },
              {
                path: "ha-groups",
                lazy: page(() => import("@/ha-groups/HaGroupsPage"), "HaGroupsPage"),
              },
              {
                path: "ha-checks",
                lazy: page(() => import("@/ha-checks/HaChecksPage"), "HaChecksPage"),
              },
              // HA 검사 편집기(계획 82-7 — 다중 조건, `-new`는 새 검사). 조건 빌더 문구도 그때 받는다.
              {
                path: "ha-checks/:name",
                lazy: async () => {
                  const [m, s] = await Promise.all([
                    import("@/ha-checks/HaCheckEditor"),
                    import("@/rules/strings"),
                  ]);
                  await s.loadRuleStrings();
                  return { Component: m.HaCheckEditorPage };
                },
              },
              // 장애 미리보기(계획 117): 화면과 문구를 열 때 받는다
              {
                path: "ha-preview",
                lazy: async () => {
                  const [m, s] = await Promise.all([
                    import("@/ha-preview/HaPreviewPage"),
                    import("@/ha-preview/strings"),
                  ]);
                  await s.loadHaPreviewStrings();
                  return { Component: m.HaPreviewPage };
                },
              },
              {
                path: "placement-rules",
                lazy: page(() => import("@/placement/PlacementRulesPage"), "PlacementRulesPage"),
              },
              {
                path: "placement",
                lazy: page(() => import("@/placement/PlacementPage"), "PlacementPage"),
              },
              { path: "tasks", lazy: page(() => import("@/tasks/TasksPage"), "TasksPage") },
              // 활동 시간줄(계획 110-8): 감사·설정 기록 문구(첫 화면 묶음 밖)를 더한 뒤 그린다
              {
                path: "activity",
                lazy: async () => {
                  const [m, a, h] = await Promise.all([
                    import("@/activity/ActivityPage"),
                    import("@/audit/strings"),
                    import("@/history/pages"),
                  ]);
                  await Promise.all([a.loadAuditStrings(), h.loadDeclarativeStrings()]);
                  return { Component: m.ActivityPage };
                },
              },
              { path: "alerts", lazy: page(() => import("@/alerts/AlertsPage"), "AlertsPage") },
              // 원인 찾기(계획 138-3): 문구(첫 화면 묶음 밖)를 더한 뒤 그린다
              {
                path: "diagnose",
                lazy: async () => {
                  const [m, s] = await Promise.all([
                    import("@/diagnose/DiagnosePage"),
                    import("@/diagnose/strings"),
                  ]);
                  await s.loadDiagnoseStrings();
                  return { Component: m.DiagnosePage };
                },
              },
              // 미리 채운 새 경보 규칙(계획 82-6 — 하드웨어 탭 "이 부품 경보 만들기")
              {
                path: "alerts/rules/-new",
                lazy: page(() => import("@/alerts/AlertsPage"), "AlertsPage"),
              },
              {
                path: "audit",
                // 동작 이름 표(계획 77-7)는 감사 화면을 열 때 받는다
                lazy: async () => {
                  const [m, s] = await Promise.all([
                    import("@/audit/AuditPage"),
                    import("@/audit/strings"),
                  ]);
                  await s.loadAuditStrings();
                  return { Component: m.AuditPage };
                },
              },
              // 설정 기록·선언 묶음(계획 73): 감사 탭의 보기
              { path: "history", lazy: declarativePage("HistoryPage") },
              { path: "apply-sets", lazy: declarativePage("ApplySetsPage") },
              { path: "apply-sets/:name", lazy: declarativePage("ApplySetPage") },
              { path: "remotes", lazy: page(() => import("@/remotes/RemotesPage"), "RemotesPage") },
              // 전체 클러스터(계획 90-4): 개요·찾기·옮기기 목록(90-9)과 원격 연결(예전 원격 클러스터 주소·토큰 관리, admin — 옛
              // `/remotes/-manage`는 넘기기). 들어가기 화면(`/fleet/c/:remote/…`)은 `withRemoteScope`가 더한다.
              { path: "fleet", lazy: fleetPage("FleetPage") },
              { path: "fleet/search", lazy: fleetPage("FleetSearchPage") },
              { path: "fleet/moves", lazy: fleetPage("MovesPage") },
              {
                path: "fleet/connections",
                lazy: page(() => import("@/remotes/RemotesManagePage"), "RemotesManagePage"),
              },
              {
                path: "remotes/:name",
                lazy: page(() => import("@/remotes/RemotePage"), "RemotePage"),
              },
              // 설정 화면들의 왼쪽 목차(계획 80-8): 일반·알림 받을 곳·보안·인증서. 설정 문구는 이 틀과 함께 받는다.
              {
                lazy: async () => {
                  const [m] = await Promise.all([
                    import("@/settings/SettingsLayout"),
                    import("@/settings/strings").then((s) => s.loadSettingsStrings()),
                  ]);
                  return { Component: m.SettingsLayout };
                },
                children: [
                  {
                    path: "settings",
                    lazy: page(() => import("@/settings/SettingsPage"), "SettingsPage"),
                  },
                  // 설정의 장(계획 110-9): 같은 화면이 주소로 장을 고른다
                  ...[
                    "settings/updates",
                    "settings/ha",
                    "settings/state-backup",
                    "settings/resources",
                    "settings/hardening",
                  ].map((path) => ({
                    path,
                    lazy: page(() => import("@/settings/SettingsPage"), "SettingsPage"),
                  })),
                  {
                    path: "settings/notifications",
                    lazy: page(
                      () => import("@/alerts/NotificationTargetsPage"),
                      "NotificationTargetsPage",
                    ),
                  },
                  // AI 도우미 설정(계획 84): 도우미 조각과 함께 받는다
                  {
                    path: "settings/ai",
                    lazy: () => import("@/assistant/load").then((m) => m.loadSettingsPage()),
                  },
                  {
                    path: "settings/security",
                    lazy: page(() => import("@/accounts/TwoFactorPages"), "SecurityPage"),
                  },
                  // ACME 인증서(계획 73): 보안 탭의 보기
                  { path: "settings/certificates", lazy: declarativePage("CertificatesPage") },
                  // 디스크 암호화 키 공급자(계획 103): 화면과 문구를 열 때 받는다
                  {
                    path: "settings/key-providers",
                    lazy: async () => {
                      const [m] = await Promise.all([
                        import("@/encryption/KeyProvidersPage"),
                        import("@/encryption/strings").then((s) => s.loadKeyProviderStrings()),
                      ]);
                      return { Component: m.KeyProvidersPage };
                    },
                  },
                  // 라이선스(계획 119 — 설정 목차의 한 항목, 옛 `/settings/subscription`은 넘기기)
                  {
                    path: "settings/license",
                    lazy: page(() => import("@/settings/LicensePage"), "LicensePage"),
                  },
                ],
              },
              {
                path: "settings/users",
                lazy: page(() => import("@/accounts/UsersPage"), "UsersPage"),
              },
              {
                path: "settings/realms",
                lazy: page(() => import("@/realms/RealmsPage"), "RealmsPage"),
              },
              {
                path: "settings/roles",
                lazy: page(() => import("@/permissions/RolesPage"), "RolesPage"),
              },
              {
                path: "settings/groups",
                lazy: page(() => import("@/permissions/GroupsPage"), "GroupsPage"),
              },
              {
                path: "settings/account",
                lazy: page(() => import("@/accounts/TwoFactorPages"), "AccountPage"),
              },
              {
                path: "settings/tokens",
                lazy: page(() => import("@/accounts/TokensPage"), "TokensPage"),
              },
              ...LEGACY_REDIRECTS.map((redirect) => ({
                path: redirect.from.slice(1),
                element: <Redirect redirect={redirect} />,
              })),
              { path: "*", element: <NotFoundPage /> },
            ]),
          },
        ],
      },
    ],
  },
];

const routes = () => createBrowserRouter(appRoutes);

export function App() {
  const [queryClient] = useState(createQueryClient);
  const [router] = useState(routes);
  return (
    <ThemeProvider>
      <TooltipProvider delayDuration={300}>
        <QueryClientProvider client={queryClient}>
          <AuthProvider>
            <RouterProvider router={router} />
          </AuthProvider>
          <Toaster position="bottom-right" />
        </QueryClientProvider>
      </TooltipProvider>
    </ThemeProvider>
  );
}
