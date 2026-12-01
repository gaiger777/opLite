// 용량 예측·HA 대비·시뮬레이션(계획 81)의 문구: 첫 화면 묶음에 넣지 않고 용량 계획 화면·홈 위젯·노드 상세 칸·비우기 미리 보기를
// 읽을 때 두 언어를 함께 더한다(DR `dr/strings.ts`와 같은 규약 — 맨 위 키 `capacityPlan` 하나). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadCapacityStrings(): Promise<void> {
  if (i18n.exists("capacityPlan.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
