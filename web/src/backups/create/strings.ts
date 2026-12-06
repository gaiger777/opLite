// 보호 만들기 흐름(만들기 개편 CX-6 — 백업 일정·지금 백업·스냅샷·HA 그룹·HA 검사)의 문구: 첫 화면 묶음에 넣지 않고 작성기·빠른
// 카드를 열 때 두 언어를 함께 더한다(맨 위 키 `protectCreate` 하나라 얕게). 공통 작성기 문구와 백업 풀 빠른 카드의 문구(스토리지
// 만들기 묶음)도 함께. 시험은 `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";
import { loadStorageCreateStrings } from "@/storage/create/load";

export async function loadProtectStrings(): Promise<void> {
  await Promise.all([
    loadComposerStrings(),
    loadStorageCreateStrings(),
    i18n.exists("protectCreate.job.sentence", { lng: "en" }) ||
      Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]).then(([en, ko]) => {
        i18n.addResourceBundle("en", "translation", en.default, false, false);
        i18n.addResourceBundle("ko", "translation", ko.default, false, false);
      }),
  ]);
}
