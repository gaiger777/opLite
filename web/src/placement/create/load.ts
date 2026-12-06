// 배치 규칙 만들기 조각의 문(만들기 개편 CX-7): 목록 화면은 이 파일을 `import()`로만 부른다 — 작성기 조각과 흐름 문구
// (`placementCreate.*` — `i18n/`)는 처음 열 때 받는다. 시험은 `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadPlacementCreateStrings(): Promise<void> {
  if (i18n.exists("placementCreate.sentenceVm", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

export async function loadPlacementCreate() {
  const [m] = await Promise.all([
    import("./PlacementCreate"),
    loadComposerStrings(),
    loadPlacementCreateStrings(),
  ]);
  return { default: m.PlacementCreate };
}
