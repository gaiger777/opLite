// 권한을 사람 말로(계획 83 §6.3): 사용자로 확인·역할 카드 요약·역할 비교가 함께 쓰는 묶음.
import type { TFunction } from "i18next";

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

/** 역할 이름(내장은 번역) */
export function roleLabel(t: TFunction, role: AccessRole): string {
  return role.builtin ? t(`roles.${role.name}`) : role.name;
}
