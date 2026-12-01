// 권한을 사람 말로(계획 83 §6.3): 사용자로 확인·역할 카드 요약·역할 비교가 함께 쓰는 묶음, 추천 역할(공간 운영자·관리자).
import type { TFunction } from "i18next";

import { api, ApiError, call } from "@/api/client";
import type { AccessRole } from "@/api/types";
import type { Privilege } from "@/auth/permissions";

/** 사람 말 묶음(설계 §6.3 차례). 문구는 `inventory.human.<id>`다. */
export const HUMAN: readonly { id: string; privileges: readonly Privilege[] }[] = [
  { id: "view", privileges: ["system.read"] },
  { id: "power", privileges: ["vm.power"] },
  { id: "console", privileges: ["vm.console"] },
  { id: "snapshot", privileges: ["vm.snapshot"] },
  { id: "create", privileges: ["vm.create"] },
  { id: "delete", privileges: ["vm.delete"] },
  { id: "config", privileges: ["vm.config"] },
  { id: "network", privileges: ["network.assign"] },
  { id: "disk", privileges: ["storage.allocate"] },
  { id: "backup", privileges: ["backup.create", "backup.restore"] },
  { id: "move", privileges: ["inventory.move"] },
  { id: "folder", privileges: ["inventory.folder"] },
  { id: "grant", privileges: ["permission.modify"] },
  { id: "quota", privileges: ["inventory.quota"] },
];

/**
 * 권한 목록을 사람 말로(미리 보기의 "새로 생기는 권한"): 닿는 묶음 이름을 설계 차례대로, 어느 묶음에도 들지 않는 것(경보 읽기·
 * 복제 같은)은 "외 n개"로 센다.
 */
export function humanPrivileges(t: TFunction, privileges: readonly string[]): string {
  const has = new Set(privileges);
  const groups = HUMAN.filter((h) => h.privileges.some((p) => has.has(p)));
  const covered = new Set<string>(groups.flatMap((h) => h.privileges));
  const names = groups.map((h) => t(`inventory.human.${h.id}`));
  const rest = privileges.filter((p) => !covered.has(p)).length;
  if (rest === 0) {
    return names.join(", ");
  }
  if (names.length === 0) {
    return t("inventory.human.others", { count: rest });
  }
  return t("inventory.human.andMore", { list: names.join(", "), count: rest });
}

/** 역할 한 줄 요약: 내장은 고정 문구, 사용자 정의는 설명(없으면 가진 묶음 이름들) */
export function roleSummary(t: TFunction, role: AccessRole): string {
  if (role.builtin) {
    return t(`inventory.roleSummary.${role.name}`);
  }
  if (role.description) {
    return role.description;
  }
  const has = new Set(role.privileges);
  return HUMAN.filter((h) => h.privileges.some((p) => has.has(p)))
    .map((h) => t(`inventory.human.${h.id}`))
    .join(" · ");
}

/** 역할 이름(내장은 번역, 추천 역할은 화면 이름) */
export function roleLabel(t: TFunction, role: AccessRole): string {
  if (role.builtin) {
    return t(`roles.${role.name}`);
  }
  const recommended = RECOMMENDED.find((r) => r.name === role.name);
  return recommended ? t(`inventory.recommended.${recommended.id}`) : role.name;
}

const SPACE_OPERATOR: readonly Privilege[] = [
  "system.read",
  "alert.read",
  "vm.create",
  "vm.delete",
  "vm.config",
  "vm.power",
  "vm.console",
  "vm.snapshot",
  "vm.clone",
  "vm.migrate",
  "backup.create",
  "backup.restore",
  "storage.allocate",
  "network.assign",
];

/**
 * 추천 역할 둘(설계 §6.2): 공간 운영자(VM·백업·네트워크 붙이기·풀에 디스크)와 공간 관리자(운영자 + 폴더 정리·옮기기·
 * 권한 주기·네트워크 설정·백업 지우기 — 자기 상한을 올리지 못하게 할당량은 없다). 서버 내장 역할이 아니라 사용자 정의 역할이다.
 */
export const RECOMMENDED = [
  { id: "operator", name: "space-operator", privileges: SPACE_OPERATOR },
  {
    id: "admin",
    name: "space-admin",
    privileges: [
      ...SPACE_OPERATOR,
      "inventory.folder",
      "inventory.move",
      "permission.modify",
      "network.config",
      "backup.delete",
    ] as readonly Privilege[],
  },
] as const;

/** 아직 없는 추천 역할 */
export function missingRecommended(roles: readonly AccessRole[] | undefined) {
  if (!roles) {
    return [];
  }
  return RECOMMENDED.filter((r) => !roles.some((x) => !x.builtin && x.name === r.name));
}

/** 없는 추천 역할을 만든다(이름이 있으면 건너뜀) */
export async function createRecommended(t: TFunction, roles: readonly AccessRole[] | undefined) {
  for (const role of missingRecommended(roles)) {
    await call(
      api.POST("/access-roles", {
        body: {
          name: role.name,
          description: t(`inventory.recommendedSummary.${role.id}`),
          privileges: [...role.privileges],
        },
      }),
    );
  }
}

/** 추천 역할을 만들지 못한 까닭(이름이 이미 있으면 다른 사람이 먼저 만든 것 — 다시 읽으면 보인다) */
export function recommendedError(t: TFunction, err: unknown): string {
  const message =
    err instanceof ApiError && err.status === 403
      ? t("inventory.recommended.forbidden")
      : err instanceof Error
        ? err.message
        : String(err);
  return t("inventory.recommended.failed", { message });
}
