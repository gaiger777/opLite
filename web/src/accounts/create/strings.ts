// 계정·접근 만들기 문구(만들기 개편 CX-5 — 사용자·토큰·그룹·역할·영역·폴더): 맨 위 키 `create`(흐름마다 `create.<종류>`)라 다른 흐름
// 묶음과 깊게 합친다. 첫 화면 묶음에 넣지 않고 빠른 카드·작성기를 처음 열 때 공통 작성기 문구와 함께 더한다. 시험은
// `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadAccessStrings(): Promise<void> {
  if (i18n.exists("create.user.title", { lng: "en" })) {
    return loadComposerStrings();
  }
  const [en, ko] = await Promise.all([
    import("./i18n/en.json"),
    import("./i18n/ko.json"),
    loadComposerStrings(),
  ]);
  i18n.addResourceBundle("en", "translation", en.default, true, false);
  i18n.addResourceBundle("ko", "translation", ko.default, true, false);
}
