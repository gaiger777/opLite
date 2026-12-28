// 부하 분산 모니터링(계획 178)의 문구: 서랍을 열 때 두 언어를 함께 더한다(맨 위 키 `lbMonitor` 하나 —
// `networks/create/strings.ts`와 같은 규약).
import i18n from "@/i18n";

export async function loadMonitorStrings(): Promise<void> {
  if (i18n.exists("lbMonitor.note", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
