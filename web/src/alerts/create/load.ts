// 경보·알림 대상 만들기 조각의 문(만들기 개편 설계 §12): 목록 화면은 이 파일을 `import()`로만 부르고(`React.lazy`), 흐름 조각과
// 문구를 함께 받는다 — 작성기 조각(`composer/`)이 화면 조각에 정적으로 끌려 들어가지 않게.
import { loadAlertCreateStrings } from "@/alerts/create/strings";

export async function ruleComposer() {
  const [m] = await Promise.all([import("@/alerts/create/rule"), loadAlertCreateStrings()]);
  return { default: m.RuleComposer };
}

export async function targetComposer() {
  const [m] = await Promise.all([import("@/alerts/create/target"), loadAlertCreateStrings()]);
  return { default: m.TargetComposer };
}
