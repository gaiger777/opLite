// 키 공급자 화면(계획 103)의 문구: 첫 화면 묶음에 넣지 않고 화면을 열 때 두 언어를 함께 더한다(맨 위 키 `keyProviders` 하나 —
// `gpu/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadKeyProviderStrings(): Promise<void> {
  if (i18n.exists("keyProviders.list", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, true, false);
  i18n.addResourceBundle("ko", "translation", ko.default, true, false);
}
