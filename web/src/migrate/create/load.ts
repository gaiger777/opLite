// 새 이전 작성기 조각의 문(만들기 개편 CX-10): 새 이전 화면(`NewMigrationPage`)은 이 파일을 `import()`로만 부른다 — 작성기·원본
// 흐름과 문구(`migrateCreate.*`)는 처음 열 때 받는다(이전 목록 화면은 받지 않는다).
import { loadMigrateCreateStrings } from "@/migrate/create/strings";

export async function loadMigrationCreate() {
  const [m] = await Promise.all([import("./MigrationCreate"), loadMigrateCreateStrings()]);
  return { default: m.MigrationCreate };
}

export async function loadImportTarget() {
  const [m] = await Promise.all([import("./ImportTarget"), loadMigrateCreateStrings()]);
  return { default: m.ImportTarget };
}
