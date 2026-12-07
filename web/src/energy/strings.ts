// 에너지(계획 93-7)의 문구: 첫 화면 묶음에 넣지 않고 에너지 조각(대시보드 카드·노드 전력·대기 띠·설정 › 에너지·DPM 탭·대화상자)을
// 그릴 때 두 언어를 함께 더한다(흐름 `flows/strings.ts`와 같은 규약 — 맨 위 키 `energy` 하나). 시험은 `test/setup.ts`가 미리 더한다.
import { useEffect, useState } from "react";

import i18n from "@/i18n";

const loaded = () => i18n.exists("energy.unit.w", { lng: "en" });

export async function loadEnergyStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

/**
 * 늦은 조각 밖에서 이 문구를 쓰는 곳(노드 목록·머리의 단계 칩, VM 개요의 추정 W)이 부른다: 문구가 있으면 참, 없으면 받기
 * 시작하고 받은 뒤 다시 그린다. `enabled`가 거짓이면 받지 않는다(기능을 쓰지 않는 클러스터 — 요청이 늘지 않게).
 */
export function useEnergyStrings(enabled = true): boolean {
  const [ready, setReady] = useState(loaded);
  useEffect(() => {
    if (ready || !enabled) {
      return;
    }
    let live = true;
    void loadEnergyStrings().then(() => live && setReady(true));
    return () => {
      live = false;
    };
  }, [ready, enabled]);
  return ready;
}
