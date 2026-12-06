// 흐름 관측·제안 빠른 카드의 문(만들기 개편 CX-7): 흐름 화면은 이 파일을 `import()`로만 부른다 — 빠른 카드 조각과 공통 작성기
// 문구(`composer.*`)는 처음 펼칠 때 받는다. 카드 문구(`flows.watch`·`flows.create`·`flows.quick`)는 이미 늦게 받는 흐름 묶음에 있다.
import { loadComposerStrings } from "@/composer/strings";
import { loadFlowStrings } from "@/flows/strings";

const strings = () => Promise.all([loadComposerStrings(), loadFlowStrings()]);

export async function loadWatchCard() {
  const [m] = await Promise.all([import("./WatchCard"), strings()]);
  return { default: m.WatchCard };
}

export async function loadSuggestionCard() {
  const [m] = await Promise.all([import("./SuggestionCard"), strings()]);
  return { default: m.SuggestionCard };
}
