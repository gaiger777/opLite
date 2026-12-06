// Ceph·SDN 세우기와 Ceph 빠른 카드(만들기 개편 CX-11)의 문구: 첫 화면 묶음에 넣지 않고 작성기·카드를 열 때 두 언어를 함께 더한다
// (맨 위 키 `setupCreate` 하나라 얕게). 공통 작성기 문구도 함께. 시험은 `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadSetupStrings(): Promise<void> {
  await Promise.all([
    loadComposerStrings(),
    i18n.exists("setupCreate.finish", { lng: "en" }) ||
      Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]).then(([en, ko]) => {
        i18n.addResourceBundle("en", "translation", en.default, false, false);
        i18n.addResourceBundle("ko", "translation", ko.default, false, false);
      }),
  ]);
}
