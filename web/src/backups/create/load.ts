// 보호 만들기 조각의 문(만들기 개편 CX-6): 목록·상세 화면은 이 파일을 `import()`로만 부른다 — 작성기·빠른 카드와 흐름 문구
// (`protectCreate.*`)는 처음 열 때 받는다.
import { loadProtectStrings } from "@/backups/create/strings";

export async function loadJobCreate() {
  const [m] = await Promise.all([import("./JobCreate"), loadProtectStrings()]);
  return { default: m.JobCreate };
}

export async function loadBackupNow() {
  const [m] = await Promise.all([import("./BackupNow"), loadProtectStrings()]);
  return { default: m.BackupNowCard };
}

export async function loadSnapshotCard() {
  const [m] = await Promise.all([import("./SnapshotCard"), loadProtectStrings()]);
  return { default: m.SnapshotCard };
}

export async function loadGroupCreate() {
  const [m] = await Promise.all([import("@/ha-groups/create/GroupCreate"), loadProtectStrings()]);
  return { default: m.GroupCreate };
}

export async function loadCheckCreate() {
  const [m] = await Promise.all([import("@/ha-checks/create/CheckCreate"), loadProtectStrings()]);
  return { default: m.CheckCreate };
}
