// 대시보드 편집 모드의 문구: 첫 화면 묶음에 넣지 않고 편집 모드에 들어갈 때 두 언어를 함께 더한다(`physical/strings.ts`와 같은
// 방식). 키는 `homeEdit.*` — 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadEditStrings(): Promise<void> {
  if (i18n.exists("homeEdit.add", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
