// DR 계획 작성기 조각의 문(만들기 개편 CX-11): 새 계획 화면은 이 파일을 `import()`로만 부른다 — 작성기 조각과 공통 문구(`composer.*`)는
// 처음 열 때 받는다(DR 문구 `dr.*`는 DR 경로가 이미 더했다). 원격 빠른 카드의 문구(`connCreate.*`)도 함께.
import { loadComposerStrings } from "@/composer/strings";
import { loadConnCreateStrings } from "@/remotes/create/load";

export async function loadPlanCreate() {
  const [m] = await Promise.all([
    import("./PlanCreate"),
    loadComposerStrings(),
    loadConnCreateStrings(),
  ]);
  return { default: m.PlanCreate };
}
