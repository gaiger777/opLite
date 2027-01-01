// 도움말을 사용자의 권한에 맞춘다(사용자 2026-12-31): 화면에서 무엇을 바꾸는 데 필요한 권한. 여기에 없는 화면은 모두에게 조회
// 화면이거나(작업·활동·사용량 …) 관리자만 여는 화면이라 설명이 같다. 키는 메뉴 표의 도움말 주제(`nav.ts`의 `help`)이고, 권한이 하나도
// 없는 사용자에게는 쓰는 법 대신 `helpInfo.<주제>.page.view`(이 화면에서 확인할 것)를 보인다.
import type { Permissions, Privilege } from "@/auth/permissions";

export type HelpPart = "what" | "when" | "how" | "example" | "caution" | "view";
const FULL: readonly HelpPart[] = ["what", "when", "how", "example", "caution"];
const READ_ONLY: readonly HelpPart[] = ["what", "view", "how"];

/** 화면 설명에 보이는 구역(차례대로). 도움말의 검색도 이것만 찾는다. */
export const lessonParts = (readOnly: boolean) => (readOnly ? READ_ONLY : FULL);

export const PAGE_PRIVILEGES: Readonly<Record<string, readonly Privilege[]>> = {
  alerts: ["alert.manage"],
  remediations: ["cluster.admin", "alert.manage"],
  // 적용은 YAML에 든 리소스마다의 권한을 본다
  applySets: ["vm.config", "network.config", "cluster.admin"],
  folders: ["inventory.folder", "inventory.move", "inventory.quota", "permission.modify"],
  vms: [
    "vm.create",
    "vm.container",
    "vm.power",
    "vm.console",
    "vm.config",
    "vm.snapshot",
    "vm.clone",
    "vm.migrate",
    "vm.fleet_move",
    "vm.export",
    "vm.delete",
    "backup.create",
  ],
  templates: ["vm.create", "vm.clone", "vm.config", "vm.delete"],
  images: ["storage.allocate", "vm.create"],
  migrations: ["vm.create"],
  vmwareSources: ["cluster.admin"],
  vmExports: ["vm.export"],
  nodes: ["node.maintain", "node.power", "cluster.admin"],
  gpu: ["gpu.use", "cluster.admin"],
  nodeGroups: ["cluster.admin"],
  pools: ["storage.config"],
  volumes: ["storage.allocate"],
  shares: ["storage.allocate", "share.use"],
  buckets: ["storage.allocate", "bucket.keys"],
  ceph: ["cluster.admin"],
  networks: ["network.config"],
  routers: ["network.config"],
  fip: ["network.config", "network.assign"],
  lb: ["network.config"],
  tlsCerts: ["network.config"],
  mirrors: ["cluster.admin"],
  sdn: ["cluster.admin"],
  securityGroups: ["network.config"],
  flowSuggestions: ["network.config"],
  haGroups: ["cluster.admin"],
  haChecks: ["cluster.admin"],
  placementRules: ["cluster.admin"],
  placement: ["vm.migrate", "cluster.admin"],
  snapshots: ["vm.snapshot", "vm.config"],
  backups: [
    "backup.create",
    "backup.restore",
    "backup.file_restore",
    "backup.delete",
    "backup.lock",
  ],
  backupJobs: ["backup.job"],
  backupStores: ["storage.config"],
  recoveryProofs: ["cluster.admin"],
  ransomwareResponse: ["cluster.admin", "backup.lock"],
  remotes: ["cluster.admin"],
  dr: ["cluster.admin"],
};

/** 이 화면에서 할 수 있는 일과 권한이 없는 일. `readOnly`는 바꿀 수 있는 것이 하나도 없다는 뜻이다. */
export function pageAccess(help: string, perms: Pick<Permissions, "anywhere">) {
  const all = PAGE_PRIVILEGES[help] ?? [];
  const can = all.filter((p) => perms.anywhere(p));
  const cannot = all.filter((p) => !can.includes(p));
  return { can, cannot, readOnly: all.length > 0 && can.length === 0 };
}
