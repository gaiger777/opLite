// 상태의 까닭과 할 일(`stateHints.*`): 첫 화면 묶음에 넣지 않고, 설명이 있는 상태 칩을 처음 그릴 때 두 언어를 함께 더한다
// (`diagnose/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadStateHintStrings(): Promise<void> {
  if (i18n.exists("stateHints.node.offline", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
