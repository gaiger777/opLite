// VM 내보내기 빠른 카드의 문(만들기 개편 CX-9): 내보내기 보기는 이 파일을 `import()`로만 부른다 — 카드와 공통 작성기 문구는 처음
// 열 때 받는다(내보내기 문구 `vmExports.*`는 보기의 묶음).
import { loadComposerStrings } from "@/composer/strings";
import { loadExportStrings } from "@/exports/strings";

export async function loadExportCard() {
  const [m] = await Promise.all([
    import("./ExportCard"),
    loadComposerStrings(),
    loadExportStrings(),
  ]);
  return { default: m.ExportCard };
}
