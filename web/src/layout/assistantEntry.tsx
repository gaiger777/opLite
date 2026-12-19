// AI 도우미(계획 84)의 입구: 열림 상태와 "이것을 물어 달라"(질문·화면 맥락)를 드는 작은 저장소, 머리줄 단추, 상세 화면의
// "AI에게 묻기" 항목, 그리고 처음 열 때 도우미 조각(`@/assistant/*`)을 받는 자리. 첫 화면 묶음에는 이 파일만 든다 —
// 도우미 조각은 여기서 `import()`로만 닿는다(`assistant/bundle.test.ts`가 지킨다).
import { Sparkles } from "lucide-react";
import { lazy, Suspense, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";

/** 화면 맥락: "지금 보는 객체"(서버가 질문 앞머리에 한 줄로 넣는다) */
export type AssistantContext = components["schemas"]["AiContextRef"];

/** 도우미를 열며 건네는 것: 바로 물을 질문(팔레트)이나 화면 맥락(상세 화면) */
export interface AssistantAsk {
  question?: string;
  context?: AssistantContext;
  /** 질문을 입력 칸에 두지 않고 바로 보낸다(원인 찾기의 "요약·원인 추정" — 공개를 확인한 뒤에만) */
  send?: boolean;
}

interface Snapshot {
  open: boolean;
  /** 서랍이 아직 받아 가지 않은 요청 */
  ask: AssistantAsk | null;
}

let snapshot: Snapshot = { open: false, ask: null };
const listeners = new Set<() => void>();

function set(next: Snapshot) {
  snapshot = next;
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** 도우미 서랍을 연다. `ask`를 주면 새 대화를 그 질문·맥락으로 시작한다. */
export function openAssistant(ask?: AssistantAsk) {
  set({ open: true, ask: ask ?? snapshot.ask });
}

export function setAssistantOpen(open: boolean) {
  if (snapshot.open !== open) {
    set({ ...snapshot, open });
  }
}

/** ⌘J: 열려 있으면 닫고 닫혀 있으면 연다 */
export function toggleAssistant() {
  setAssistantOpen(!snapshot.open);
}

/** 서랍이 건네받은 요청을 가져간다(한 번) */
export function takeAssistantAsk(): AssistantAsk | null {
  const { ask } = snapshot;
  if (ask) {
    set({ ...snapshot, ask: null });
  }
  return ask;
}

/** 지금 상태(시험·이벤트 처리기) */
export function assistantState(): Snapshot {
  return snapshot;
}

export function useAssistantState(): Snapshot {
  return useSyncExternalStore(subscribe, () => snapshot);
}

/** 시험이 저장소를 비운다 */
export function resetAssistantEntry() {
  set({ open: false, ask: null });
}

/** 도우미를 쓸 수 있는 사용자인지(루트 `assistant.use` — 없으면 단추·항목이 없다) */
export function useAssistantAllowed(): boolean {
  return usePermissions().has("assistant.use");
}

/** 머리줄의 도우미 단추(중립 아이콘 단추 — "+" 옆). ⌘J와 같다. */
export function AssistantButton() {
  const { t } = useTranslation();
  if (!useAssistantAllowed()) {
    return null;
  }
  return (
    <Button
      variant="outline"
      size="icon"
      data-assistant-button
      aria-label={t("assistantEntry.open")}
      aria-keyshortcuts="Meta+J Control+J"
      title={t("assistantEntry.open")}
      onClick={() => openAssistant()}
    >
      <Sparkles />
    </Button>
  );
}

/** 상세 화면 ⋯ 메뉴의 "AI에게 묻기": 그 객체를 맥락으로 실어 도우미를 연다. 쓸 수 없는 사용자에게는 없다. */
export function AskAiMenuItem({ context }: { context: AssistantContext }) {
  const { t } = useTranslation();
  if (!useAssistantAllowed()) {
    return null;
  }
  return (
    <DropdownMenuItem onSelect={() => openAssistant({ context })}>
      <Sparkles />
      {t("assistantEntry.ask")}
    </DropdownMenuItem>
  );
}

/** 목록 줄의 "AI에게 묻기" 작은 단추(경보) */
export function AskAiButton({ context, label }: { context: AssistantContext; label: string }) {
  const { t } = useTranslation();
  if (!useAssistantAllowed()) {
    return null;
  }
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      aria-label={label}
      onClick={() => openAssistant({ context })}
    >
      <Sparkles />
      {t("assistantEntry.ask")}
    </Button>
  );
}

const Drawer = lazy(() => import("@/assistant/load").then((m) => m.loadDrawer()));

/** 셸에 하나: 처음 열 때 도우미 조각을 받아 서랍을 그린다(그 전에는 아무것도 받지 않는다). */
export function AssistantHost() {
  const allowed = useAssistantAllowed();
  const { open } = useAssistantState();
  const [wanted, setWanted] = useState(false);
  if (open && !wanted) {
    setWanted(true);
  }
  if (!allowed || !wanted) {
    return null;
  }
  return (
    <Suspense fallback={null}>
      <Drawer />
    </Suspense>
  );
}
