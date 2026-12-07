// 경보·알림 대상 만들기(만들기 개편 CX-7)의 문구: 첫 화면 묶음에 넣지 않고 작성기를 처음 열 때 두 언어를 함께 더한다(맨 위 키
// `alertCreate` 하나라 얕게 — `networks/create/strings.ts`와 같은 규약). 공통 작성기 문구(`composer.*`)와 조건 빌더 문구
// (`rules.*` — 템플릿·하드웨어 조건 이름)도 함께. 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";
import { loadRuleStrings } from "@/rules/strings";

type Bundles = [{ default: object }, { default: object }];

function add([en, ko]: Bundles) {
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

export async function loadAlertCreateStrings(): Promise<void> {
  await Promise.all([
    i18n.exists("alertCreate.rule.scope", { lng: "en" }) ||
      Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]).then(add),
    i18n.exists("composer.launcher.title", { lng: "en" }) ||
      Promise.all([import("@/composer/i18n/en.json"), import("@/composer/i18n/ko.json")]).then(add),
    loadRuleStrings(),
  ]);
}
