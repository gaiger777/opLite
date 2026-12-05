// 쿠버네티스 보기(계획 88-10)의 문구: 첫 화면 묶음에 넣지 않고 화면을 읽을 때 두 언어를 함께 더한다(사용량 `usage/strings.ts`와
// 같은 규약 — 맨 위 키 `kubernetes` 하나). 칩·지우기 경고·메뉴 이름은 첫 화면 문구(`k8s.*`·`nav.item.kubernetes`)다. 시험은
// `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadKubernetesStrings(): Promise<void> {
  if (i18n.exists("kubernetes.intro", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
