// VM 빌더의 문구(계획 71 설계 §12): 첫 화면 묶음에 넣지 않고 빌더 경로를 열 때 두 언어를 함께 더한다(계획 70
// `clusterMap/strings.ts`와 같은 규약 — 맨 위 키 `vmBuilder` 하나라 얕게 더한다). 빌더가 쓰는 공통 작성기 조각의 문구
// (`composer.*`)도 함께 더한다 — `composer/strings`를 부르지 않고 그 문구 파일을 바로 받는다(그 모듈을 나눠 쓰면 첫 화면의 늦은
// 조각 지도에 조각 하나가 는다). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

type Bundles = [{ default: object }, { default: object }];

function add([en, ko]: Bundles) {
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

export async function loadBuilderStrings(): Promise<void> {
  await Promise.all([
    i18n.exists("vmBuilder.reason.gone", { lng: "en" }) ||
      Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]).then(add),
    i18n.exists("composer.launcher.title", { lng: "en" }) ||
      Promise.all([import("@/composer/i18n/en.json"), import("@/composer/i18n/ko.json")]).then(add),
  ]);
}
