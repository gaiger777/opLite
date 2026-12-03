// 도우미 조각의 문: 첫 화면 묶음(`layout/assistantEntry.tsx`)과 경로 표(`App.tsx`)는 이 파일을 `import()`로만 부른다.
import { loadAssistantStrings } from "@/assistant/strings";

/** 서랍(문구를 더한 뒤) — `React.lazy`가 받는 꼴 */
export async function loadDrawer() {
  const [m] = await Promise.all([import("@/assistant/AssistantDrawer"), loadAssistantStrings()]);
  return { default: m.AssistantDrawer };
}

/** 설정 › AI 도우미 화면(문구를 더한 뒤) */
export async function loadSettingsPage() {
  const [m] = await Promise.all([import("@/assistant/AiSettingsPage"), loadAssistantStrings()]);
  return { Component: m.AiSettingsPage };
}
