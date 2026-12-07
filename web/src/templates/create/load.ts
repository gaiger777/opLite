// VM 곁 만들기 조각의 문(만들기 개편 CX-9): 목록·상세 화면은 이 파일을 `import()`로만 부른다 — 카드·작성기와 흐름 문구
// (`vmSideCreate.*`)는 처음 열 때 받는다.
import { loadVmSideStrings } from "@/templates/create/strings";

export async function loadCloneCard() {
  const [m] = await Promise.all([import("./CloneCard"), loadVmSideStrings()]);
  return { default: m.CloneCard };
}

export async function loadDeployCreate() {
  const [m] = await Promise.all([import("./DeployCreate"), loadVmSideStrings()]);
  return { default: m.DeployCreate };
}

export async function loadCatalogCard() {
  const [m] = await Promise.all([import("@/images/create/CatalogCard"), loadVmSideStrings()]);
  return { default: m.CatalogCard };
}

export async function loadDownloadCard() {
  const [m] = await Promise.all([import("@/images/create/DownloadCard"), loadVmSideStrings()]);
  return { default: m.DownloadCard };
}

export async function loadDownloadCreate() {
  const [m] = await Promise.all([import("@/images/create/DownloadCreate"), loadVmSideStrings()]);
  return { default: m.DownloadCreate };
}
