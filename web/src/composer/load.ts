// 작성기 조각의 문: 첫 화면 묶음(`layout/HeaderTools.tsx`)은 이 파일을 `import()`로만 부른다(`composer/bundle.test.ts`가 지킨다).
import { loadComposerStrings } from "@/composer/strings";

/** 만들기 판(문구를 더한 뒤) — `React.lazy`가 받는 꼴 */
export async function loadLauncher() {
  const [m] = await Promise.all([import("@/composer/Launcher"), loadComposerStrings()]);
  return { default: m.Launcher };
}
