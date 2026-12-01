// 조건 빌더의 문구(계획 82-3): 첫 화면 묶음에 넣지 않고 규칙 대화상자가 빌더를 펼칠 때 두 언어를 함께 받아 더한다(지도
// `clusterMap/strings.ts`와 같은 방식). 키는 `rules.*` — 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadRuleStrings(): Promise<void> {
  if (i18n.exists("rules.blocks", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
