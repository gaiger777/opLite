// 승인형 AI 운영 화면(계획 204)의 문구: 화면을 열 때 두 언어를 함께 더한다(맨 위 키 `remediation` 하나 — `ransomware/strings.ts`와
// 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadRemediationStrings(): Promise<void> {
  if (i18n.exists("remediation.add", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
