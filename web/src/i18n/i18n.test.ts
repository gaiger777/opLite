import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import type { AlertCondition } from "@/alerts/alerts";
import { ApiError, NetworkError } from "@/api/client";
import mapEn from "@/clusterMap/i18n/en.json";
import mapKo from "@/clusterMap/i18n/ko.json";
import dndEn from "@/dnd/i18n/en.json";
import dndKo from "@/dnd/i18n/ko.json";
import en from "@/i18n/en.json";
import { errorMessage, FIXED_MESSAGE } from "@/i18n/errors";
import { problemText } from "@/vmBuilder/labels";
import i18n from "@/i18n";
import ko from "@/i18n/ko.json";
import settingsEn from "@/settings/i18n/en.json";
import settingsKo from "@/settings/i18n/ko.json";
import rulesEn from "@/rules/i18n/en.json";
import rulesKo from "@/rules/i18n/ko.json";
import hardwareEn from "@/hardware/i18n/en.json";
import hardwareKo from "@/hardware/i18n/ko.json";
import builderEn from "@/vmBuilder/i18n/en.json";
import builderKo from "@/vmBuilder/i18n/ko.json";
import exportsEn from "@/exports/i18n/en.json";
import exportsKo from "@/exports/i18n/ko.json";
import lbProxyEn from "@/lb/proxy/i18n/en.json";
import lbProxyKo from "@/lb/proxy/i18n/ko.json";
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
import capacityEn from "@/capacity/i18n/en.json";
import haPreviewEn from "@/ha-preview/i18n/en.json";
import haPreviewKo from "@/ha-preview/i18n/ko.json";
import capacityKo from "@/capacity/i18n/ko.json";
import { HW_KINDS } from "@/rules/tree";
import inventoryEn from "@/inventory/i18n/en.json";
import inventoryKo from "@/inventory/i18n/ko.json";
import usageEn from "@/usage/i18n/en.json";
import usageKo from "@/usage/i18n/ko.json";
import kubernetesEn from "@/kubernetes/i18n/en.json";
import kubernetesKo from "@/kubernetes/i18n/ko.json";
import flowsEn from "@/flows/i18n/en.json";
import flowsKo from "@/flows/i18n/ko.json";
import fleetEn from "@/fleet/i18n/en.json";
import fleetKo from "@/fleet/i18n/ko.json";
import sanEn from "@/storage/i18n/en.json";
import sanKo from "@/storage/i18n/ko.json";
import homeEditEn from "@/dashboard/edit/i18n/en.json";
import homeEditKo from "@/dashboard/edit/i18n/ko.json";
import storageCreateEn from "@/storage/create/i18n/en.json";
import storageCreateKo from "@/storage/create/i18n/ko.json";
import accessCreateEn from "@/accounts/create/i18n/en.json";
import accessCreateKo from "@/accounts/create/i18n/ko.json";
import netCreateEn from "@/networks/create/i18n/en.json";
import netCreateKo from "@/networks/create/i18n/ko.json";
import netGuideEn from "@/networks/guide/i18n/en.json";
import netGuideKo from "@/networks/guide/i18n/ko.json";
import placementCreateEn from "@/placement/create/i18n/en.json";
import placementCreateKo from "@/placement/create/i18n/ko.json";
import alertCreateEn from "@/alerts/create/i18n/en.json";
import alertCreateKo from "@/alerts/create/i18n/ko.json";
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
import sharesEn from "@/shares/i18n/en.json";
import sharesKo from "@/shares/i18n/ko.json";
import bucketsEn from "@/buckets/i18n/en.json";
import bucketsKo from "@/buckets/i18n/ko.json";
import nodeGroupsEn from "@/nodeGroups/i18n/en.json";
import nodeGroupsKo from "@/nodeGroups/i18n/ko.json";
import keyProvidersEn from "@/encryption/i18n/en.json";
import keyProvidersKo from "@/encryption/i18n/ko.json";
import securityEn from "@/security/i18n/en.json";
import securityKo from "@/security/i18n/ko.json";
import stateHintsEn from "@/stateHints/i18n/en.json";
import stateHintsKo from "@/stateHints/i18n/ko.json";
import pageGuideEn from "@/guide/i18n/en.json";
import pageGuideKo from "@/guide/i18n/ko.json";
import roleMenusEn from "@/roleMenus/i18n/en.json";
import roleMenusKo from "@/roleMenus/i18n/ko.json";
import poolKindsEn from "@/storage/kinds/i18n/en.json";
import poolKindsKo from "@/storage/kinds/i18n/ko.json";

function keys(value: unknown, prefix = ""): string[] {
  if (typeof value !== "object" || value === null) {
    return [prefix];
  }
  return Object.entries(value).flatMap(([k, v]) => keys(v, prefix ? `${prefix}.${k}` : k));
}

it("names every kind of task", () => {
  const schema = Object.values(
    import.meta.glob<string>("/src/api/schema.d.ts", {
      query: "?raw",
      import: "default",
      eager: true,
    }),
  )[0]!;
  const start = schema.indexOf("\n        TaskOp:");
  // 같은 들여쓰기의 다음 이름까지
  const op = /^\n {8}TaskOp:.*?(?=\n {8}(?:\/\*\*|\w+:))/s.exec(schema.slice(start))![0];
  const kinds = [...op.matchAll(/kind: "([a-z0-9-]+)"/g)].map((m) => m[1]!);
  expect(kinds.length).toBeGreaterThan(100);
  expect(kinds.filter((k) => !Object.hasOwn(ko.tasks.kind, k))).toEqual([]);
  expect(kinds.filter((k) => !Object.hasOwn(ko.tasks.op, k) && k !== "apply")).toEqual([]);
});

it("has the same keys in every language", () => {
  expect(keys(ko).sort()).toEqual(keys(en).sort());
  // 늦게 받는 클러스터 지도 문구(`clusterMap/strings.ts`)도
  expect(keys(mapKo).sort()).toEqual(keys(mapEn).sort());
  expect(Object.keys(mapEn)).toEqual(["clusterMap"]);
  expect(Object.keys(en)).not.toContain("clusterMap");
  // 끌기 틀(`dnd/strings.ts`)과 VM 빌더(`vmBuilder/strings.ts`) 문구도
  expect(keys(dndKo).sort()).toEqual(keys(dndEn).sort());
  expect(keys(builderKo).sort()).toEqual(keys(builderEn).sort());
  expect(Object.keys(dndEn)).toEqual(["dnd"]);
  expect(Object.keys(builderEn)).toEqual(["vmBuilder"]);
  expect(Object.keys(en)).not.toContain("dnd");
  expect(Object.keys(en)).not.toContain("vmBuilder");
  // VMware 이전(`vmware/strings.ts`)과 VM 내보내기(`exports/strings.ts`) 문구도(계획 72)
  expect(keys(vmwareKo).sort()).toEqual(keys(vmwareEn).sort());
  expect(keys(exportsKo).sort()).toEqual(keys(exportsEn).sort());
  // 부하 분산 프록시(`lb/proxy/strings.ts`) 문구도(계획 178-2)
  expect(keys(lbProxyKo).sort()).toEqual(keys(lbProxyEn).sort());
  expect(Object.keys(vmwareEn)).toEqual(["vmware"]);
  expect(Object.keys(exportsEn)).toEqual(["vmExports"]);
  expect(Object.keys(en)).not.toContain("vmware");
  expect(Object.keys(en)).not.toContain("vmExports");
  // 설정 기록·선언 묶음·인증서(계획 73 — `declarative/strings.ts`)
  for (const [one, two, top] of [
    [historyEn, historyKo, "history"],
    [declarativeEn, declarativeKo, "declarative"],
    [certsEn, certsKo, "certs"],
    // 운영자 대시보드(계획 75 — `physical/strings.ts`)
    [physicalEn, physicalKo, "physical"],
    // DR(계획 76 — `dr/strings.ts`)
    [drEn, drKo, "dr"],
    // 도움말 패널·그림(계획 77-4 — `help/strings.ts`)
    [helpEn, helpKo, "helpInfo"],
    // 설정 화면(계획 80-8 — `settings/strings.ts`)
    [settingsEn, settingsKo, "settingsUi"],
    // 경보 조건 빌더(계획 82-3 — `rules/strings.ts`)
    [rulesEn, rulesKo, "rules"],
    // 노드 하드웨어 탭(계획 82-6 — `hardware/strings.ts`)
    [hardwareEn, hardwareKo, "hardwareUi"],
    // 이전·가져오기(계획 80-7 — `migrate/strings.ts`)
    [migrateEn, migrateKo, "migrations"],
    // 용량 예측·HA 대비·시뮬레이션(계획 81 — `capacity/strings.ts`)
    [capacityEn, capacityKo, "capacityPlan"],
    // 장애 미리보기(계획 117 — `ha-preview/strings.ts`)
    [haPreviewEn, haPreviewKo, "haPreview"],
    // 통합 폴더 화면·권한 주기(계획 83 — `inventory/strings.ts`)
    [inventoryEn, inventoryKo, "inventory"],
    // 사용량(계획 87 — `usage/strings.ts`)
    [usageEn, usageKo, "usage"],
    // 쿠버네티스 보기(계획 88-10 — `kubernetes/strings.ts`)
    [kubernetesEn, kubernetesKo, "kubernetes"],
    // 흐름 관측 → 보안 그룹 제안(계획 89 — `flows/strings.ts`)
    [flowsEn, flowsKo, "flows"],
    // 전체 클러스터(계획 90-4 — `fleet/strings.ts`)
    [fleetEn, fleetKo, "fleet"],
    // SAN — CHAP·추가 포털·공유 VG·qcow2 공유 LVM·스냅샷 예약(계획 91-5 — `storage/sanStrings.ts`)
    [sanEn, sanKo, "san"],
    // 대시보드 편집 모드(`dashboard/edit/strings.ts`)
    [homeEditEn, homeEditKo, "homeEdit"],
    // 스토리지 만들기 흐름(만들기 개편 CX-3 — `storage/create/load.ts`)
    [storageCreateEn, storageCreateKo, "storageCreate"],
    // 네트워크 만들기 흐름(CX-4 — `networks/create/strings.ts`)
    [netCreateEn, netCreateKo, "netCreate"],
    // 네트워크 쉽게 보기(용어 그림 설명 — `networks/guide/strings.ts`)
    [netGuideEn, netGuideKo, "netGuide"],
    // 배치 규칙 만들기 흐름(CX-7 — `placement/create/load.ts`)
    [placementCreateEn, placementCreateKo, "placementCreate"],
    // 경보 규칙·알림 대상 만들기(CX-7 — `alerts/create/strings.ts`)
    [alertCreateEn, alertCreateKo, "alertCreate"],
    // 인증서·연결 만들기 흐름(CX-8 — `certs/create/load.ts`·`remotes/create/load.ts`)
    [certCreateEn, certCreateKo, "certCreate"],
    [connCreateEn, connCreateKo, "connCreate"],
    // 보호 만들기 흐름(CX-6 — `backups/create/strings.ts`)
    [protectCreateEn, protectCreateKo, "protectCreate"],
    // Ceph·SDN 세우기와 Ceph 빠른 카드(CX-11 — `setup/strings.ts`)
    [setupCreateEn, setupCreateKo, "setupCreate"],
    // SDN 켜기·자동 관리(계획 92-4 — `sdn/auto/strings.ts`)
    [sdnAutoEn, sdnAutoKo, "sdnAuto"],
    // VM 곁 만들기 흐름(CX-9 — `templates/create/strings.ts`)
    [vmSideCreateEn, vmSideCreateKo, "vmSideCreate"],
    // 새 이전 작성기(CX-10 — `migrate/create/strings.ts`)
    [migrateCreateEn, migrateCreateKo, "migrateCreate"],
    // GPU 화면·탭과 노드 그룹(계획 94-8a — `gpu/strings.ts`·`nodeGroups/strings.ts`)
    [gpuEn, gpuKo, "gpu"],
    [nodeGroupsEn, nodeGroupsKo, "nodeGroups"],
    // 공유 폴더(계획 194 — `shares/strings.ts`)
    [sharesEn, sharesKo, "shares"],
    // S3 버킷(계획 195 — `buckets/strings.ts`)
    [bucketsEn, bucketsKo, "buckets"],
    // 키 공급자 화면(계획 103 — `encryption/strings.ts`)
    [keyProvidersEn, keyProvidersKo, "keyProviders"],
    // 보안 기준 점검 화면(계획 104 — `security/strings.ts`)
    [securityEn, securityKo, "securityBaseline"],
    [stateHintsEn, stateHintsKo, "stateHints"],
    // 스토리지 종류 안내·"이 화면" 안내(계획 116 — `storage/kinds/strings.ts`·`guide/strings.ts`)
    [poolKindsEn, poolKindsKo, "poolKinds"],
    [pageGuideEn, pageGuideKo, "pageGuide"],
    // 역할별 메뉴(`roleMenus/strings.ts`)
    [roleMenusEn, roleMenusKo, "roleMenus"],
  ] as const) {
    expect(keys(two).sort()).toEqual(keys(one).sort());
    expect(Object.keys(one)).toEqual([top]);
    expect(Object.keys(en)).not.toContain(top);
  }
  // 흐름 만들기 문구(만들기 개편 설계 §12 — 맨 위 `create`, 기본 묶음의 `create.*`(머리 "+" 메뉴)와 깊게 합친다): 계정·접근(CX-5)
  for (const [one, two] of [[accessCreateEn, accessCreateKo]] as const) {
    expect(keys(two).sort()).toEqual(keys(one).sort());
    expect(Object.keys(one)).toEqual(["create"]);
    for (const kind of Object.keys(one.create)) {
      expect(Object.keys(en.create)).not.toContain(kind);
    }
  }
});

// `common.*`으로 옮긴 키. 같은 뜻의 개별 키를 다시 만들지 않는다.
const MOVED_TO_COMMON = [
  "confirm.cancel",
  "users.save",
  "vmForm.save",
  "tokens.done",
  "tasks.node",
  "tasks.stateColumn",
  "dashboard.state",
  ...["vms", "volumes", "pools", "networks", "users", "tokens"].map((s) => `${s}.create`),
  ...["snapshots", "volumes", "pools", "networks", "users", "tokens"].map((s) => `${s}.delete`),
  ...["volumes", "pools", "networks", "tokens"].map((s) => `${s}.deleteNamed`),
  ...["vms", "snapshots", "volumes", "pools", "networks", "nodes", "users", "tokens"].map(
    (s) => `${s}.name`,
  ),
  ...["vms", "volumes", "nodes"].map((s) => `${s}.state`),
  ...["vms", "volumes"].map((s) => `${s}.node`),
];

/** 경보 조건 종류 모두(타입이 빠짐·남음을 잡는다) — 규칙 목록 이름은 `alerts.kind.*`, 없으면 빌더 `rules.kindNames.*` */
const ALERT_KINDS: Record<Exclude<AlertCondition["kind"], "all" | "any" | "not">, true> = {
  apply_set_drift: true,
  audit_chain_broken: true,
  audit_retention_short: true,
  audit_write_failed: true,
  security_advisory: true,
  backup_job_failed: true,
  backup_store_unavailable: true,
  backup_suspicious: true,
  backup_verify_failed: true,
  bond_degraded: true,
  capacity_runway: true,
  ceph_fs_down: true,
  ceph_fs_no_standby: true,
  certificate_expiring: true,
  certificate_renew_failed: true,
  dhcp_failing: true,
  dr_replica_failed: true,
  dr_rpo_exceeded: true,
  dr_run_failed: true,
  dr_source_returned: true,
  flow_denied: true,
  ft_failover: true,
  ft_seed_failed: true,
  ft_unprotected: true,
  gpu_ecc_uncorrectable: true,
  gpu_missing: true,
  gpu_pool_exhausted: true,
  gpu_temperature: true,
  gpu_xid: true,
  ha_capacity_insufficient: true,
  ha_check_observed: true,
  ha_recovery: true,
  hw_bmc_unreachable: true,
  hw_disk_failing: true,
  hw_event: true,
  hw_fan_failed: true,
  hw_memory_errors: true,
  hw_psu_failed: true,
  hw_psu_redundancy_lost: true,
  hw_raid_degraded: true,
  hw_sensor: true,
  hw_temperature: true,
  key_provider_unreachable: true,
  node_joined: true,
  node_exec_log_tampered: true,
  ca_request_waiting: true,
  node_secrets_locked: true,
  wire_encryption_failed: true,
  port_mirror_failed: true,
  router_bgp_down: true,
  evpn_down: true,
  os_security_updates: true,
  usb_disconnected: true,
  share_nearly_full: true,
  ransomware_suspected: true,
  remediation_waiting: true,
  vm_trust_violated: true,
  s3_down: true,
  s3_gateway_down: true,
  share_failed: true,
  bucket_nearly_full: true,
  bucket_key_expiring: true,
  node_fc_port_down: true,
  node_link_down: true,
  node_lockdown_overridden: true,
  node_metric: true,
  node_offline: true,
  node_power_off: true,
  node_trust_unapproved: true,
  node_unknown_executable: true,
  node_unstable: true,
  node_untrusted: true,
  node_wake_failed: true,
  overcommit_exceeded: true,
  pool_lock_host_conflict: true,
  pool_path_down: true,
  pool_usage: true,
  recovery_check_failed: true,
  recovery_proof_failed: true,
  recovery_proof_overdue: true,
  sdn_auto_failed: true,
  sdn_central_down: true,
  sdn_chassis_down: true,
  sdn_gateway_failover: true,
  sdn_gateway_unavailable: true,
  sdn_lb_member_down: true,
  sdn_lb_no_members: true,
  sdn_lb_autoscale_max: true,
  sdn_lb_certificate_expiring: true,
  sdn_lb_server_errors: true,
  sdn_physnet_not_ready: true,
  sdn_quorum_lost: true,
  sdn_sync_failed: true,
  task_failed: true,
  token_expiring: true,
  remote_token_expiring: true,
  realm_credential_expiring: true,
  token_reuse_detected: true,
  vm_failed: true,
  vm_metric: true,
};

it("names every alert condition kind (main strings or builder strings, as `kindName` looks)", () => {
  for (const [main, rules] of [
    [ko, rulesKo],
    [en, rulesEn],
  ] as const) {
    const named = [...Object.keys(main.alerts.kind), ...Object.keys(rules.rules.kindNames)];
    expect(Object.keys(ALERT_KINDS).filter((k) => !named.includes(k))).toEqual([]);
  }
});

it("names the hardware alert kinds and metrics in the main strings (plan 82 review 1)", () => {
  // 규칙 목록·활성 경보·SDN/링크 카드가 `alerts.kind.*`를 바로 쓴다 — 빌더 문구를 받기 전에도 이름이 나오게.
  for (const lang of [ko, en]) {
    for (const k of HW_KINDS) {
      expect(lang.alerts.kind).toHaveProperty(k);
      expect(lang.alerts.condition).toHaveProperty(k);
    }
    expect(lang.alerts.metric).toHaveProperty("temp_max");
    expect(lang.alerts.metric).toHaveProperty("net_errors");
  }
  // 빌더 카드 이름과 같은 말(`kindName`이 `alerts.kind`를 먼저 본다)
  for (const k of HW_KINDS) {
    expect(en.alerts.kind[k]).toBe(rulesEn.rules.kindNames[k]);
    expect(ko.alerts.kind[k]).toBe(rulesKo.rules.kindNames[k]);
  }
});

it("keeps common words only under common", () => {
  for (const language of [en, ko]) {
    const present = keys(language);
    expect(MOVED_TO_COMMON.filter((key) => present.includes(key))).toEqual([]);
  }
  expect(en.common).toMatchObject({ cancel: "Cancel", deleteNamed: "Delete {{name}}" });
  expect(ko.common).toMatchObject({ cancel: "취소", deleteNamed: "{{name}} 삭제" });
});

/** `dir` 아래의 `.rs` 파일(시험 파일·`tests` 디렉터리는 빼고) */
function rustSources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const path = join(dir, e.name);
    if (e.isDirectory()) {
      return e.name === "tests" || e.name === "target" ? [] : rustSources(path);
    }
    return e.name.endsWith(".rs") && e.name !== "tests.rs" ? [path] : [];
  });
}

/**
 * 계획 77-1 리뷰 S7: 설명을 덧붙이지 않는 code(`FIXED_MESSAGE`)는 서버의 설명이 늘 글자 그대로여야 한다. 서버 코드에서
 * `"<code>", ` 바로 다음이 `format!`이나 변수(소문자 이름)면 이름·값이 든 설명이라 덧붙여야 한다 — 목록에서 뺀다.
 */
it("only skips the server detail for codes whose server message never changes", () => {
  const root = join(import.meta.dirname, "../../../crates");
  const dynamic: string[] = [];
  const seen = new Set<string>();
  for (const file of rustSources(root)) {
    const text = readFileSync(file, "utf8");
    for (const [, code = "", next] of text.matchAll(
      /"([a-z_0-9]+)",\s*(format!|[a-z_][a-z_0-9.]*)/g,
    )) {
      seen.add(code);
      if (FIXED_MESSAGE.has(code)) {
        dynamic.push(`${file.slice(root.length + 1)}: ${code} ${next}`);
      }
    }
    for (const [, code = ""] of text.matchAll(/"([a-z_0-9]+)",\s*"/g)) {
      seen.add(code);
    }
  }
  expect(dynamic).toEqual([]);
  // 서버에 없는 code(지워졌거나 잘못 적음)도 없다.
  expect([...FIXED_MESSAGE].filter((c) => !seen.has(c))).toEqual([]);
  // `forbidden`은 구체 설명을 주기도 하므로 덧붙이고, 기본 글("permission denied")만 뺀다.
  expect(
    errorMessage(
      i18n.t,
      new ApiError(403, "forbidden", "cannot grant privileges you do not hold: vm.power"),
    ),
  ).toContain("Details: cannot grant privileges you do not hold: vm.power");
  expect(errorMessage(i18n.t, new ApiError(403, "forbidden", "permission denied"))).not.toContain(
    "Details",
  );
});

it("translates API error codes and falls back to the server message", async () => {
  const t = i18n.t;
  // 번역이 서버 설명을 담지 않으면 설명을 "자세히"로 덧붙인다(계획 77).
  expect(errorMessage(t, new ApiError(409, "vm_running", "cannot delete VM"))).toBe(
    "Stop the VM first. Details: cannot delete VM",
  );
  // 늘 같은 설명(로그인 실패 등)은 덧붙이지 않는다.
  expect(errorMessage(t, new ApiError(401, "invalid_credentials", "invalid credentials"))).toBe(
    "Wrong username or password.",
  );
  // 서버 문장이 이미 "another SDN central task is running"이라 앞말을 되풀이하지 않는다(리뷰 1 #11).
  expect(
    errorMessage(
      t,
      new ApiError(409, "sdn_busy", "another SDN central task is running (task 019a)"),
    ),
  ).toBe("another SDN central task is running (task 019a)");
  expect(errorMessage(t, new ApiError(409, "no_node", "no node has bridge br0"))).toBe(
    "No node can run this VM: no node has bridge br0",
  );
  expect(errorMessage(t, new ApiError(429, "too_many_attempts", "try again in 30 seconds"))).toBe(
    "Too many attempts. Try again later. Details: try again in 30 seconds",
  );
  expect(
    errorMessage(t, new ApiError(409, "pool_unavailable", 'storage pool "nas" is not ready')),
  ).toBe('storage pool "nas" is not ready');
  expect(errorMessage(t, new ApiError(400, "machine_arch_mismatch", "virt on x86_64"))).toBe(
    "The machine type doesn't match the selected node's architecture. Details: virt on x86_64",
  );
  expect(
    errorMessage(t, new ApiError(409, "firewall_unsupported", 'node "n1" has no firewall')),
  ).toBe(
    'The node has no firewall (nftables) and cannot run VMs with security groups. Details: node "n1" has no firewall',
  );
  expect(errorMessage(t, new ApiError(409, "backup_not_ready", 'backup "b" is not ready'))).toBe(
    'The backup is not ready. Only finished backups can be restored or copied. Details: backup "b" is not ready',
  );
  expect(errorMessage(t, new ApiError(409, "job_disabled", 'backup job "n" is disabled'))).toBe(
    'The backup schedule is off. Turn on "Run on schedule" first. Details: backup job "n" is disabled',
  );
  expect(errorMessage(t, new ApiError(400, "invalid_ova", "the OVA has no .ovf file"))).toBe(
    "The file is not a usable OVA: the OVA has no .ovf file",
  );
  expect(
    errorMessage(t, new ApiError(409, "placement_rule", 'node "b" breaks placement rules: spread')),
  ).toBe('Placement rules leave no node for this VM: node "b" breaks placement rules: spread');
  expect(
    errorMessage(
      t,
      new ApiError(
        409,
        "restart_required",
        'cannot migrate VM "web": cloud-init changed while running',
      ),
    ),
  ).toBe(
    'The VM must be restarted first: cannot migrate VM "web": cloud-init changed while running',
  );
  expect(
    errorMessage(
      t,
      new ApiError(409, "template_in_use", 'template "tmpl" has 1 linked clone(s) (web-1)'),
    ),
  ).toBe(
    'The template still has linked clones. Delete or flatten them first: template "tmpl" has 1 linked clone(s) (web-1)',
  );
  expect(
    errorMessage(
      t,
      new ApiError(
        409,
        "tpm_state_unavailable",
        'the TPM state of VM "win" is on node "a" (offline)',
      ),
    ),
  ).toBe(
    'The VM cannot start because its TPM state is not available: the TPM state of VM "win" is on node "a" (offline)',
  );
  expect(
    errorMessage(t, new ApiError(409, "guest_agent_unavailable", 'VM "win" has no guest agent')),
  ).toBe('The guest agent cannot be used: VM "win" has no guest agent');
  // 서버의 설명은 CLI 명령을 말하므로 웹의 길을 알린다.
  expect(
    errorMessage(t, new ApiError(409, "firmware_reset_required", "vm set win --reset-uefi-vars")),
  ).toMatch(/^The VM has UEFI variables .* "Reset firmware" on the VM page/);
  expect(errorMessage(t, new ApiError(409, "cluster_upgrading", 'node "b" lacks vtpm'))).toBe(
    'The cluster is being upgraded: node "b" lacks vtpm',
  );
  // HA 용량 예약은 서버의 셈으로 남은 자리를 알린다(details가 없으면 앞 문장만).
  const capacity = { capacity_mib: 16384, reserve_mib: 8192, used_mib: 7168, need_mib: 2048 };
  expect(errorMessage(t, new ApiError(409, "ha_capacity", "x", capacity))).toBe(
    "Starting this HA VM would use memory reserved for HA recovery. It needs 2 GiB, but only 1 GiB of 16 GiB is left outside the 8 GiB reserve.",
  );
  expect(errorMessage(t, new ApiError(409, "ha_capacity", "x"))).toBe(
    "Starting this HA VM would use memory reserved for HA recovery. Details: x",
  );
  expect(errorMessage(t, new ApiError(400, "invalid_request", "memory_mib must be > 0"))).toBe(
    "memory_mib must be > 0",
  );
  expect(errorMessage(t, new NetworkError(new TypeError("Failed to fetch")))).toBe(
    "Cannot reach the server.",
  );
  // 코드 버그의 TypeError는 네트워크 오류로 숨기지 않는다.
  expect(errorMessage(t, new TypeError("x is undefined"))).toBe("x is undefined");
  await i18n.changeLanguage("ko");
  expect(errorMessage(i18n.t, new ApiError(409, "vm_running", "x"))).toBe(
    "먼저 VM을 정지하세요. 상세 정보: x",
  );
});

it("shows untranslated server messages verbatim", () => {
  const message = "a {{x}} b $t(errors.network) c";
  expect(errorMessage(i18n.t, new ApiError(400, "invalid_request", message))).toBe(message);
});

it("keeps <html lang> in sync with the language", async () => {
  await i18n.changeLanguage("ko");
  expect(document.documentElement.lang).toBe("ko");
  await i18n.changeLanguage("en");
  expect(document.documentElement.lang).toBe("en");
});

it("words routing in Korean like the English and with a particle that fits any name", () => {
  // 리뷰 2 웹 m7: "주인"은 en "active"와 맞지 않고, "{{physnet}}이"는 `ext`에서 "ext이"가 된다.
  expect(ko.router.activeNow).toBe("활성");
  expect(ko.router.standby).toBe("대기");
  expect(ko.sdn.physnet.noNode).not.toMatch(/\}\}이 /);
  // 서버의 까닭을 옮긴 글은 두 말 모두에 있다.
  expect(Object.keys(ko.routing.server)).toEqual(Object.keys(en.routing.server));
});

it("translates the plan-67 error codes (review 2 m2)", () => {
  const codes = [
    "qos_unsupported",
    "qos_dscp_needs_sdn",
    "invalid_qos",
    "invalid_load_balancer",
    "lb_network_not_routed",
    "lb_member_unreachable",
    "lb_in_use",
    "invalid_migration",
    "migration_in_progress",
    "migration_finished",
    "migration_not_running",
    "migration_bridge_laid",
    "network_migrating",
    "nic_network_live",
    "lockdown_peers_outside",
  ];
  for (const code of codes) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
  const t = i18n.getFixedT("ko");
  expect(
    errorMessage(t, new ApiError(409, "qos_unsupported", 'node "mac" cannot rate-limit NICs')),
  ).toBe(`${ko.errors.qos_unsupported} 상세 정보: node "mac" cannot rate-limit NICs`);
  expect(errorMessage(t, new ApiError(400, "invalid_load_balancer", "listener tcp/80 twice"))).toBe(
    "로드 밸런서 설정이 올바르지 않습니다: listener tcp/80 twice",
  );
});

it("translates the declarative and history error codes in both languages", async () => {
  const stale = new ApiError(412, "plan_stale", 'vm "web" changed after the plan was made');
  const gone = new ApiError(404, "plan_not_found", "plan 019a not found");
  const t = i18n.getFixedT("ko");
  expect(errorMessage(t, stale)).toBe(
    '계획을 생성한 뒤 변경된 항목이 있습니다. 계획을 다시 생성해 검토하세요: vm "web" changed after the plan was made',
  );
  expect(errorMessage(t, gone)).toMatch(/^계획을 찾을 수 없습니다/);
  for (const code of [
    "plan_stale",
    "plan_not_found",
    "plan_blocked",
    "plan_not_started",
    "history_unavailable",
    "manifest_unsupported",
    "http01_unavailable",
    "apply_set_too_large",
  ]) {
    expect(i18n.getFixedT("en")(`errors.${code}`)).not.toBe(`errors.${code}`);
    expect(i18n.getFixedT("ko")(`errors.${code}`)).not.toBe(`errors.${code}`);
  }
});

// 첫 화면 묶음은 고른 언어 하나만 받는다(계획 77-4 리뷰): 두 언어 문구를 정적으로 들이지 않는다.
it("loads the main strings per language, not both up front", async () => {
  const source = readFileSync(join(import.meta.dirname, "index.ts"), "utf8");
  expect(source).not.toMatch(/^import .* from "@\/i18n\/(ko|en)\.json";$/m);
  expect(source).toMatch(/import\("@\/i18n\/ko\.json"\)/);
  const { loadLanguage } = await import("@/i18n");
  await loadLanguage("ko");
  expect(i18n.exists("nav.vms", { lng: "ko" })).toBe(true);
});

it("translates the plan-78 backup lock and recovery error codes and keeps the server detail", () => {
  for (const code of [
    "backup_locked",
    "lock_policy_decrease",
    "store_not_s3",
    "store_not_versioned",
    "backup_not_suspicious",
    "store_read_only",
    "store_busy",
  ]) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
  const t = i18n.getFixedT("ko");
  // 언제까지·왜는 서버 설명에 있다 — "자세히"로 덧붙인다.
  expect(
    errorMessage(
      t,
      new ApiError(
        409,
        "backup_locked",
        'backup "web-1" is locked until 2026-12-30T00:00:00Z (backup store "st" keeps its backups for 30 days); nobody can delete it or shorten the lock before then',
      ),
    ),
  ).toBe(
    `${ko.errors.backup_locked} 상세 정보: backup "web-1" is locked until 2026-12-30T00:00:00Z (backup store "st" keeps its backups for 30 days); nobody can delete it or shorten the lock before then`,
  );
});

/** 모든 ko 문구 파일(첫 화면 + 늦게 받는 조각)의 [키, 글] */
function koStrings(): [string, string][] {
  const src = join(import.meta.dirname, "..");
  const files = readdirSync(src, { recursive: true, encoding: "utf8" }).filter((f) =>
    /(^|\/)i18n\/ko\.json$/.test(f),
  );
  const flat = (value: unknown, prefix: string): [string, string][] =>
    typeof value === "string"
      ? [[prefix, value]]
      : Object.entries(value as object).flatMap(([k, v]) => flat(v, `${prefix}.${k}`));
  return files.flatMap((f) => flat(JSON.parse(readFileSync(join(src, f), "utf8")), f));
}

it("calls no screen element a picture or a map in Korean (plan 80 terms)", () => {
  // 화면 요소는 "다이어그램·구성도·맵"이다(설계 §2). 팔레트가 옛 낱말로도 찾도록 `…Keywords`에만 옛 낱말이 남는다.
  const old = koStrings().filter(
    ([key, text]) => !/Keywords$/.test(key) && /그림|그려|그리지|그립니다|(?<!이미)지도/.test(text),
  );
  expect(old).toEqual([]);
});

it("uses one standard Korean term per concept (plan 136 terms)", () => {
  // 표준 용어표: docs/guide/glossary.md "표준 용어". 팔레트가 옛 낱말로도 찾도록 `…Keywords`에만 옛 낱말이 남는다.
  const old =
    /균형 조정|자동 부하 균형|자동 균형|라이브 이주|유지 보수|저장소 풀|네트워크 카드|감사 기록|증인 노드|(?<!강제 차단\()펜싱|알람|쿼터|자동 옮기기 제외|VM 인터페이스/;
  const found = koStrings().filter(([key, text]) => !/Keywords$/.test(key) && old.test(text));
  expect(found).toEqual([]);
});

it("uses console terms instead of spoken words in Korean (2026-12-28 terms)", () => {
  // 용어표: docs/guide/glossary.md "화면 문구의 말". "새로고침"은 표준이라 뺀다.
  const old =
    /고치기|만들기|만드세요|지우기|지우세요|옮기기|옮기세요|고르세요|고르기|까닭|바깥|부하 분산기|알림 받을 곳|알림 대상|쿼럼|꾸러미|내려받|저절로|통째|견주|뒷정리|끝점|거품|리눅스|쿠버네티스/;
  const found = koStrings().filter(([key, text]) => !/Keywords$/.test(key) && old.test(text));
  expect(found).toEqual([]);
});

it("names screen items by their own names, not by the parts they are drawn with (2026-12-31)", () => {
  // 도움말·안내가 "상태 칩", "리소스 막대"처럼 화면 부품을 부르지 않고, 버튼은 "선택"한다(자판의 키만 "누른다")
  const old =
    /(상태|리소스|플래그|선택) 칩|칩을 (선택|클릭)|막대|표시줄|배너|타일|서랍|제목 줄|조치 필요|(?<!(Space|Enter|Esc|Tab|키)(를|을|나) )(누르|눌러|누를)/;
  const found = koStrings().filter(([key, text]) => !/Keywords$/.test(key) && old.test(text));
  expect(found).toEqual([]);
});

// 계획 86-5: 오버커밋 오류는 쉬운 말 + 서버의 까닭(어느 노드에 몇 남았나)을 "자세히"로 — VM 만들기·켜기·옮기기 토스트와 설정
it("translates the overcommit error codes in both languages with the server's reason", () => {
  const cpu = new ApiError(
    409,
    "overcommit_cpu",
    'node "svc01" has 2 of 32 allocatable vCPUs left (30 used; 8 shared threads × 4.0); the VM needs 4 vCPUs',
  );
  expect(errorMessage(i18n.getFixedT("ko"), cpu)).toBe(
    `할당 가능한 vCPU가 부족합니다(오버커밋 한도). 다른 노드를 선택하거나, VM을 정지하거나, 설정에서 CPU 배율을 높이세요. 상세 정보: ${cpu.message}`,
  );
  expect(errorMessage(i18n.getFixedT("en"), cpu)).toMatch(
    /^Not enough allocatable vCPUs \(overcommit limit\)\. .* Details: node "svc01" has 2 of 32/,
  );
  for (const code of [
    "overcommit_cpu",
    "overcommit_memory",
    "memory_risk_unacknowledged",
    "invalid_overcommit",
    "overcommit",
  ]) {
    expect(i18n.getFixedT("en")(`errors.${code}`)).not.toBe(`errors.${code}`);
    expect(i18n.getFixedT("ko")(`errors.${code}`)).not.toBe(`errors.${code}`);
  }
});

// `/vm-checks`의 경고 `overcommit`(만들 수는 있지만 켜기가 막힘)도 쉬운 말 + 서버 글
it("explains the overcommit warning of the server check", () => {
  const p = {
    at: "placement",
    key: "overcommit",
    message: 'no node has room for VM "web" within the overcommit limits',
    level: "warn" as const,
    source: "server" as const,
  };
  expect(problemText(i18n.getFixedT("ko"), p)).toBe(
    `현재 오버커밋 한도 안에서 이 VM을 시작할 여유가 있는 노드가 없습니다. 생성할 수는 있지만 시작은 차단됩니다. 상세 정보: ${p.message}`,
  );
  // 다른 서버 문제는 서버의 설명 그대로
  expect(problemText(i18n.getFixedT("ko"), { ...p, key: "pool_space", message: "tight" })).toBe(
    "tight",
  );
});

// 계획 105: 호스트 신뢰 강제로 거른 노드의 `no_node`에는 할 일을 덧붙이고, 승인 API 오류는 두 언어로
it("explains host trust refusals in both languages", () => {
  const refused = new ApiError(
    409,
    "no_node",
    'node "svc02" is not trusted: untrusted (PCR changed: 4) (node_untrusted: host trust is enforced)',
  );
  expect(errorMessage(i18n.getFixedT("ko"), refused)).toBe(
    `이 VM을 실행할 노드가 없습니다: ${refused.message} ${ko.errors.noNodeUntrusted}`,
  );
  const other = new ApiError(409, "no_node", "no node has room");
  expect(errorMessage(i18n.getFixedT("en"), other)).toBe(
    "No node can run this VM: no node has room",
  );
  for (const code of [
    "confirm_mismatch",
    "no_fresh_quote",
    "key_not_proven",
    "tpm_unverified",
    "tpm_cert_required",
    "tpm_in_use",
  ]) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
});

// 계획 106: 기밀 VM 오류 — `details.conflicts`를 칸 이름으로, 배치 까닭 둘에 할 일을 덧붙이고, 새 코드는 두 언어로
it("explains confidential VM refusals in both languages", () => {
  const conflicts = new ApiError(
    400,
    "confidential_conflicts",
    "a confidential VM needs …; fix tpm, gpus",
    { conflicts: ["tpm", "gpus", "max_vcpus"] },
  );
  expect(errorMessage(i18n.getFixedT("en"), conflicts)).toBe(
    "A confidential VM can't use: TPM, GPUs, vCPU hotplug limit. Change them, or turn off the confidential VM.",
  );
  expect(errorMessage(i18n.getFixedT("ko"), conflicts)).toBe(
    "기밀 VM은 다음을 사용할 수 없습니다: TPM, GPU, vCPU 핫플러그 상한. 변경하거나 기밀 VM을 비활성화하세요.",
  );
  const capable = new ApiError(
    409,
    "no_node",
    'node "a" cannot run SEV-SNP VMs: the CPU does not support it (not_confidential_capable)',
  );
  expect(errorMessage(i18n.getFixedT("ko"), capable)).toBe(
    `이 VM을 실행할 노드가 없습니다: ${capable.message} ${ko.errors.noNodeConfidential}`,
  );
  const full = new ApiError(
    409,
    "no_capacity",
    'node "a" has no free SEV-SNP slot (1 of 1 in use) (confidential_slots_full)',
  );
  expect(errorMessage(i18n.getFixedT("en"), full)).toContain(en.errors.noNodeConfidentialSlots);
  for (const code of [
    "confidential_conflicts",
    "confidential_unavailable",
    "confidential_live_migration_unsupported",
    "confidential_state_not_savable",
  ]) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
});

// 계획 107: 네트워크 영역 오류 — 새 코드는 두 언어로, `zone_unusable`은 `details.reason`을 쉬운 말로, 내장 DHCP가 없는 노드의
// `no_node`에는 할 일을 덧붙인다. 옛 `ips_without_sdn`·`cloud_init_sdn_nic`는 새 이름으로 옮겼다.
it("translates the network zone error codes in both languages", () => {
  for (const code of [
    "zone_in_use",
    "zone_immutable",
    "zone_backing_in_use",
    "zone_with_backing",
    "zone_not_found",
    "zone_unusable",
    "ips_without_subnet",
    "cloud_init_managed_nic",
  ]) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
  expect(en.errors).not.toHaveProperty("ips_without_sdn");
  expect(ko.errors).not.toHaveProperty("cloud_init_sdn_nic");
  const unusable = new ApiError(
    409,
    "zone_unusable",
    'network zone "overlay" cannot take networks now (sdn_not_ready)',
    { reason: "sdn_not_ready" },
  );
  expect(errorMessage(i18n.getFixedT("ko"), unusable)).toBe(
    "현재 이 영역에는 네트워크를 생성할 수 없습니다 — SDN(OVN)이 아직 준비되지 않았습니다",
  );
  expect(errorMessage(i18n.getFixedT("en"), unusable)).toBe(
    "Networks can't be created in this zone now: SDN (OVN) is not ready yet",
  );
  const dhcp = new ApiError(
    409,
    "no_node",
    'node "mac" has no built-in DHCP for the VM\'s DHCP subnets (kernel_dhcp_unsupported: needs a Linux node with feature kernel-dhcp)',
  );
  expect(errorMessage(i18n.getFixedT("ko"), dhcp)).toBe(
    `이 VM을 실행할 노드가 없습니다: ${dhcp.message} ${ko.errors.noNodeKernelDhcp}`,
  );
  expect(errorMessage(i18n.getFixedT("en"), dhcp)).toContain(en.errors.noNodeKernelDhcp);
});

// 상태 백업 파일(계획 143-2): 다른 노드에 묻다 닿지 못하면 `details.node`의 노드 이름으로 알린다(영문 서버 문구·UUID 대신).
it("names the unreachable node from details", () => {
  const err = new ApiError(
    503,
    "node_unreachable",
    'node "svc02" that holds backup store "lab-store" did not answer: the node is offline',
    { node: "svc02" },
  );
  expect(errorMessage(i18n.getFixedT("ko"), err)).toBe(
    "노드 svc02에 연결할 수 없습니다. 노드가 켜져 있고 클러스터에 연결되어 있는지 확인하세요.",
  );
  expect(errorMessage(i18n.getFixedT("en"), err)).toBe(
    "Cannot reach node svc02. Check that it is on and connected to the cluster.",
  );
  // 이름이 없으면 예전 그대로
  const plain = new ApiError(503, "node_unreachable", "timed out");
  expect(errorMessage(i18n.getFixedT("ko"), plain)).toBe("노드에 연결할 수 없습니다: timed out");
});
