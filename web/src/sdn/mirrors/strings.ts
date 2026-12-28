// 포트 미러링 화면(계획 183)의 문구: 화면을 열 때 두 언어를 함께 더한다(맨 위 키 `mirrors` 하나 — `lb/tls/strings.ts`와 같은 규약).
import i18n from "@/i18n";

export async function loadMirrorStrings(): Promise<void> {
  if (i18n.exists("mirrors.intro", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
