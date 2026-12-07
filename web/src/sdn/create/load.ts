// SDN 세우기 조각의 문(만들기 개편 CX-11): SDN 화면은 이 파일을 `import()`로만 부른다 — 작성기와 문구(`setupCreate.*`, 계획 92의
// `sdnAuto.*`)는 처음 열 때 받는다.
import { loadSdnAutoStrings } from "@/sdn/auto/strings";
import { loadSetupStrings } from "@/setup/strings";

export async function loadSdnSetup() {
  const [m] = await Promise.all([import("./SdnSetup"), loadSetupStrings(), loadSdnAutoStrings()]);
  return m;
}
