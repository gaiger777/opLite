// 노드 로그 탭의 문구(계획 138-1): 첫 화면 묶음에 넣지 않고 탭을 열 때 두 언어를 함께 더한다(맨 위 키 `nodeLogsUi` 하나 —
// `hardware/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadNodeLogsStrings(): Promise<void> {
  if (i18n.exists("nodeLogsUi.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
