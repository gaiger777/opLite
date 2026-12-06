// 전체 클러스터 화면(계획 90-4)의 문구: 첫 화면 묶음에 넣지 않고 화면을 읽을 때 두 언어를 함께 더한다(사용량 `usage/strings.ts`와
// 같은 규약 — 맨 위 키 `fleet` 하나). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadFleetStrings(): Promise<void> {
  if (i18n.exists("fleet.self", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
