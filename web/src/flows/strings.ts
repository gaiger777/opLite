// 흐름 관측 → 보안 그룹 제안(계획 89)의 문구: 첫 화면 묶음에 넣지 않고 화면을 읽을 때 두 언어를 함께 더한다(쿠버네티스
// `kubernetes/strings.ts`와 같은 규약 — 맨 위 키 `flows` 하나). 89-1은 보안 그룹 화면의 원격 그룹·기록만 문구(`flows.sg.*`).
// 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadFlowStrings(): Promise<void> {
  if (i18n.exists("flows.sg.mode", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
