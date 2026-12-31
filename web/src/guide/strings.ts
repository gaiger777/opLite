// "이 화면" 안내(계획 116)의 문구: 첫 화면 묶음에 넣지 않고 도움말 패널이나 도움말을 처음 열 때 두 언어를 함께 더한다(맨 위 키 `pageGuide`
// 하나 — `energy/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

const loaded = () => i18n.exists("pageGuide.first", { lng: "en" });

export async function loadPageGuideStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
