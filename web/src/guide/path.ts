// 도움말(웹 매뉴얼)의 목차(계획 198): 초보자가 차례로 배우는 순서다. 단원은 메뉴 화면 하나이고, 설명과 그림은 그 화면의 도움말 주제
// (`nav.ts`의 `help`), 실습은 그 화면의 시작 단계(`GUIDE_STEPS`)다 — 글을 두 벌 두지 않는다. 장 이름은 `pageGuide.manual.chapter.<id>`.
export interface Chapter {
  id: string;
  /** 메뉴 화면 주소(차례대로) */
  units: readonly string[];
}

export const CHAPTERS: readonly Chapter[] = [
  { id: "basics", units: ["/", "/nodes", "/tasks"] },
  {
    id: "firstVm",
    units: ["/storage-pools", "/networks", "/images", "/vms", "/volumes", "/templates"],
  },
  {
    id: "network",
    units: [
      "/security-groups",
      "/networks/topology",
      "/sdn",
      "/routers",
      "/floating-ips",
      "/load-balancers",
      "/tls-certificates",
    ],
  },
  {
    id: "availability",
    units: [
      "/settings/ha",
      "/ha-groups",
      "/ha-preview",
      "/ha-checks",
      "/placement-rules",
      "/placement",
    ],
  },
  {
    id: "protect",
    units: [
      "/snapshots",
      "/backup-jobs",
      "/backups",
      "/backup-stores",
      "/recovery-proofs",
      "/ransomware",
      "/settings/state-backup",
      "/remotes",
      "/dr-plans",
    ],
  },
  {
    id: "access",
    units: [
      "/settings/users",
      "/settings/account",
      "/inventory",
      "/settings/groups",
      "/settings/roles",
      "/settings/realms",
      "/settings/hardening",
      "/security",
    ],
  },
  {
    id: "operate",
    units: [
      "/alerts",
      "/remediations",
      "/settings/notifications",
      "/activity",
      "/history",
      "/capacity-planning",
      "/usage",
      "/settings/resources",
      "/settings/updates",
      "/patches",
    ],
  },
  {
    id: "expand",
    units: [
      "/migrations",
      "/shares",
      "/ceph",
      "/buckets",
      "/node-groups",
      "/gpu",
      "/kubernetes",
      "/settings/key-providers",
      "/apply-sets",
      "/settings/ai",
      "/fleet",
    ],
  },
];

/** 이 메뉴 화면이 든 장 */
export function chapterOf(path: string): Chapter | undefined {
  return CHAPTERS.find((chapter) => chapter.units.includes(path));
}
