// 스토리지 종류 안내(계획 116)의 문구: 첫 화면 묶음에 넣지 않고 종류 그림·비교 표·세 질문을 그릴 때 두 언어를 함께 더한다(맨 위
// 키 `poolKinds` 하나 — `energy/strings.ts`와 같은 규약). 시험은 `test/setup.ts`가 미리 더한다.
import { useEffect, useState } from "react";

import i18n from "@/i18n";

const loaded = () => i18n.exists("poolKinds.title", { lng: "en" });

export async function loadPoolKindStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

/** 문구가 있으면 참, 없으면 받기 시작하고 받은 뒤 다시 그린다 */
export function usePoolKindStrings(): boolean {
  const [ready, setReady] = useState(loaded);
  useEffect(() => {
    if (ready) {
      return;
    }
    let live = true;
    void loadPoolKindStrings().then(() => live && setReady(true));
    return () => {
      live = false;
    };
  }, [ready]);
  return ready;
}
