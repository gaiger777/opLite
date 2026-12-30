// 만들기 판의 전체 목록(만들기 개편 설계 §8): 종류·경로·권한·묶음. 늦은 조각이다 — 팔레트가 쓰는 첫 화면 목록은 `layout/create.ts`.
// 이름은 `composer.kind.<id>`, 묶음은 `composer.group.<group>`. 찾기는 그 언어 이름과 영어 낱말(`terms`)을 함께 본다.
// 흐름 단계(CX-3~11)는 자기 줄만 고친다: 목록 화면이 `?create=1`을 받게 되면 `to`에 붙이고, "비슷하게"를 켜면 `similar: true`.
import type { Kind, Permissions, Privilege } from "@/auth/permissions";

export const CREATE_GROUPS = [
  "compute",
  "storage",
  "network",
  "protection",
  "monitoring",
  "access",
] as const;
export type CreateGroup = (typeof CREATE_GROUPS)[number];

/** 만들 권한: 권한 하나(어디서든, `root`면 루트에서) 또는 종류의 쓰기 */
export type CreateGate = { privilege: Privilege; root?: boolean } | { write: Kind };

export interface CatalogEntry {
  id: string;
  group: CreateGroup;
  /** 여는 곳: 목록 화면 `?create=1`(빠른 카드·서랍이 열림) 또는 만들기 화면 */
  to: string;
  gate: CreateGate;
  /** 찾는 영어 낱말(화면 언어와 상관없이) */
  terms: string;
  /** "비슷하게 만들기"(`?create=1&from=<키>`)를 받는 흐름 */
  similar?: boolean;
}

export const CATALOG: readonly CatalogEntry[] = [
  {
    id: "vm",
    group: "compute",
    to: "/vms/-new",
    gate: { privilege: "vm.create" },
    terms: "virtual machine vm",
  },
  {
    id: "import",
    group: "compute",
    to: "/migrations/-new",
    gate: { privilege: "vm.create", root: true },
    terms: "import migration migrate ova esxi disk",
  },
  {
    id: "vmware-source",
    group: "compute",
    to: "/migrations/sources?create=1",
    gate: { write: "vmware-source" },
    terms: "vmware vcenter esxi source connection",
  },
  {
    id: "image",
    group: "compute",
    to: "/images?tab=catalog&create=1",
    gate: { write: "settings" },
    terms: "image catalog cloud template",
  },
  {
    id: "pool",
    group: "storage",
    to: "/storage-pools?create=1",
    gate: { privilege: "cluster.admin", root: true },
    terms: "storage pool nfs lvm zfs ceph rbd cephfs iscsi",
    similar: true,
  },
  // Ceph·SDN은 하나뿐인 설정이다: 세우기 작성기·서랍(`?create=1`)을 연다. 이미 세웠으면 그 화면이 상태를 보인다.
  {
    id: "ceph",
    group: "storage",
    to: "/ceph?create=1",
    gate: { write: "ceph" },
    terms: "ceph rbd cephfs cluster osd monitor setup",
  },
  {
    id: "volume",
    group: "storage",
    to: "/volumes?create=1",
    gate: { privilege: "storage.allocate" },
    terms: "volume disk",
  },
  {
    id: "iso",
    group: "storage",
    to: "/images?tab=iso&create=1",
    gate: { privilege: "storage.allocate" },
    terms: "iso upload download image installer",
  },
  {
    id: "backup-store",
    group: "storage",
    to: "/backup-stores?create=1",
    gate: { privilege: "storage.config", root: true },
    terms: "backup store s3 dedup repository",
    similar: true,
  },
  {
    id: "network",
    group: "network",
    to: "/networks?create=1",
    similar: true,
    gate: { privilege: "network.config" },
    terms: "network sdn vxlan vlan bridge subnet",
  },
  {
    id: "sdn",
    group: "network",
    to: "/sdn?create=1",
    gate: { write: "sdn" },
    terms: "sdn ovn virtual network overlay setup",
  },
  {
    id: "router",
    group: "network",
    to: "/routers?create=1",
    gate: { privilege: "network.config" },
    terms: "router gateway snat",
  },
  {
    id: "floating-ip",
    group: "network",
    to: "/floating-ips?create=1",
    gate: { privilege: "network.config" },
    terms: "floating ip public address",
  },
  {
    id: "load-balancer",
    group: "network",
    to: "/load-balancers?create=1",
    similar: true,
    gate: { privilege: "network.config" },
    terms: "load balancer lb vip listener",
  },
  {
    id: "security-group",
    group: "network",
    to: "/security-groups?create=1",
    gate: { write: "security-group" },
    terms: "security group firewall rules",
  },
  {
    id: "backup-job",
    group: "protection",
    to: "/backup-jobs?create=1",
    gate: { privilege: "backup.job", root: true },
    terms: "backup schedule job",
    similar: true,
  },
  {
    id: "ha-group",
    group: "protection",
    to: "/ha-groups?create=1",
    gate: { write: "ha-group" },
    terms: "ha group high availability",
    similar: true,
  },
  {
    id: "ha-check",
    group: "protection",
    to: "/ha-checks?create=1",
    gate: { write: "ha-check" },
    terms: "ha check health probe",
    similar: true,
  },
  {
    id: "placement-rule",
    group: "protection",
    to: "/placement-rules?create=1",
    gate: { write: "placement-rule" },
    terms: "placement rule affinity anti-affinity",
    similar: true,
  },
  {
    id: "dr-plan",
    group: "protection",
    to: "/dr-plans/-new",
    gate: { write: "recovery-plan" },
    terms: "disaster recovery dr plan",
    similar: true,
  },
  {
    id: "alert-rule",
    group: "monitoring",
    to: "/alerts/rules/-new",
    gate: { write: "alert-rule" },
    terms: "alert rule alarm",
    similar: true,
  },
  {
    id: "notification-target",
    group: "monitoring",
    to: "/settings/notifications?create=1",
    gate: { write: "notification-target" },
    terms: "notification target email smtp webhook",
    similar: true,
  },
  {
    id: "flow-watch",
    group: "monitoring",
    to: "/flows?create=1",
    gate: { privilege: "network.flows" },
    terms: "flow watch observe traffic",
  },
  {
    id: "user",
    group: "access",
    to: "/settings/users?create=1",
    gate: { write: "user" },
    terms: "user account",
  },
  {
    id: "api-token",
    group: "access",
    to: "/settings/tokens?create=1",
    gate: { write: "api-token" },
    terms: "api token key",
  },
  {
    id: "group",
    group: "access",
    to: "/settings/groups?create=1",
    gate: { write: "group" },
    terms: "group team members",
  },
  {
    id: "role",
    group: "access",
    to: "/settings/roles?create=1",
    gate: { write: "access-role" },
    terms: "role permission privilege",
  },
  {
    id: "realm",
    group: "access",
    to: "/settings/realms?create=1",
    gate: { write: "realm" },
    terms: "realm ldap oidc sso directory",
    similar: true,
  },
  {
    id: "certificate",
    group: "access",
    to: "/settings/certificates?create=1",
    gate: { write: "certificate" },
    terms: "certificate tls acme lets encrypt",
    similar: true,
  },
  {
    id: "remote",
    group: "access",
    to: "/remotes/-manage?create=1",
    gate: { write: "remote" },
    terms: "remote cluster connection",
  },
];

/** 이 사용자가 만들 수 있는 것(계획 62: 폴더에만 권한이 있어도 어디서든 그 권한이 있으면) */
export function allowedEntries(
  perms: Pick<Permissions, "has" | "anywhere" | "can">,
): CatalogEntry[] {
  return CATALOG.filter(({ gate }) =>
    "write" in gate
      ? perms.can("write", gate.write)
      : gate.root
        ? perms.has(gate.privilege)
        : perms.anywhere(gate.privilege),
  );
}

/** 도우미 초안을 여는 주소: 그 흐름 `?create=1&draft=<id>`(초안을 두지 못했으면 초안 없이 — CX-12) */
export function draftHref(entry: CatalogEntry, draft: string | null): string {
  const [path, query = ""] = entry.to.split("?");
  const params = new URLSearchParams(query);
  params.set("create", "1");
  if (draft) {
    params.set("draft", draft);
  }
  return `${path}?${params}`;
}

/** "비슷하게 만들기" 주소: 그 흐름 `?create=1&from=<키>`. 흐름이 받지 않으면 null. */
export function similarHref(entry: CatalogEntry, key: string): string | null {
  if (!entry.similar) {
    return null;
  }
  const [path, query = ""] = entry.to.split("?");
  const params = new URLSearchParams(query);
  params.set("create", "1");
  params.set("from", key);
  return `${path}?${params}`;
}
