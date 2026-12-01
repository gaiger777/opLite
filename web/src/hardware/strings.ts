// 노드 하드웨어 탭·BMC 설정의 문구(계획 82-6): 첫 화면 묶음에 넣지 않고 탭을 열 때 두 언어를 함께 더한다(맨 위 키 `hardwareUi`
// 하나라 얕게 더한다 — `dr/strings.ts`와 같은 규약). 대시보드·지도의 작은 칩 문구는 첫 화면 묶음의 `hardware.*`다.
// 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadHardwareStrings(): Promise<void> {
  if (i18n.exists("hardwareUi.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
