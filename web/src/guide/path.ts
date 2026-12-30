// 학습 경로(계획 198): 초보자가 차례로 배우는 단원. 단원은 메뉴 화면 하나이고, 설명과 그림은 그 화면의 도움말 주제(`nav.ts`의
// `help`), 실습은 그 화면의 시작 단계(`GUIDE_STEPS`)다 — 글을 두 벌 두지 않는다. 장 이름은 `pageGuide.learn.chapter.<id>`.
import { guideId } from "@/guide/steps";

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
      "/backup-jobs",
      "/backups",
      "/backup-stores",
      "/settings/state-backup",
      "/remotes",
      "/dr-plans",
      "/patches",
    ],
  },
  {
    id: "access",
    units: [
      "/settings/users",
      "/settings/account",
      "/inventory",
      "/settings/groups",
      "/settings/permissions",
      "/settings/realms",
      "/settings/hardening",
      "/security",
    ],
  },
  {
    id: "operate",
    units: [
      "/alerts",
      "/settings/notifications",
      "/activity",
      "/history",
      "/capacity-planning",
      "/usage",
      "/settings/resources",
      "/settings/updates",
    ],
  },
  {
    id: "expand",
    units: [
      "/migrations",
      "/shares",
      "/ceph",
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

/** 단원의 주소 이름(`/learn?unit=<id>`) */
export const unitId = guideId;

export interface Place {
  chapter: Chapter;
  /** 장 안에서 몇 번째(1부터) */
  n: number;
}

/** 이 메뉴 화면이 학습 경로의 어디인지 */
export function placeInPath(path: string): Place | undefined {
  for (const chapter of CHAPTERS) {
    const i = chapter.units.indexOf(path);
    if (i !== -1) return { chapter, n: i + 1 };
  }
  return undefined;
}
