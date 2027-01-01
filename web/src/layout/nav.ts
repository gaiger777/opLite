// 화면 구성의 한 곳(계획 77 설계 "2단 사이드바", 진단 §1.3·§1.4). 사이드바(묶음 → 항목)·화면 안 탭·목록|폴더
// 토글·이동 경로·팔레트 이동 항목·단축키·옛 주소 넘기기가 모두 이 표를 읽는다. 주소는 되도록 그대로 두고 표만 바꾼다.
import type { Kind, Permissions, Privilege } from "@/auth/permissions";
import type { GroupId } from "@/components/icons";

/**
 * 주소가 있는 화면 하나. `kind`가 있으면 그 종류를 읽을 수 있는 사용자에게만, `admin`이면 루트 `cluster.admin`이
 * 있는 사용자에게만, `anywhere`면 그 권한이 어디든(루트·폴더) 있는 사용자에게만 보인다. `key`는 화면 안 탭·팔레트의
 * 이름(번역 키)이다.
 */
export interface NavPage {
  to: string;
  /** 그 화면의 도움말 주제(`helpInfo.<help>.page` — ⓘ·화면 안내·학습 경로의 글과 그림). 새 화면은 설명 없이 넣을 수 없다. */
  help: string;
  key: string;
  kind?: Kind;
  admin?: boolean;
  /** 감사 로그를 읽는 사람만(`readsAudit`) */
  audit?: boolean;
  anywhere?: Privilege;
  /** 볼 수 있는 폴더(폴더 자체의 `system.read`)가 하나라도 있거나 루트 `system.read`가 있을 때만(통합 폴더 화면 — 계획 83) */
  folders?: boolean;
  /**
   * 노드를 볼 수 있을 때만(계획 101): 루트 `cluster.read`, 아니면 호스트 폴더·공간으로 위임받은 노드가 있을 때(메뉴 —
   * `Gate.seesNodes`). 메뉴 밖(주소 권한)은 노드 목록을 모르므로 볼 수 있는 폴더가 있으면 연다(서버가 거른 목록).
   */
  nodes?: boolean;
  /** 팔레트 이동 항목이 더 찾는 낱말(번역 키 — 쉼표로 나눔) */
  keywords?: string;
  /**
   * 그것이 이 클러스터에 있을 때만 사이드바·화면 탭에 보인다(계획 110-4 — 없는 기능의 빈 화면을 메뉴에 두지 않음): `gpu`는 GPU를
   * 알린 노드. 팔레트와 주소로는 늘 열린다(빈 상태가 켜는 길을 알린다).
   */
  present?: "gpu";
}

/**
 * 사이드바의 2단 항목. `pages`의 첫 보이는 화면이 항목 링크이고, 화면이 둘 이상이면 그 목록 화면 위에 화면 안 탭으로
 * 보인다(라우터 | 유동 IP). `folder`는 같은 목록의 폴더 모양(통합 폴더 화면을 그 종류로 걸러 연다 — 계획 83)으로, ⌘K 팔레트 항목이 된다.
 * `match`는 이 항목에 속하는 다른 경로 접두사(DR 실행 화면)다. 상세 경로(`/vms/web`)는 그 접두사의 항목에 속한다.
 */
export interface NavItem {
  id: string;
  /** 사이드바 이름(번역 키) */
  key: string;
  pages: NavPage[];
  folder?: { to: string; key: string };
  match?: string[];
  /** 아래 경로가 리소스가 아니라 같은 화면으로 넘기는 옛 주소다(옛 빌더 주소 `/vms/-new/builder` → `/vms/-new`) */
  leaf?: boolean;
  /** 사이드바 항목 옆 숫자 */
  badge?: "alerts" | "failedTasks" | "folders";
  /** 사이드바·팔레트 이동 항목에 없는 항목(VM 만들기 — 주소의 권한·이동 경로만) */
  hidden?: boolean;
  /** 숨긴 항목의 화면에서 사이드바가 지금 항목으로 보일 항목 id */
  parent?: string;
  /** 화면 안 탭 대신 화면 왼쪽 목차가 화면들을 잇는다(설정 — 계획 80-8) */
  toc?: boolean;
  /**
   * 모든 노드가 이 기능을 알 때만 사이드바·팔레트에 보인다(옛 서버·섞인 판이면 끝점이 없다 — 사용량 `metering`, 계획 87-5).
   * 주소로 바로 열면 화면은 열린다(빈 상태가 까닭을 알린다).
   */
  feature?: string;
  /**
   * 이 레이블 키를 단 VM이 하나라도 있을 때만 사이드바·팔레트에 보인다(쿠버네티스 — 계획 88-10, 레이블은 CAPI가 붙임).
   * 주소로 바로 열면 화면은 열린다(빈 상태가 알린다).
   */
  vmLabel?: string;
}

export interface NavGroup {
  id: GroupId;
  key: string;
  items: NavItem[];
  /** 사이드바에 없는 묶음(내 계정 — 사용자 메뉴에서 연다) */
  hidden?: boolean;
  /** 팔레트가 이 묶음의 항목마다 더 찾는 낱말(번역 키): 예전 사이드바의 영역 이름(계획 61 — 인프라·보호·활동·설정) */
  keywords?: string;
}

/** 항목이 화면 하나뿐일 때 */
const one = (id: string, key: string, page: Omit<NavPage, "key"> & { key?: string }): NavItem => ({
  id,
  key,
  pages: [{ ...page, key: page.key ?? key }],
});

export const GROUPS: NavGroup[] = [
  {
    id: "overview",
    key: "nav.group.overview",
    // 예전 "활동" 영역(작업·기록)이 이 묶음에 있다
    keywords: "nav.oldArea.activity",
    items: [
      {
        // 홈에 같은 인프라 지도(`InfraMap`)가 있어 지도는 따로 메뉴에 두지 않는다(2026-11-30 사용자 — 메뉴 겹침). 큰 지도는
        // 홈의 넓은 서랍(`/?map=1`, 끌어 옮기기·서랍)으로, 노드별 현황 맵의 "크게 보기"와 경보·작업 링크가 연다(옛
        // `/cluster/map`은 넘기기). 팔레트는 지도의 다른 이름으로도 홈을 찾고, 큰 지도는 팔레트 명령 "인프라 지도(크게)"로도
        // 연다(홈 판이 안 보이는 사용자 — 리뷰 1 웹 작음 9).
        ...one("dashboard", "nav.item.dashboard", {
          to: "/",
          help: "home",
          key: "nav.area.home",
          keywords: "nav.clusterMapKeywords",
        }),
      },
      {
        id: "alerts",
        key: "nav.item.alerts",
        pages: [
          { to: "/alerts", help: "alerts", key: "nav.alerts" },
          // 승인형 AI 운영(계획 204)
          {
            to: "/remediations",
            help: "remediations",
            key: "nav.remediations",
            kind: "remediation",
            keywords: "nav.remediationsKeywords",
          },
        ],
        badge: "alerts",
      },
      // 활동(계획 110-8, 설계 D5): 작업·설정 변경·감사를 한 시간줄(`/activity`)로, 원래 기록 넷은 같은 항목의 화면 탭으로.
      // 설정 기록은 누구나(서버가 읽을 수 있는 리소스의 줄만), 선언 묶음은 루트 `system.read`(계획 73), 감사는 admin.
      {
        id: "activity",
        key: "nav.item.activity",
        pages: [
          { to: "/activity", help: "activity", key: "nav.activityAll" },
          { to: "/tasks", help: "tasks", key: "nav.item.tasks", keywords: "nav.tasksKeywords" },
          { to: "/history", help: "history", key: "nav.history", keywords: "nav.historyKeywords" },
          {
            to: "/apply-sets",
            help: "applySets",
            key: "nav.applySets",
            kind: "apply-set",
            keywords: "nav.applySetsKeywords",
          },
          { to: "/audit", help: "audit", key: "nav.audit", audit: true },
        ],
        badge: "failedTasks",
      },
    ],
  },
  {
    id: "vms",
    key: "nav.group.vms",
    items: [
      // 공간(통합 폴더 화면, 계획 83 §4.1·102): 폴더는 VM·인프라를 가로지르지만 개요를 대시보드·경보·활동 셋으로 줄이며(계획
      // 110-8) 가상 머신 묶음 맨 위에 둔다. 어떤 폴더든 볼 수 있거나 루트 `system.read`가 있으면 보인다. 옛 `/vm-folders` 등은
      // 이리로 넘긴다.
      {
        ...one("folders", "nav.item.folders", {
          to: "/inventory",
          help: "folders",
          folders: true,
          keywords: "nav.foldersKeywords",
        }),
        badge: "folders",
      },
      {
        ...one("vms", "nav.menu.vms", { to: "/vms", help: "vms", key: "nav.item.vms" }),
        folder: { to: "/inventory?kind=vm", key: "nav.vmFolders" },
      },
      one("templates", "nav.templates", { to: "/templates", help: "templates" }),
      // 사용량(계획 87-5 — 설계 §10.1): VM마다의 기간 합·CSV. 폴더 사용자도 자기 폴더 몫을 본다(서버가 그때 폴더의
      // `system.read`로 거른다). 모든 노드가 계량을 알 때만 메뉴에 있다.
      {
        ...one("usage", "nav.item.usage", {
          to: "/usage",
          help: "usage",
          keywords: "nav.usageKeywords",
        }),
        feature: "metering",
      },
      // 쿠버네티스(계획 88-10 — 설계 §12): 레이블 `k8s.orbivisor.io/cluster`로 묶은 읽기 전용 보기. 그 레이블을 단 VM이 있을
      // 때만 메뉴에 있다(첫 화면에 질의를 더하지 않게 이미 받은 VM 목록으로 — `menuGate`).
      {
        ...one("kubernetes", "nav.item.kubernetes", {
          to: "/kubernetes",
          help: "kubernetes",
          keywords: "nav.kubernetesKeywords",
        }),
        vmLabel: "k8s.orbivisor.io/cluster",
      },
      // 이미지(계획 116 — 한 대상 한 집): OS 디스크 이미지·ISO·인터넷 카탈로그를 한 화면의 보기 셋으로. 옛 `/isos`는 넘기기다.
      {
        ...one("media", "nav.menu.media", {
          to: "/images",
          help: "images",
          key: "nav.item.images",
          keywords: "nav.imagesKeywords",
        }),
      },
      // 이전 묶음이 항목 하나뿐이라 VM을 들이고 내보내는 이 항목을 가상 머신 묶음에 둔다(2차 고도화 2일차 — 주소는 그대로).
      // VMware는 원본 선택지 하나다(계획 80 §5): 모든 원본의 합친 목록 `/migrations`, 새 이전 마법사 `/migrations/-new`(원본
      // 카드), 원본 연결 `/migrations/sources`. 원본마다의 상세(`/vmware-migrations/<이름>`, `/imports/<이름>`)도 이 항목이다.
      // VM 내보내기(OVA로 내보냄)는 이 항목의 탭이다(계획 80 리뷰 1 — 메뉴 높이).
      {
        id: "migrate",
        key: "nav.menu.migrate",
        pages: [
          {
            to: "/migrations",
            help: "migrations",
            key: "nav.menu.migrate",
            keywords: "nav.migrationsKeywords",
          },
          {
            to: "/migrations/sources",
            help: "vmwareSources",
            key: "nav.migrationSources",
            kind: "vmware-source",
            keywords: "nav.vmwareSourcesKeywords",
          },
          {
            to: "/vm-exports",
            help: "vmExports",
            key: "nav.vmExports",
            keywords: "nav.vmExportsKeywords",
          },
        ],
        match: ["/vmware-migrations", "/imports"],
      },
      // VM 만들기는 메뉴 항목이 아니다(계획 80 — 위 "+ 만들기"·VM 목록 단추·⌘K). 주소의 권한·이동 경로만 이 표가 맡고,
      // 사이드바는 "가상 머신"을 지금 항목으로 보인다. 옛 `/vms/-new/builder`(지금은 넘김)도 이 항목이다(가장 긴 접두사).
      {
        ...one("create", "nav.item.createVm", {
          to: "/vms/-new",
          help: "vms",
          anywhere: "vm.create",
        }),
        leaf: true,
        hidden: true,
        parent: "vms",
      },
    ],
  },
  {
    id: "infra",
    key: "nav.group.infra",
    keywords: "nav.oldArea.infra",
    items: [
      {
        id: "hosts",
        key: "nav.menu.hosts",
        pages: [
          // 클러스터 멤버(역할·펜싱 장치·클러스터 주소)·조인 토큰·과반 그림은 노드 목록에 있다(계획 85-4 — 옛 `/cluster`는 넘기기)
          { to: "/nodes", help: "nodes", key: "nav.nodes", nodes: true },
          // 용량 계획(계획 81 — 예측·HA 대비·시뮬레이션): 사이드바 새 항목 없이 이 항목의 화면 탭(메뉴 높이 — 계획 80)
          {
            to: "/capacity-planning",
            help: "capacityPlan",
            key: "nav.capacityPlanning",
            kind: "node",
            keywords: "nav.capacityPlanningKeywords",
          },
          // GPU 개요·노드 그룹(계획 94-8a — 설계 §10.5 "인프라 영역 새 탭"): 메뉴 항목을 늘리지 않고 이 항목의 탭
          {
            to: "/gpu",
            help: "gpu",
            key: "nav.gpu",
            kind: "node",
            keywords: "nav.gpuKeywords",
            present: "gpu",
          },
          {
            to: "/node-groups",
            help: "nodeGroups",
            key: "nav.nodeGroups",
            nodes: true,
            keywords: "nav.nodeGroupsKeywords",
          },
        ],
      },
      {
        id: "storage",
        key: "nav.menu.storage",
        pages: [
          { to: "/storage-pools", help: "pools", key: "nav.pools" },
          { to: "/volumes", help: "volumes", key: "nav.item.volumes" },
          // 여러 VM이 함께 쓰는 폴더(계획 194)
          {
            to: "/shares",
            help: "shares",
            key: "nav.sharedFolders",
            kind: "shared-folder",
            keywords: "nav.sharedFoldersKeywords",
          },
          // 프로그램이 HTTP로 쓰는 S3 버킷(계획 195)
          {
            to: "/buckets",
            help: "buckets",
            key: "nav.buckets",
            kind: "s3-bucket",
            keywords: "nav.bucketsKeywords",
          },
          { to: "/ceph", help: "ceph", key: "nav.ceph", kind: "ceph" },
        ],
        folder: { to: "/inventory?kind=storage", key: "nav.storageFolders" },
      },
      {
        id: "network",
        key: "nav.menu.network",
        pages: [
          // 탭 차례(계획 85 진단 §3.5): 구성도는 자주 보므로 둘째, SDN 상태(설정·상태 화면)는 드물게 보므로 끝
          { to: "/networks", help: "networks", key: "nav.networks" },
          // 2.5D 토폴로지(계획 67)
          {
            to: "/networks/topology",
            help: "topology",
            key: "nav.topology",
            keywords: "nav.topologyKeywords",
          },
          // 라우터·유동 IP·부하 분산은 SDN 네트워크가 없어도 늘 탭에 — 빈 화면이 SDN을 켜는 길을 알린다
          { to: "/routers", help: "routers", key: "nav.routers" },
          {
            to: "/floating-ips",
            help: "fip",
            key: "nav.floatingIps",
            keywords: "nav.floatingIpsKeywords",
          },
          { to: "/load-balancers", help: "lb", key: "nav.loadBalancers" },
          // 부하 분산기에 붙일 올린 인증서(계획 178-3)
          { to: "/tls-certificates", help: "tlsCerts", key: "nav.tlsCertificates" },
          // 포트 미러링(계획 183)
          {
            to: "/port-mirrors",
            help: "mirrors",
            key: "nav.portMirrors",
            kind: "port-mirror",
            keywords: "nav.portMirrorsKeywords",
          },
          // SDN(OVN) 설정·상태(계획 65)
          { to: "/sdn", help: "sdn", key: "nav.sdn", kind: "sdn" },
        ],
        folder: { to: "/inventory?kind=network", key: "nav.networkFolders" },
      },
      // 흐름·제안(계획 89-8)은 이 항목 화면 안의 탭이다(메뉴를 늘리지 않음 — 탭은 늦게 받는 화면 조각이 그린다)
      {
        ...one("securityGroups", "nav.menu.firewall", {
          to: "/security-groups",
          help: "securityGroups",
          key: "nav.item.securityGroups",
          kind: "security-group",
          keywords: "nav.firewallKeywords",
        }),
        match: ["/flows", "/flow-suggestions"],
      },
      {
        id: "availability",
        key: "nav.menu.availability",
        pages: [
          { to: "/ha-groups", help: "haGroups", key: "nav.item.haGroups", kind: "ha-group" },
          { to: "/ha-checks", help: "haChecks", key: "nav.item.haChecks", kind: "ha-check" },
          {
            to: "/placement-rules",
            help: "placementRules",
            key: "nav.placementRules",
            kind: "placement-rule",
          },
          { to: "/placement", help: "placement", key: "nav.placement", kind: "placement-rule" },
          // 장애 미리보기(계획 117) — 경우·노드·바꿔 보기는 화면 안의 칸이다
          { to: "/ha-preview", help: "haPreview", key: "nav.haPreview" },
        ],
      },
    ],
  },
  {
    id: "protect",
    key: "nav.group.protect",
    keywords: "nav.oldArea.protect",
    items: [
      // 모든 VM의 스냅샷과 예약(사용자 2027-01-02 — 전에는 VM 상세마다)
      {
        id: "snapshots",
        key: "nav.menu.snapshots",
        pages: [
          { to: "/snapshots", help: "snapshots", key: "nav.menu.snapshots", kind: "snapshot" },
        ],
      },
      {
        id: "backups",
        key: "nav.menu.backups",
        pages: [
          { to: "/backups", help: "backups", key: "nav.backups" },
          {
            to: "/backup-jobs",
            help: "backupJobs",
            key: "nav.item.backupJobs",
            kind: "backup-job",
            // 예전 이름 "백업 작업"으로도 찾는다
            keywords: "nav.backupJobs",
          },
          // 백업 저장소(계획 68 — 중복 제거·암호화·S3)
          {
            to: "/backup-stores",
            help: "backupStores",
            key: "nav.backupStores",
            kind: "backup-store",
          },
          // 정기 복구 테스트(계획 202)
          {
            to: "/recovery-proofs",
            help: "recoveryProofs",
            key: "nav.recoveryProofs",
            kind: "recovery-proof",
            keywords: "nav.recoveryProofsKeywords",
          },
          // 랜섬웨어 대응(계획 203)
          {
            to: "/ransomware",
            help: "ransomwareResponse",
            key: "nav.ransomware",
            kind: "ransomware-incident",
            keywords: "nav.ransomwareKeywords",
          },
        ],
      },
      // 원격 클러스터의 상태·복제, DR 복구 계획·실행(계획 76). 실행 화면(`/dr-runs/<id>`)도 이 항목이다. 주소·토큰 관리는
      // 전체 클러스터의 연결 탭이다(계획 90).
      {
        id: "replication",
        key: "nav.menu.replication",
        pages: [
          { to: "/remotes", help: "remotes", key: "nav.replication", kind: "remote" },
          { to: "/dr-plans", help: "dr", key: "nav.item.dr", kind: "recovery-plan" },
        ],
        match: ["/dr-runs"],
      },
    ],
  },
  {
    // 사이드바 아래 고정 영역(계획 80 §1): 항목 4개, 스크롤 없음. 모두 관리자만 연다(사용자 2026-12-31) — 화면마다 `admin`을 단다.
    id: "admin",
    key: "nav.group.admin",
    keywords: "nav.oldArea.settings",
    items: [
      // 전체 클러스터(계획 90 — 설계 §7.1): 개요·찾기·옮기기 목록과 원격 연결(admin — 예전 "원격 클러스터" 탭). 원격 들어가기 화면
      // (`/fleet/c/<원격>/…`)도 이 항목이다.
      {
        id: "fleet",
        key: "nav.menu.fleet",
        pages: [
          {
            to: "/fleet",
            help: "fleet",
            key: "nav.fleetOverview",
            admin: true,
            keywords: "nav.fleetKeywords",
          },
          { to: "/fleet/search", help: "fleetSearch", key: "nav.fleetSearch", admin: true },
          { to: "/fleet/moves", help: "fleetMoves", key: "nav.fleetMoves", admin: true },
          { to: "/fleet/connections", help: "remotes", key: "nav.fleetConnections", admin: true },
        ],
      },
      {
        id: "settings",
        key: "nav.menu.settings",
        toc: true,
        pages: [
          { to: "/settings", help: "settings", key: "nav.item.general", admin: true },
          // 설정의 장(계획 110-9 — 긴 일반 화면을 주제별로): 고가용성·자원·CPU
          // 업데이트 채널·클러스터 업그레이드(계획 118)
          {
            to: "/settings/updates",
            help: "settingsUpdates",
            key: "nav.settingsUpdates",
            admin: true,
          },
          { to: "/settings/ha", help: "settingsHa", key: "nav.settingsHa", admin: true },
          // 클러스터 상태 백업(계획 143-2c): admin만(`cluster.admin`)
          {
            to: "/settings/state-backup",
            help: "settingsStateBackup",
            key: "nav.settingsStateBackup",
            admin: true,
          },
          {
            to: "/settings/resources",
            help: "settingsResources",
            key: "nav.settingsResources",
            admin: true,
          },
          // 라이선스(계획 119): 사이드바에 따로 두지 않고 설정 안에서만(중복 정리)
          {
            to: "/settings/license",
            help: "subscription",
            key: "nav.subscription",
            admin: true,
          },
          {
            to: "/settings/notifications",
            help: "notificationTargets",
            key: "nav.notificationTargets",
            admin: true,
          },
          // AI 도우미(계획 84): 키·공급자·도구 묶음·가리기·한도 — admin만
          {
            to: "/settings/ai",
            help: "aiSettings",
            key: "nav.aiAssistant",
            admin: true,
            keywords: "nav.aiAssistantKeywords",
          },
          { to: "/settings/security", help: "security", key: "nav.security", admin: true },
          // 잠금 모드·호스트 신뢰(계획 104·105 — 계획 110-9에서 일반 화면 밖의 장으로)
          {
            to: "/settings/hardening",
            help: "settingsHardening",
            key: "nav.settingsHardening",
            admin: true,
          },
          {
            to: "/settings/certificates",
            help: "certs",
            key: "nav.certificates",
            admin: true,
            keywords: "nav.certificatesKeywords",
          },
          // 디스크 암호화 키 공급자(계획 103): 읽기 `cluster.read`, 바꾸기 admin
          {
            to: "/settings/key-providers",
            help: "keyProviders",
            key: "nav.keyProviders",
            admin: true,
            keywords: "nav.keyProvidersKeywords",
          },
        ],
      },
      {
        id: "users",
        key: "nav.menu.users",
        pages: [
          { to: "/settings/users", help: "users", key: "nav.users", admin: true },
          { to: "/settings/groups", help: "groups", key: "nav.groups", admin: true },
          { to: "/settings/realms", help: "realms", key: "nav.item.realms", admin: true },
          // 역할마다 누가 가졌고(모든 grant) 무엇을 할 수 있고 어떤 메뉴가 보이는지 한 화면(사용자 2026-12-31 — 고급 권한·사용자 정의
          // 역할·역할별 메뉴 세 화면을 합침)
          {
            to: "/settings/roles",
            help: "roles",
            key: "nav.roles",
            admin: true,
            keywords: "nav.rolesKeywords",
          },
        ],
      },
      // 점검과 패치는 한 메뉴의 두 화면이다(사용자 2027-01-01 — 설정 안의 보안 점검과 겹쳤음)
      {
        id: "patches",
        key: "nav.menu.security",
        pages: [
          // 보안 기준 점검(계획 104 §4.3): 클러스터·노드 항목은 `cluster.read`, VM 항목은 볼 수 있는 VM만(서버가 거른다)
          {
            to: "/security",
            help: "securityBaseline",
            key: "nav.securityBaseline",
            admin: true,
            keywords: "nav.securityBaselineKeywords",
          },
          // 노드와 게스트 OS의 보안 업데이트(계획 199)
          {
            to: "/patches",
            help: "patches",
            key: "nav.patches",
            admin: true,
            keywords: "nav.patchesKeywords",
          },
        ],
      },
    ],
  },
  {
    // 누구나 자기 것을 다룬다. 사이드바가 아니라 사용자 메뉴에서 연다.
    id: "account",
    key: "nav.group.account",
    hidden: true,
    items: [
      one("tokens", "nav.item.tokens", {
        to: "/settings/tokens",
        help: "tokens",
        key: "nav.tokens",
      }),
      one("account", "nav.item.account", {
        to: "/settings/account",
        help: "account",
        key: "nav.account",
      }),
    ],
  },
];

/** 사이드바 아래 고정 영역의 묶음 */
export const ADMIN_GROUP: GroupId = "admin";

export interface LegacyRedirect {
  from: string;
  to: string;
  /** 이 묶음들의 보이는 첫 항목으로 간다(없으면 `to`). 예전 영역에 지금은 여러 묶음에 흩어진 화면이 있을 때 */
  groups?: GroupId[];
}

/**
 * 옛 주소 → 새 주소. 쿼리와 해시를 그대로 붙여 `replace`로 넘긴다. 예전 사이드바의 영역 주소(계획 61)는 그 영역의
 * 첫 화면으로 간다(예전 인프라 영역은 노드를 못 읽는 사용자에게 스토리지·네트워크의 보이는 첫 화면).
 */
export const LEGACY_REDIRECTS: LegacyRedirect[] = [
  { from: "/users", to: "/settings/users" },
  { from: "/realms", to: "/settings/realms" },
  { from: "/tokens", to: "/settings/tokens" },
  { from: "/infra", to: "/nodes", groups: ["infra"] },
  { from: "/protect", to: "/backups" },
  { from: "/settings/remotes", to: "/fleet/connections" },
  // 고급 권한·역할별 메뉴는 역할·권한 화면이 되었다(사용자 2026-12-31). 사용자 목록의 `?q=<이름>`도 그대로 잇는다.
  { from: "/settings/permissions", to: "/settings/roles" },
  { from: "/settings/menus", to: "/settings/roles" },
  { from: "/remotes/-manage", to: "/fleet/connections" },
  // 계획 71 빌더 보기는 계획 77-5에서 VM 만들기 한 화면이 되었다.
  { from: "/vms/-new/builder", to: "/vms/-new" },
  // VMware 전용 화면·가져오기 목록은 이전·가져오기 하나가 되었다(계획 80-7). 목록은 그 원본으로 거른다.
  { from: "/imports", to: "/migrations?source=import" },
  { from: "/vmware-migrations", to: "/migrations?source=vmware" },
  { from: "/vmware-migrations/-new", to: "/migrations/-new?source=vmware" },
  { from: "/vmware-sources", to: "/migrations/sources" },
  // 큰 인프라 맵은 홈의 넓은 서랍이 되었다(`?map=1`, `?focus=`는 그대로 잇는다).
  { from: "/cluster/map", to: "/?map=1" },
  // 클라우드 배우기는 위쪽의 도움말이 되었다.
  { from: "/learn", to: "/" },
  // 클러스터 화면(멤버·CA)은 노드 목록(멤버 열·"노드 추가")과 설정 › 인증서(CA)로 나뉘었다(계획 85-4).
  { from: "/cluster", to: "/nodes" },
  // 종류별 폴더 보기는 통합 폴더 화면이 되었다(계획 83). 상세 `/vm-folders/:id`는 `FolderRedirect`가 넘긴다.
  { from: "/vm-folders", to: "/inventory?kind=vm" },
  { from: "/network-folders", to: "/inventory?kind=network" },
  { from: "/storage-folders", to: "/inventory?kind=storage" },
  // ISO는 이미지 화면의 보기가 되었다(계획 116 — 한 대상 한 집)
  { from: "/isos", to: "/images?tab=iso" },
  // 설정 › 구독은 설정 › 라이선스가 되었다(계획 119).
  { from: "/settings/subscription", to: "/settings/license" },
];

/** 옛 폴더 상세 주소의 목록 부분(계획 62 `/{종류}-folders/:id`) */
export const LEGACY_FOLDER_PATHS = ["/vm-folders", "/network-folders", "/storage-folders"] as const;

/** 옛 주소가 지금 권한으로 갈 곳 */
export function legacyTarget(redirect: LegacyRedirect, gate: Gate) {
  for (const id of redirect.groups ?? []) {
    const group = GROUPS.find((g) => g.id === id);
    const first = group && visibleItems(group, gate)[0];
    if (first) {
      return itemHome(first, gate);
    }
  }
  return redirect.to;
}

/** 옛 주소(넘기기 경로)인지. 넘기기 전에 "권한 없음"으로 막지 않는다(`/settings/remotes`는 `/settings` 아래다). */
export function isLegacyPath(pathname: string) {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
  return LEGACY_REDIRECTS.some((redirect) => redirect.from === path);
}

/** 사이드바 없이 전체 폭으로 보이는 경로(콘솔) */
export function isFullWidth(pathname: string) {
  return /^(\/fleet\/c\/[^/]+)?\/vms\/[^/]+\/console\/?$/.test(pathname);
}

/**
 * 화면을 보일지 정하는 권한(`usePermissions()`). `lacks`·`labelled`는 메뉴(사이드바·팔레트)만 묻는다: 그 기능을 모르는 노드가
 * 있는지, 그 레이블을 단 VM이 있는지(`layout/menuGate.ts`) — 없으면 기능·레이블을 따지지 않는다.
 */
export type Gate = Pick<Permissions, "has" | "reads" | "anywhere" | "foldersAllowing"> & {
  lacks?(feature: string): boolean;
  /** 그 레이블 키를 단 VM이 있는지(`NavItem.vmLabel`) — 없으면 레이블을 따지지 않는다 */
  labelled?(key: string): boolean;
  /** 볼 수 있는 노드가 있는지(`NavPage.nodes` — 메뉴만). 없으면 볼 수 있는 폴더가 있는지로 본다. */
  seesNodes?(): boolean;
  /** 그것이 클러스터에 있는지(`NavPage.present` — 사이드바·화면 탭만). 없으면 따지지 않는다. */
  present?(what: NonNullable<NavPage["present"]>): boolean;
  /** 관리자가 내 역할에서 숨긴 항목인지(역할별 메뉴 — 사이드바·팔레트만). 권한이 아니므로 주소로는 열린다. */
  hides?(item: string): boolean;
};

/** 감사 로그를 읽는지: `audit.read`(감사자), 또는 그 권한이 생기기 전의 `cluster.admin` 역할(서버도 같다 — 계획 151) */
export function readsAudit(gate: Pick<Permissions, "has">) {
  return gate.has("audit.read") || gate.has("cluster.admin");
}

export function pageVisible(page: NavPage, gate: Gate) {
  return (
    (!page.kind || gate.reads(page.kind)) &&
    (!page.admin || gate.has("cluster.admin")) &&
    (!page.audit || readsAudit(gate)) &&
    (!page.anywhere || gate.anywhere(page.anywhere)) &&
    (!page.folders || gate.has("system.read") || gate.foldersAllowing("system.read").length > 0) &&
    (!page.nodes ||
      gate.has("cluster.read") ||
      (gate.seesNodes ? gate.seesNodes() : gate.foldersAllowing("system.read").length > 0)) &&
    (!page.present || !gate.present || gate.present(page.present))
  );
}

export function visiblePages(item: NavItem, gate: Gate) {
  return item.pages.filter((page) => pageVisible(page, gate));
}

export function itemVisible(item: NavItem, gate: Gate) {
  return visiblePages(item, gate).length > 0;
}

/** 항목 링크가 가는 곳: 보이는 첫 화면 */
export function itemHome(item: NavItem, gate: Gate) {
  return visiblePages(item, gate)[0]?.to ?? item.pages[0]!.to;
}

/** 이 클러스터에 있는 메뉴인지(모든 노드가 아는 기능, 그 레이블을 단 VM) — 권한은 따지지 않는다 */
export function itemPresent(item: NavItem, gate: Gate) {
  return (
    !(item.feature !== undefined && gate.lacks?.(item.feature)) &&
    !(item.vmLabel !== undefined && gate.labelled?.(item.vmLabel) === false)
  );
}

/** 사이드바에 보일 항목(숨긴 항목 빼고) */
export function visibleItems(group: NavGroup, gate: Gate) {
  return group.items.filter(
    (item) =>
      !item.hidden && !gate.hides?.(item.id) && itemVisible(item, gate) && itemPresent(item, gate),
  );
}

/** 사이드바에서 지금 항목으로 보일 항목인지(숨긴 항목의 화면이면 그 `parent`) */
export function isCurrentItem(hit: NavHit | null, item: NavItem) {
  return hit !== null && (hit.item === item || hit.item.parent === item.id);
}

/** 사이드바 묶음: 보이는 항목이 하나라도 있는 것(숨긴 묶음 빼고) */
export function visibleGroups(gate: Gate) {
  return GROUPS.filter((group) => !group.hidden && visibleItems(group, gate).length > 0);
}

function prefixes(item: NavItem) {
  return [...item.pages.map((page) => page.to), ...(item.match ?? [])];
}

function under(pathname: string, prefix: string) {
  if (prefix === "/") {
    return pathname === "/";
  }
  return pathname === prefix || pathname.startsWith(`${prefix}/`);
}

export interface NavHit {
  group: NavGroup;
  item: NavItem;
  /** 맞은 접두사가 화면이면 그 화면(`match`이면 없음) */
  page?: NavPage;
  /** 맞은 접두사(그 화면의 목록 주소) */
  prefix: string;
}

/** 경로가 속한 묶음과 항목. 가장 긴 접두사가 이긴다(`/vms/-new`는 모든 VM이 아니라 VM 만들기). */
export function navOf(pathname: string): NavHit | null {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
  let best: NavHit | null = null;
  for (const group of GROUPS) {
    for (const item of group.items) {
      for (const prefix of prefixes(item)) {
        if (under(path, prefix) && (!best || prefix.length > best.prefix.length)) {
          best = {
            group,
            item,
            prefix,
            page: item.pages.find((page) => page.to === prefix),
          };
        }
      }
    }
  }
  return best;
}

/** 진단(`/diagnose?kind=`)을 연 대상의 목록 화면 */
const DIAGNOSED_LIST: Record<string, string> = {
  vm: "/vms",
  node: "/nodes",
  task: "/activity",
  alert: "/alerts",
};

/**
 * 메뉴와 이동 경로에서 지금 화면이 있는 자리. 진단은 대상 없이 열 수 없어 메뉴에 없으므로, 들어온 대상의 목록 화면 아래에 있는 것으로
 * 본다. 나머지는 그 경로 그대로다.
 */
export function placeOf({ pathname, search }: { pathname: string; search: string }) {
  const kind = pathname === "/diagnose" ? new URLSearchParams(search).get("kind") : null;
  return (kind && DIAGNOSED_LIST[kind]) ?? pathname;
}

/** 이 경로를 지금 권한으로 볼 수 있는지(맞은 화면, 없으면 항목의 첫 화면으로 본다) */
export function hitVisible(hit: NavHit, gate: Gate) {
  return pageVisible(hit.page ?? hit.item.pages[0]!, gate);
}

/** 지금 경로가 그 항목의 목록 화면(상세가 아님)인지 */
export function onListPage(pathname: string, hit: NavHit) {
  return (pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname) === hit.prefix;
}

/** 계획 77 사이드바가 기억하던 펼친 묶음(`{user}.nav.open`). 이것이 있으면 바뀐 메뉴를 한 번 알린다(계획 80). */
export const OLD_OPEN_KEY = "nav.open";

export interface Crumb {
  label: string;
  /** 없으면 링크가 아니다(묶음 이름, 지금 화면) */
  to?: string;
}

/**
 * 화면의 이름(번역 키) 하나 — **화면 안 탭·제목(h1)·이동 경로 끝이 모두 이것을 읽는다**(계획 85 진단 C6: 같은 화면이 자리마다
 * 다른 이름이던 것). 화면이 여럿인 항목은 그 화면의 `key`(탭 이름), 화면이 하나뿐인 항목과 목차 항목(설정)의 첫 화면은
 * 사이드바 이름(`item.key`)이다 — 화면 `key`는 팔레트가 찾는 긴 이름("방화벽(보안 그룹)")으로 남는다.
 */
export function pageTitleKey(hit: NavHit): string {
  const { item, page } = hit;
  if (!page || item.pages.length === 1 || (item.toc && page === item.pages[0])) {
    return item.key;
  }
  return page.key;
}

/**
 * 이동 경로 `묶음 › 항목 › 화면 › 리소스`. 화면 안 탭이 있는 항목은 탭 이름이 셋째 칸이다(`pageTitleKey`). 이웃한 칸의 이름이
 * 같으면 한 번만 쓴다("가상 머신 › 가상 머신 › web" → "가상 머신 › web", "보호 › 백업 › 백업" → "보호 › 백업" — 계획 85 §3.12).
 * 리소스 이름은 목록 주소 뒤 첫 경로 조각이다(`label`이 주면 그것으로 바꾼다: 폴더 id → 폴더 이름).
 * `t`는 i18n 함수다.
 */
export function crumbsOf(
  pathname: string,
  gate: Gate,
  t: (key: string) => string,
  label?: (prefix: string, segment: string) => string | undefined,
): Crumb[] {
  const hit = navOf(pathname);
  if (!hit) {
    return [];
  }
  const group = { label: t(hit.group.key) };
  const itemLabel = t(hit.item.key);
  if (hit.item.id === "dashboard") {
    return [group, { label: itemLabel }];
  }
  const path = pathname.replace(/\/+$/, "");
  // 원격 들어가기(계획 90-4): "관리 › 전체 클러스터 › B › 그 화면의 경로"(링크는 범위 주소, 화면 경로의 묶음 칸은 뺀다)
  const scope = /^(\/fleet\/c\/([^/]+))(\/.*)?$/.exec(path);
  if (scope) {
    const inner = crumbsOf(scope[3] ?? "/", gate, t, label);
    let name = scope[2]!;
    try {
      name = decodeURIComponent(name);
    } catch {
      // 깨진 주소는 그대로 보인다
    }
    return [
      group,
      { label: itemLabel, to: "/fleet" },
      { label: name, to: scope[1] },
      ...(inner.length > 1 && !inner[0]!.to ? inner.slice(1) : inner).map((c) =>
        c.to ? { ...c, to: scope[1] + (c.to === "/" ? "" : c.to) } : c,
      ),
    ];
  }
  const rest = path.slice(hit.prefix.length + 1).split("/")[0] ?? "";
  const title = t(pageTitleKey(hit));
  // 항목과 이름이 같은 화면(이전·가져오기의 첫 탭, 백업 › 백업)은 한 번만
  const here = title !== itemLabel ? title : undefined;
  // 묶음과 이름이 같은 항목(가상 머신 › 가상 머신)도 한 번만 — 묶음 칸을 뺀다
  const lead = group.label === itemLabel ? [] : [group];
  const item = { label: itemLabel, to: itemHome(hit.item, gate) };
  if (!rest || hit.item.leaf) {
    return here ? [...lead, item, { label: here }] : [...lead, { label: itemLabel }];
  }
  let resource: string;
  try {
    resource = rest === "-new" ? t("nav.new") : decodeURIComponent(rest);
  } catch {
    resource = rest;
  }
  // 리소스 화면도 목록 화면의 경로 그대로 + 리소스(계획 85-4 리뷰 1 — "인프라 › 노드·클러스터 › 노드 › svc01". 목록은
  // "… › 노드", 상세는 "인프라 › 노드 › svc01"로 항목 칸이 빠져 어긋났다)
  return [
    ...lead,
    ...(here ? [item, { label: here, to: hit.prefix }] : [{ label: itemLabel, to: hit.prefix }]),
    { label: label?.(hit.prefix, resource) ?? resource },
  ];
}
