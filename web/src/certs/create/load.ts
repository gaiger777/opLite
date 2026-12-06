// 인증서 만들기 조각의 문(만들기 개편 CX-8): 인증서 화면은 이 파일을 `import()`로만 부른다 — 작성기·빠른 카드와 흐름 문구
// (`certCreate.*` — `i18n/`, 맨 위 키 하나라 얕게 더한다)는 처음 열 때 받는다. 시험은 `test/setup.ts`가 미리 더한다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadCertCreateStrings(): Promise<void> {
  if (i18n.exists("certCreate.cert.sentence", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

const strings = () => Promise.all([loadComposerStrings(), loadCertCreateStrings()]);

export async function loadCertCreate() {
  const [m] = await Promise.all([import("./cert"), strings()]);
  return { default: m.CertCreate };
}

// 빠른 카드도 작성기 조각에서 받는다(따로 받으면 체크 상자의 Radix 조각이 첫 화면 조각에서 갈라져 첫 화면이 커진다)
export async function loadQuickAccount() {
  const [m] = await Promise.all([import("./cert"), strings()]);
  return { default: m.QuickAccount };
}

export async function loadQuickDns() {
  const [m] = await Promise.all([import("./cert"), strings()]);
  return { default: m.QuickDns };
}
