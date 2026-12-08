// GPU 화면·노드/VM GPU 탭의 문구(계획 94-8a): 첫 화면 묶음에 넣지 않고 화면·탭을 열 때 두 언어를 함께 더한다(맨 위 키 `gpu`
// 하나 — `hardware/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadGpuStrings(): Promise<void> {
  if (i18n.exists("gpu.pools", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, true, false);
  i18n.addResourceBundle("ko", "translation", ko.default, true, false);
}
