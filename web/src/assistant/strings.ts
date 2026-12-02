// AI 도우미(계획 84)의 문구: 첫 화면 묶음에 넣지 않고 도우미 조각과 함께 두 언어를 더한다(맨 위 키 `assistant` 하나라 얕게
// 더한다 — `settings/strings.ts`와 같은 규약). 계획 카드가 선언 계획 표·설정 기록 문구를 쓰므로 그것도 함께 받는다.
// 시험은 `test/setup.ts`가 미리 더한다.
import { loadDeclarativeStrings } from "@/declarative/strings";
import i18n from "@/i18n";

export async function loadAssistantStrings(): Promise<void> {
  const own = async () => {
    if (i18n.exists("assistant.title", { lng: "en" })) {
      return;
    }
    const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
    i18n.addResourceBundle("en", "translation", en.default, false, false);
    i18n.addResourceBundle("ko", "translation", ko.default, false, false);
  };
  await Promise.all([own(), loadDeclarativeStrings()]);
}
