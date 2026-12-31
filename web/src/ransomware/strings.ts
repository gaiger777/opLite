// 랜섬웨어 대응 화면(계획 203)의 문구: 화면을 열 때 두 언어를 함께 더한다(맨 위 키 `ransomware` 하나 — `recoveryProofs/strings.ts`와
// 같은 규약). VM 상세의 알림 줄에 쓰는 문구만 첫 화면 묶음(`vms.ransomware`)에 있다. 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadRansomwareStrings(): Promise<void> {
  if (i18n.exists("ransomware.add", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
