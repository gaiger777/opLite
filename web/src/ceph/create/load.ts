// Ceph 만들기 조각의 문(만들기 개편 CX-11): Ceph 화면은 이 파일을 `import()`로만 부른다 — 작성기·빠른 카드와 문구(`setupCreate.*`)는
// 처음 열 때 받는다.
import { loadSetupStrings } from "@/setup/strings";

export async function loadCephSetup() {
  const [m] = await Promise.all([import("./CephSetup"), loadSetupStrings()]);
  return { default: m.CephSetup };
}

export async function loadCephCards() {
  const [m] = await Promise.all([import("./quick"), loadSetupStrings()]);
  return m;
}
