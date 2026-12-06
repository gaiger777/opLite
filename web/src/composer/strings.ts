// 작성기·빠른 카드·만들기 판의 공통 문구(만들기 개편 설계 §12): 첫 화면 묶음에 넣지 않고 처음 열 때 두 언어를 함께 더한다(맨 위 키
// `composer` 하나라 얕게 더한다 — `vmBuilder/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadComposerStrings(): Promise<void> {
  if (i18n.exists("composer.launcher.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
