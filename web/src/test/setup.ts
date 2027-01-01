import "@testing-library/jest-dom/vitest";

import { cleanup } from "@testing-library/react";

import mapEn from "@/clusterMap/i18n/en.json";
import mapKo from "@/clusterMap/i18n/ko.json";
import dndEn from "@/dnd/i18n/en.json";
import dndKo from "@/dnd/i18n/ko.json";
import i18n from "@/i18n";
import mainEn from "@/i18n/en.json";
import mainKo from "@/i18n/ko.json";
import { resetAssistantEntry } from "@/layout/assistantEntry";
import { FakeXhr } from "@/test/fakeXhr";
import { server } from "@/test/server";
import builderEn from "@/vmBuilder/i18n/en.json";
import builderKo from "@/vmBuilder/i18n/ko.json";
import exportsEn from "@/exports/i18n/en.json";
import exportsKo from "@/exports/i18n/ko.json";
import vmwareEn from "@/vmware/i18n/en.json";
import vmwareKo from "@/vmware/i18n/ko.json";
import migrateEn from "@/migrate/i18n/en.json";
import migrateKo from "@/migrate/i18n/ko.json";
import historyEn from "@/history/i18n/en.json";
import historyKo from "@/history/i18n/ko.json";
import declarativeEn from "@/declarative/i18n/en.json";
import declarativeKo from "@/declarative/i18n/ko.json";
import certsEn from "@/certs/i18n/en.json";
import certsKo from "@/certs/i18n/ko.json";
import physicalEn from "@/physical/i18n/en.json";
import physicalKo from "@/physical/i18n/ko.json";
import drEn from "@/dr/i18n/en.json";
import drKo from "@/dr/i18n/ko.json";
import helpEn from "@/help/i18n/en.json";
import helpKo from "@/help/i18n/ko.json";
import auditEn from "@/audit/i18n/en.json";
import auditKo from "@/audit/i18n/ko.json";
import failuresEn from "@/tasks/failures/i18n/en.json";
import failuresKo from "@/tasks/failures/i18n/ko.json";
import settingsEn from "@/settings/i18n/en.json";
import settingsKo from "@/settings/i18n/ko.json";
import rulesEn from "@/rules/i18n/en.json";
import rulesKo from "@/rules/i18n/ko.json";
import hardwareEn from "@/hardware/i18n/en.json";
import hardwareKo from "@/hardware/i18n/ko.json";
import nodeLogsEn from "@/nodeLogs/i18n/en.json";
import nodeLogsKo from "@/nodeLogs/i18n/ko.json";
import diagnoseEn from "@/diagnose/i18n/en.json";
import diagnoseKo from "@/diagnose/i18n/ko.json";
import capacityEn from "@/capacity/i18n/en.json";
import haPreviewEn from "@/ha-preview/i18n/en.json";
import haPreviewKo from "@/ha-preview/i18n/ko.json";
import capacityKo from "@/capacity/i18n/ko.json";
import inventoryEn from "@/inventory/i18n/en.json";
import inventoryKo from "@/inventory/i18n/ko.json";
import assistantEn from "@/assistant/i18n/en.json";
import assistantKo from "@/assistant/i18n/ko.json";
import usageEn from "@/usage/i18n/en.json";
import usageKo from "@/usage/i18n/ko.json";
import kubernetesEn from "@/kubernetes/i18n/en.json";
import kubernetesKo from "@/kubernetes/i18n/ko.json";
import flowsEn from "@/flows/i18n/en.json";
import flowsKo from "@/flows/i18n/ko.json";
import composerEn from "@/composer/i18n/en.json";
import composerKo from "@/composer/i18n/ko.json";
import fleetEn from "@/fleet/i18n/en.json";
import fleetKo from "@/fleet/i18n/ko.json";
import energyEn from "@/energy/i18n/en.json";
import energyKo from "@/energy/i18n/ko.json";
import sanEn from "@/storage/i18n/en.json";
import sanKo from "@/storage/i18n/ko.json";
import homeEditEn from "@/dashboard/edit/i18n/en.json";
import homeEditKo from "@/dashboard/edit/i18n/ko.json";
import accessCreateEn from "@/accounts/create/i18n/en.json";
import accessCreateKo from "@/accounts/create/i18n/ko.json";
import netCreateEn from "@/networks/create/i18n/en.json";
import netCreateKo from "@/networks/create/i18n/ko.json";
import netGuideEn from "@/networks/guide/i18n/en.json";
import pageGuideEn from "@/guide/i18n/en.json";
import pageGuideKo from "@/guide/i18n/ko.json";
import poolKindsEn from "@/storage/kinds/i18n/en.json";
import poolKindsKo from "@/storage/kinds/i18n/ko.json";
import storageBalanceEn from "@/storage/balance/i18n/en.json";
import storageBalanceKo from "@/storage/balance/i18n/ko.json";
import netGuideKo from "@/networks/guide/i18n/ko.json";
import alertCreateEn from "@/alerts/create/i18n/en.json";
import alertCreateKo from "@/alerts/create/i18n/ko.json";
import placementCreateEn from "@/placement/create/i18n/en.json";
import placementCreateKo from "@/placement/create/i18n/ko.json";
import certCreateEn from "@/certs/create/i18n/en.json";
import certCreateKo from "@/certs/create/i18n/ko.json";
import connCreateEn from "@/remotes/create/i18n/en.json";
import connCreateKo from "@/remotes/create/i18n/ko.json";
import protectCreateEn from "@/backups/create/i18n/en.json";
import protectCreateKo from "@/backups/create/i18n/ko.json";
import setupCreateEn from "@/setup/i18n/en.json";
import setupCreateKo from "@/setup/i18n/ko.json";
import sdnAutoEn from "@/sdn/auto/i18n/en.json";
import sdnAutoKo from "@/sdn/auto/i18n/ko.json";
import vmSideCreateEn from "@/templates/create/i18n/en.json";
import vmSideCreateKo from "@/templates/create/i18n/ko.json";
import migrateCreateEn from "@/migrate/create/i18n/en.json";
import migrateCreateKo from "@/migrate/create/i18n/ko.json";
import gpuEn from "@/gpu/i18n/en.json";
import gpuKo from "@/gpu/i18n/ko.json";
import nodeGroupsEn from "@/nodeGroups/i18n/en.json";
import nodeGroupsKo from "@/nodeGroups/i18n/ko.json";
import gpuUseEn from "@/gpu/use/i18n/en.json";
import gpuUseKo from "@/gpu/use/i18n/ko.json";
import keyProvidersEn from "@/encryption/i18n/en.json";
import keyProvidersKo from "@/encryption/i18n/ko.json";
import ftEn from "@/vms/ft/i18n/en.json";
import ftKo from "@/vms/ft/i18n/ko.json";
import usbEn from "@/usb/i18n/en.json";
import usbKo from "@/usb/i18n/ko.json";
import lbTlsEn from "@/lb/tls/i18n/en.json";
import lbTlsKo from "@/lb/tls/i18n/ko.json";
import routerBgpEn from "@/routing/bgp/i18n/en.json";
import routerBgpKo from "@/routing/bgp/i18n/ko.json";
import mirrorsEn from "@/sdn/mirrors/i18n/en.json";
import mirrorsKo from "@/sdn/mirrors/i18n/ko.json";
import patchesEn from "@/patches/i18n/en.json";
import patchesKo from "@/patches/i18n/ko.json";
import ransomwareEn from "@/ransomware/i18n/en.json";
import ransomwareKo from "@/ransomware/i18n/ko.json";
import remediationEn from "@/remediations/i18n/en.json";
import remediationKo from "@/remediations/i18n/ko.json";
import recoveryProofsEn from "@/recoveryProofs/i18n/en.json";
import recoveryProofsKo from "@/recoveryProofs/i18n/ko.json";
import snapshotsEn from "@/snapshots/i18n/en.json";
import snapshotsKo from "@/snapshots/i18n/ko.json";
import sharesEn from "@/shares/i18n/en.json";
import sharesKo from "@/shares/i18n/ko.json";
import bucketsEn from "@/buckets/i18n/en.json";
import bucketsKo from "@/buckets/i18n/ko.json";
import rehearsalEn from "@/rehearsal/i18n/en.json";
import rehearsalKo from "@/rehearsal/i18n/ko.json";
import securityEn from "@/security/i18n/en.json";
import securityKo from "@/security/i18n/ko.json";
import stateHintsEn from "@/stateHints/i18n/en.json";
import stateHintsKo from "@/stateHints/i18n/ko.json";

// 늦게 받는 문구(첫 화면 묶음도 언어마다 늦게 받는다 — `i18n/index.ts`, 클러스터 지도 — `clusterMap/strings.ts`, 끌기 틀 — `dnd/strings.ts`, VM 빌더 —
// `vmBuilder/strings.ts`, VMware 이전 — `vmware/strings.ts`, 이전·가져오기 — `migrate/strings.ts`, VM 내보내기 — `exports/strings.ts`, 설정 기록·선언 묶음·인증서 —
// `declarative/strings.ts`, 운영자 대시보드 — `physical/strings.ts`, 경보 조건 빌더 — `rules/strings.ts`)도 시험에서는 처음부터 둔다.
for (const [en, ko] of [
  [mainEn, mainKo],
  [mapEn, mapKo],
  [dndEn, dndKo],
  [builderEn, builderKo],
  [vmwareEn, vmwareKo],
  [migrateEn, migrateKo],
  [exportsEn, exportsKo],
  [historyEn, historyKo],
  [declarativeEn, declarativeKo],
  [certsEn, certsKo],
  [physicalEn, physicalKo],
  [drEn, drKo],
  [helpEn, helpKo],
  [failuresEn, failuresKo],
  [auditEn, auditKo],
  [settingsEn, settingsKo],
  [rulesEn, rulesKo],
  [hardwareEn, hardwareKo],
  [nodeLogsEn, nodeLogsKo],
  [diagnoseEn, diagnoseKo],
  [capacityEn, capacityKo],
  [haPreviewEn, haPreviewKo],
  [inventoryEn, inventoryKo],
  [assistantEn, assistantKo],
  [usageEn, usageKo],
  [kubernetesEn, kubernetesKo],
  [flowsEn, flowsKo],
  [composerEn, composerKo],
  [poolKindsEn, poolKindsKo],
  [storageBalanceEn, storageBalanceKo],
  [pageGuideEn, pageGuideKo],
  [fleetEn, fleetKo],
  [energyEn, energyKo],
  [sanEn, sanKo],
  [homeEditEn, homeEditKo],
  [netCreateEn, netCreateKo],
  [netGuideEn, netGuideKo],
  [placementCreateEn, placementCreateKo],
  [alertCreateEn, alertCreateKo],
  [certCreateEn, certCreateKo],
  [connCreateEn, connCreateKo],
  [protectCreateEn, protectCreateKo],
  [setupCreateEn, setupCreateKo],
  [sdnAutoEn, sdnAutoKo],
  [vmSideCreateEn, vmSideCreateKo],
  [migrateCreateEn, migrateCreateKo],
  [gpuEn, gpuKo],
  [nodeGroupsEn, nodeGroupsKo],
  [gpuUseEn, gpuUseKo],
  [keyProvidersEn, keyProvidersKo],
  [securityEn, securityKo],
  [stateHintsEn, stateHintsKo],
  [ftEn, ftKo],
  [rehearsalEn, rehearsalKo],
  [lbTlsEn, lbTlsKo],
  [mirrorsEn, mirrorsKo],
  [patchesEn, patchesKo],
  [recoveryProofsEn, recoveryProofsKo],
  [snapshotsEn, snapshotsKo],
  [ransomwareEn, ransomwareKo],
  [remediationEn, remediationKo],
  [sharesEn, sharesKo],
  [bucketsEn, bucketsKo],
  [routerBgpEn, routerBgpKo],
  [usbEn, usbKo],
] as const) {
  i18n.addResourceBundle("en", "translation", en, false, false);
  i18n.addResourceBundle("ko", "translation", ko, false, false);
}
// 흐름 만들기 문구(맨 위 `create` — 흐름 묶음끼리 깊게 합친다, 만들기 개편 설계 §12)
for (const [en, ko] of [[accessCreateEn, accessCreateKo]] as const) {
  i18n.addResourceBundle("en", "translation", en, true, false);
  i18n.addResourceBundle("ko", "translation", ko, true, false);
}

// uPlot은 캔버스를 쓰므로 jsdom에서 그리지 않는다. 차트는 받은 선 이름만 보이는 가짜다(설계 §13).
vi.mock("@/charts/TimeChart", () => ({
  default: ({ lines }: { lines: { label: string }[] }) =>
    lines.map((line) => line.label).join(", "),
}));

// jsdom에는 matchMedia가 없다(테마가 시스템 설정을 읽는다).
window.matchMedia ??= (query: string) =>
  ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }) as MediaQueryList;

// jsdom에는 ResizeObserver가 없다(Radix 컴포넌트가 크기를 잰다).
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

beforeAll(() => server.listen({ onUnhandledRequest: "error" }));
beforeEach(async () => {
  await i18n.changeLanguage("en");
  // 앞 테스트의 요청이 남아 있으면 "XHR을 보내지 않았다"를 확인할 수 없다.
  FakeXhr.last = undefined;
});
afterEach(() => {
  cleanup();
  server.resetHandlers();
  // 화면 설정을 서버와 맞춘 표시(계획 161): 남으면 다음 시험이 localStorage에 둔 값을 "서버에서 지운 것"으로 보고 지운다
  Object.keys(window.localStorage)
    .filter((key) => key === "opl.sync" || key.startsWith("opl.sync."))
    .forEach((key) => window.localStorage.removeItem(key));
  // 도우미 서랍의 열림은 모듈 상태다 — 다음 시험으로 넘어가지 않게 한다
  resetAssistantEntry();
});
afterAll(() => server.close());
// sonner는 닫은 알림을 200ms 뒤에야 지운다 — 파일의 마지막 시험이 알림을 닫고 곧바로 환경이 내려가면 그 타이머가
// window 없이 돌아 "window is not defined"(처리 안 된 오류)로 실행 전체가 실패한다. 타이머가 다 돌 때까지 기다린다.
afterAll(async () => {
  if (!vi.isFakeTimers()) await new Promise((resolve) => setTimeout(resolve, 250));
});
