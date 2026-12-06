// 연결 만들기 조각의 문(만들기 개편 CX-8 — 원격 클러스터·VMware 연결): 목록 화면은 이 파일을 `import()`로만 부른다 — 빠른 카드와 흐름
// 문구(`connCreate.*` — `i18n/`, 맨 위 키 하나라 얕게 더한다)는 처음 펼칠 때 받는다. 시험은 `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadConnCreateStrings(): Promise<void> {
  if (i18n.exists("connCreate.remote.urlHint", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

const strings = () => Promise.all([loadComposerStrings(), loadConnCreateStrings()]);

export async function loadQuickRemote() {
  const [m] = await Promise.all([import("./remote"), strings()]);
  return { default: m.QuickRemote };
}

export async function loadQuickVmwareSource() {
  const [m] = await Promise.all([import("./vmwareSource"), strings()]);
  return { default: m.QuickVmwareSource };
}
