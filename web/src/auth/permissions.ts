import type { components } from "@/api/schema";
import type { Role, WatchKind } from "@/api/types";

/** 읽기, 쓰기(만들기·고치기·지우기), 동작(시작·정지와 콘솔) */
export type Action = "read" | "write" | "operate";

/** 권한을 따지는 리소스 종류. 이름은 서버의 `Kind`와 같다. */
export type Kind =
  | WatchKind
  | "settings"
  | "user"
  | "api-token"
  | "join-token"
  | "realm"
  | "remote"
  | "ha-check"
  | "ceph"
  | "sdn"
  | "alert-rule"
  | "notification-target"
  | "grant"
  | "group"
  | "access-role"
  // 라우터·유동 IP(계획 66), 부하 분산기·네트워크 옮기기(계획 67): 네트워크 폴더에 든다. watch로는 사건만 받아 보기를
  // 다시 읽는다(`LiveProvider`의 `VIEW_KINDS`).
  | "router"
  | "floating-ip"
  | "load-balancer"
  | "network-migration"
  // 올린 TLS 인증서(계획 178-3): 네트워크 폴더에 든다.
  | "tls-certificate"
  // 공유 폴더(계획 194): 스토리지 폴더에 든다.
  | "shared-folder"
  // S3 버킷(계획 195): 스토리지 폴더에 든다.
  | "s3-bucket"
  // 백업 저장소(계획 68, 루트 — 읽기 `system.read`, 쓰기 `storage.config`). watch로는 사건만 받아 목록을 다시 읽는다.
  | "backup-store"
  // VMware 이전(계획 72): 원본 연결(루트 — 읽기 `cluster.read`, 쓰기 `cluster.admin`), 이전 계획·VM 항목(루트 — 읽기
  // `system.read`). watch로는 사건만 받아 보기를 다시 읽는다. VM 내보내기는 내보낸 VM을 따라 객체마다 거른다.
  | "vmware-source"
  | "vmware-migration"
  | "vmware-vm"
  | "vm-export"
  // 선언형 적용 묶음(계획 73, 루트 — 읽기 `system.read`, 쓰기는 적용 단계마다 그 종류의 권한)
  | "apply-set"
  // ACME 계정·DNS 공급자·인증서(계획 73, 루트 — 읽기 `cluster.read`(가린 보기), 쓰기 `cluster.admin`)
  | "acme-account"
  | "acme-dns"
  | "certificate"
  // 복구 계획·DR 실행(계획 76, 루트 — 읽기 `cluster.read`, 쓰기·실행 `cluster.admin`)
  | "recovery-plan"
  | "dr-run"
  // 연속 복제(계획 196, 읽기 `cluster.read`, 동작 `cluster.admin`)
  | "vm-replica"
  // 네트워크 영역(계획 107, 루트 — 읽기 `system.read`, 쓰기 `cluster.admin`). watch로는 사건만 받아 보기를 다시 읽는다.
  | "network-zone"
  // 포트 미러링(계획 183, 루트 — 읽기 `cluster.read`, 쓰기 `cluster.admin`)
  | "port-mirror"
  // 키 공급자(계획 103, 루트 — 읽기 `cluster.read`(KMIP 클라이언트 키를 뺀 보기), 쓰기 `cluster.admin`)
  | "key-provider"
  // 복구 시험(계획 108, 루트 — 읽기 `system.read`, 쓰기·동작 `backup.restore`). watch로는 사건만 받아 목록을 다시 읽는다.
  | "recovery-check"
  | "recovery-proof"
  // 랜섬웨어 대응(계획 203): 인시던트는 그 VM을 볼 수 있으면 읽고(동작은 루트 `backup.lock`), 정책은 루트
  // `cluster.read`·`cluster.admin`
  | "ransomware-incident"
  | "ransomware-policy"
  // 승인형 AI 운영(계획 204): 제안은 루트 `alert.read`로 보고, 정책은 루트 `cluster.read`·`cluster.admin`
  | "remediation"
  | "remediation-policy"
  // 클러스터 업그레이드(계획 118, 루트 — 읽기 `cluster.read`, 만들기·동작 `cluster.admin`). watch로는 사건만 받아 목록을 다시 읽는다.
  | "cluster-upgrade";

/** 권한(계획 62 설계 §6.2). 이름은 서버의 `Privilege`와 같다. */
export const PRIVILEGES = [
  "system.read",
  "vm.create",
  "vm.delete",
  "vm.config",
  "vm.power",
  "vm.console",
  "vm.snapshot",
  "vm.migrate",
  "vm.clone",
  // 전용 CPU·hugepages(계획 64). 드문 노드 자원이라 내장 operator에는 없다.
  "vm.dedicated",
  "backup.create",
  "backup.restore",
  "backup.delete",
  "backup.job",
  "storage.allocate",
  "storage.config",
  "network.assign",
  "network.config",
  "inventory.folder",
  "inventory.move",
  "inventory.quota",
  "permission.modify",
  "alert.read",
  "alert.manage",
  "cluster.read",
  "cluster.admin",
  // 백업 안 파일 찾아보기·내려받기·되돌려 쓰기(계획 69). 서버 차례대로 마지막이고, 내장 operator에는 없다.
  "backup.file_restore",
  // VM을 OVA/OVF로 내보내기·내려받기(계획 72). 디스크 전체가 클러스터 밖으로 나가므로 내장 operator에는 없다.
  "vm.export",
  // 백업 손 잠금·의심 백업 오탐 표시(계획 78). 루트에서만 보고(폴더 상속 없음) 내장 admin에만 있다 — 보호를 걸고 거두는 일이다.
  "backup.lock",
  // AI 운영 도우미 쓰기(계획 84, 루트만). 비용이 드는 일이라 내장 viewer에는 없다(admin·operator에 있다).
  "assistant.use",
  // VM에 볼륨 붙이기·떼기만(계획 88 — 쿠버네티스 CSI). 내장 operator에 있다.
  "vm.disk",
  // 흐름 보기·관측 켜기·제안(계획 89, VM 객체). 내장 operator에 있고 viewer에는 없다.
  "network.flows",
  // 다른 클러스터로 VM 옮기기·받기(계획 90, VM 객체·대상 폴더). 내장 admin에만 있다(operator에 없다).
  "vm.fleet_move",
  // VM에 GPU 청구 넣기(계획 94, VM 폴더). 내장 operator에 있다(viewer에는 없다).
  "gpu.use",
  // 호스트 폴더(계획 101): VM을 노드 그룹에 놓기(operator에 있다), 노드 유지보수·비우기·얼림 풀기, 대기·깨우기·전원 시험
  // (admin에만). 서버 차례대로 마지막이다.
  "node_group.assign",
  "node.maintain",
  "node.power",
  // 감사 로그 읽기·확인(계획 151, 루트만). 내장 admin과 auditor에 있다.
  "audit.read",
  // 시스템 컨테이너 만들기(계획 175, VM 폴더). 노드의 커널을 함께 쓰므로 내장 admin에만 있다.
  "vm.container",
  // VM에 노드의 USB 장치 붙이기(계획 187, VM 폴더). 노드의 물리 장치라 내장 admin에만 있다.
  "usb.use",
  // VM에 공유 폴더 붙이기(계획 194, 공유 폴더의 스토리지 폴더). 내장 operator에 있다.
  "share.use",
  // S3 버킷의 접근 키(계획 195, 버킷의 스토리지 폴더): 키를 만들면 버킷의 내용을 읽을 수 있다. 내장 operator에 있다.
  "bucket.keys",
] as const;
export type Privilege = (typeof PRIVILEGES)[number];

/** 계정과 비밀을 담은 종류. 읽기도 `cluster.admin`이다(서버 `is_account_kind`). */
const ACCOUNT: ReadonlySet<Kind> = new Set([
  "user",
  "api-token",
  "join-token",
  "realm",
  "notification-target",
  "grant",
  "group",
]);

/** 폴더를 따르는(객체마다 거르는) 종류. 나머지는 루트(클러스터 객체)의 권한으로 본다. */
const FOLDER_KINDS: ReadonlySet<Kind> = new Set([
  "vm",
  "volume",
  "snapshot",
  "backup",
  "vm-import",
  "network",
  "router",
  "floating-ip",
  "load-balancer",
  "network-migration",
  "tls-certificate",
  "shared-folder",
  "s3-bucket",
  // 계획 102-3: 보안 그룹도 공간·네트워크 폴더에 든다(루트면 공용).
  "security-group",
  "storage-pool",
  "task",
  "folder",
  "vm-export",
  "ransomware-incident",
]);

/** 이 종류의 목록·watch를 객체마다 거르는지(루트 권한 없이도 볼 것이 있을 수 있다) */
export function perObject(kind: Kind): boolean {
  return FOLDER_KINDS.has(kind) || kind === "access-role";
}

/** 종류 단위 확인 `(action, kind)`이 요구하는 권한(서버 `kind_privilege`와 같다) */
export function kindPrivilege(action: Action, kind: Kind): Privilege {
  if (ACCOUNT.has(kind)) {
    return "cluster.admin";
  }
  switch (action) {
    case "read":
      return kind === "alert-rule" || kind === "remediation"
        ? "alert.read"
        : FOLDER_KINDS.has(kind) ||
            kind === "backup-store" ||
            kind === "vmware-migration" ||
            kind === "vmware-vm" ||
            kind === "apply-set" ||
            kind === "network-zone" ||
            kind === "recovery-check"
          ? "system.read"
          : "cluster.read";
    case "write":
      switch (kind) {
        case "vm":
          return "vm.config";
        case "vm-import":
          return "vm.create";
        case "volume":
        case "shared-folder":
        case "s3-bucket":
          return "storage.allocate";
        case "backup":
          return "backup.create";
        case "backup-job":
          return "backup.job";
        case "storage-pool":
        case "backup-store":
          return "storage.config";
        case "network":
        case "router":
        case "floating-ip":
        case "load-balancer":
        case "network-migration":
        case "tls-certificate":
        case "security-group":
          return "network.config";
        case "alert-rule":
          return "alert.manage";
        case "folder":
          return "inventory.folder";
        case "vm-export":
          return "vm.export";
        case "recovery-check":
          return "backup.restore";
        default:
          return "cluster.admin";
      }
    case "operate":
      switch (kind) {
        case "vm":
          return "vm.power";
        case "vm-import":
          return "vm.create";
        case "volume":
        case "shared-folder":
        case "s3-bucket":
          return "storage.allocate";
        case "backup":
        case "recovery-check":
          return "backup.restore";
        case "backup-job":
          return "backup.job";
        case "backup-store":
          return "storage.config";
        case "vm-export":
          return "vm.export";
        default:
          return "cluster.admin";
      }
  }
}

const VIEWER: readonly Privilege[] = ["system.read", "cluster.read", "alert.read"];
const OPERATOR: readonly Privilege[] = [
  ...VIEWER,
  "vm.create",
  "vm.delete",
  "vm.config",
  "vm.power",
  "vm.console",
  "vm.snapshot",
  "vm.migrate",
  "vm.clone",
  "backup.create",
  "backup.restore",
  "backup.delete",
  "backup.job",
  "storage.allocate",
  "network.assign",
  "assistant.use",
  "vm.disk",
  "network.flows",
  "gpu.use",
  "node_group.assign",
  "share.use",
  "bucket.keys",
];

/** 내장 역할의 권한(서버 `builtin_privileges`). 전역 역할은 루트에 건 grant다. */
export function builtinPrivileges(role: Role): readonly Privilege[] {
  switch (role) {
    case "admin":
      return PRIVILEGES;
    case "operator":
      return OPERATOR;
    case "auditor":
      return [...VIEWER, "audit.read"];
    case "viewer":
      return VIEWER;
    case "none":
      return [];
  }
}

/**
 * 역할만으로 본 종류 단위 확인(옛 `RoleAuthorizer`와 같다). 권한을 아직 받지 못했을 때의 기본값이 쓰고, 객체 권한은
 * `usePermissions()`의 `Permissions`가 본다.
 */
export function can(role: Role, action: Action, kind: Kind): boolean {
  return builtinPrivileges(role).includes(kindPrivilege(action, kind));
}

/**
 * 폴더를 둘 수 있는 객체 종류(서버 `FolderKind::member_kinds` — 네트워크 폴더에는 라우터·유동 IP(계획 66)와 부하 분산기·
 * 네트워크 옮기기(계획 67)도 든다)
 */
export type MemberKind =
  | "vm"
  | "network"
  | "router"
  | "floating-ip"
  | "load-balancer"
  | "network-migration"
  | "tls-certificate"
  | "shared-folder"
  | "s3-bucket"
  | "storage-pool"
  // 호스트 폴더(계획 101)
  | "node"
  | "node-group"
  // 계획 102-3
  | "security-group";

/** 권한을 따지는 대상: 루트(클러스터), 폴더 자체, 객체(폴더 안, `folder`가 없으면 루트) */
export type Target =
  | { type: "root" }
  | { type: "folder"; id: string }
  | { type: "object"; kind: MemberKind; id?: string; folder?: string | null };

export const ROOT: Target = { type: "root" };

/** 객체 대상. `id`가 없으면 그 폴더에 새로 둘 객체다. */
export function objectTarget(
  kind: MemberKind,
  item: { id?: string; spec: { folder?: string | null } } | null,
  folder?: string | null,
): Target {
  return { type: "object", kind, id: item?.id, folder: item ? item.spec.folder : folder };
}

type Mine = components["schemas"]["MyPermissions"];

function setOf(names: readonly string[] | undefined): ReadonlySet<Privilege> {
  return new Set((names ?? []) as Privilege[]);
}

/**
 * 내 권한(`GET /permissions/mine`). 객체의 유효 권한 = 그 객체 폴더 안의 권한(`contents`, 루트면 `root_contents`)
 * ∪ 그 객체에 직접 건 권한(`objects`) ∪ 루트의 네트워크·풀이면 공간 구성원의 공용 권한(`shared`, 계획 102). 서버가 실제로
 * 막고, 화면은 없는 동작을 숨기는 데만 쓴다.
 */
export class Permissions {
  private readonly all: boolean;
  private readonly rootSet: ReadonlySet<Privilege>;
  private readonly rootContents: ReadonlySet<Privilege>;
  private readonly folders: Map<string, ReadonlySet<Privilege>>;
  private readonly contents: Map<string, ReadonlySet<Privilege>>;
  private readonly objects: Map<string, ReadonlySet<Privilege>>;
  private readonly shared: Map<string, ReadonlySet<Privilege>>;
  /** 어디서든 가진 권한(+ 만들기·팔레트가 "만들 곳이 하나라도 있나"를 본다) */
  private readonly any: ReadonlySet<Privilege>;

  constructor(mine: Mine) {
    this.all = mine.all;
    this.rootSet = setOf(mine.root);
    this.rootContents = setOf(mine.root_contents);
    this.folders = new Map(Object.entries(mine.folders).map(([id, p]) => [id, setOf(p)]));
    this.contents = new Map(Object.entries(mine.contents).map(([id, p]) => [id, setOf(p)]));
    this.objects = new Map(mine.objects.map((o) => [`${o.kind}/${o.id}`, setOf(o.privileges)]));
    this.shared = new Map(Object.entries(mine.shared ?? {}).map(([kind, p]) => [kind, setOf(p)]));
    this.any = new Set([
      ...this.rootSet,
      ...this.rootContents,
      ...[
        ...this.folders.values(),
        ...this.contents.values(),
        ...this.objects.values(),
        ...this.shared.values(),
      ].flatMap((s) => [...s]),
    ]);
  }

  /** 전역 역할만 있는 것처럼(권한을 받기 전·옛 서버) */
  static fromRole(role: Role): Permissions {
    const privileges = [...builtinPrivileges(role)];
    return new Permissions({
      all: role === "admin",
      root: privileges,
      root_contents: privileges,
      folders: {},
      contents: {},
      objects: [],
    });
  }

  /** 대상에서 이 권한이 있는지(기본은 루트) */
  has(privilege: Privilege, target: Target = ROOT): boolean {
    if (this.all) {
      return true;
    }
    switch (target.type) {
      case "root":
        return this.rootSet.has(privilege);
      case "folder":
        return this.folders.get(target.id)?.has(privilege) ?? false;
      case "object": {
        // 표에 없는 폴더(권한을 읽은 뒤 생긴 폴더 포함)도 루트에서 내려온 것은 받는다. 루트의 것은 모든 폴더의
        // `contents`에 들어 있으므로, 표에 있는데 비었으면 루트의 것도 비었다.
        const inside = target.folder
          ? (this.contents.get(target.folder) ?? this.rootContents)
          : this.rootContents;
        return (
          inside.has(privilege) ||
          (target.id !== undefined &&
            ((this.objects.get(`${target.kind}/${target.id}`)?.has(privilege) ?? false) ||
              (!target.folder && (this.shared.get(target.kind)?.has(privilege) ?? false))))
        );
      }
    }
  }

  /** 어딘가(루트·폴더·객체)에 이 권한이 있다 */
  anywhere(privilege: Privilege): boolean {
    return this.all || this.any.has(privilege);
  }

  /**
   * 이 종류의 목록을 물을지(`useList`·watch). 노드(계획 101)는 루트 `cluster.read`면 전부, 아니면 호스트 폴더·공간으로
   * 위임받은 것만 서버가 준다 — 어느 폴더든 보거나 노드에 직접 받은 권한이 있으면 묻는다. 나머지는 `reads`다.
   */
  lists(kind: Kind): boolean {
    if (kind === "node" && !this.reads(kind)) {
      return (
        this.foldersWith("system.read").length > 0 ||
        [...this.objects.keys()].some((key) => key.startsWith("node/"))
      );
    }
    return this.reads(kind);
  }

  /** 종류 단위 루트 확인(옛 `can(role, action, kind)` 자리). 객체가 있는 곳은 `has(priv, target)`을 쓴다. */
  can(action: Action, kind: Kind): boolean {
    return this.has(kindPrivilege(action, kind));
  }

  /** 이 종류를 읽을 수 있는지: 객체마다 거르는 종류는 늘 참(서버가 거른다), 나머지는 루트에서 */
  reads(kind: Kind): boolean {
    return perObject(kind) || this.has(kindPrivilege("read", kind));
  }

  /** 새 객체를 둘 수 있는 VM·네트워크·스토리지 폴더 id(루트 포함은 `has(priv)`로 본다) */
  foldersWith(privilege: Privilege): string[] {
    return [...this.contents].filter(([, set]) => set.has(privilege)).map(([id]) => id);
  }

  /** 폴더 자체에 이 권한이 있는 폴더 id */
  foldersAllowing(privilege: Privilege): string[] {
    return [...this.folders].filter(([, set]) => set.has(privilege)).map(([id]) => id);
  }
}
