// 그룹 폼의 값·검사·요청(그룹 빠른 카드 `permissions/create/group.tsx`와 자세히·고치기 대화상자가 함께 쓴다 — 요청 바이트 같음).
import type { ExternalGroupRef } from "@/api/types";
import { validName } from "@/vms/form";

/** 디렉터리 그룹 이름의 최대 길이(서버 `MAX_EXTERNAL_GROUP`) */
export const MAX_EXTERNAL_GROUP = 1024;

export interface GroupValues {
  name: string;
  description: string;
  /** 구성원 사용자 id */
  members: string[];
  external: ExternalGroupRef[];
}

export const emptyGroup = (): GroupValues => ({
  name: "",
  description: "",
  members: [],
  external: [],
});

/**
 * 검사(값은 번역 키). `creating`이면 이름도 본다. `deleted(realm)`은 지운 영역인지(목록을 읽은 뒤에만 안다 — 저장을 막는다).
 */
export function checkGroup(
  v: GroupValues,
  { creating, deleted }: { creating: boolean; deleted(realm: string): boolean },
): Record<string, string> {
  const found: Record<string, string> = {};
  if (creating && !validName(v.name)) {
    found.name = "forms.name";
  }
  if (v.external.some((e) => !e.realm || !e.group.trim())) {
    found.external = "groupEditor.badExternal";
  } else if (v.external.some((e) => deleted(e.realm))) {
    found.external = "groupEditor.deletedRealm";
  } else if (v.external.some((e) => e.group.trim().length > MAX_EXTERNAL_GROUP)) {
    found.external = "groupEditor.longExternal";
  }
  return found;
}

/** `POST /groups`·`PUT /groups/{key}`의 `spec` */
export function groupSpec(v: GroupValues) {
  return {
    members: [...v.members],
    external: v.external.map((e) => ({ realm: e.realm, group: e.group.trim() })),
    description: v.description,
  };
}
