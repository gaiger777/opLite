// 네트워크 만들기 흐름(CX-4)의 문구: 첫 화면 묶음에 넣지 않고 작성기·빠른 카드를 열 때 두 언어를 함께 더한다(맨 위 키 `netCreate`
// 하나라 얕게 더한다 — `vmBuilder/strings.ts`와 같은 규약). 공통 작성기 문구(`composer.*`)도 그 문구 파일을 바로 받아 함께 더한다.
// 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

type Bundles = [{ default: object }, { default: object }];

function add([en, ko]: Bundles) {
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

export async function loadNetCreateStrings(): Promise<void> {
  await Promise.all([
    i18n.exists("netCreate.sdnSetUp", { lng: "en" }) ||
      Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]).then(add),
    i18n.exists("composer.launcher.title", { lng: "en" }) ||
      Promise.all([import("@/composer/i18n/en.json"), import("@/composer/i18n/ko.json")]).then(add),
  ]);
}
