// 계정·접근 만들기 조각의 문(만들기 개편 설계 §12): 목록 화면은 이 파일을 `import()`로만 부르고(`React.lazy`), 흐름 조각과 문구를
// 함께 받는다 — 작성기 조각(`composer/`)이 화면 조각에 정적으로 끌려 들어가지 않게.
import { loadAccessStrings } from "@/accounts/create/strings";

export async function quickUser() {
  const [m] = await Promise.all([import("@/accounts/create/user"), loadAccessStrings()]);
  return { default: m.QuickUser };
}

export async function quickToken() {
  const [m] = await Promise.all([import("@/accounts/create/token"), loadAccessStrings()]);
  return { default: m.QuickToken };
}

export async function quickGroup() {
  const [m] = await Promise.all([import("@/permissions/create/group"), loadAccessStrings()]);
  return { default: m.QuickGroup };
}

export async function roleComposer() {
  const [m] = await Promise.all([import("@/permissions/create/role"), loadAccessStrings()]);
  return { default: m.RoleComposer };
}

export async function realmComposer() {
  const [m] = await Promise.all([import("@/realms/create/realm"), loadAccessStrings()]);
  return { default: m.RealmComposer };
}

export async function scimDialog() {
  const [m] = await Promise.all([import("@/realms/ScimDialog"), loadAccessStrings()]);
  return { default: m.ScimDialog };
}

export async function quickFolder() {
  const [m] = await Promise.all([import("@/folders/create/folder"), loadAccessStrings()]);
  return { default: m.QuickFolder };
}
