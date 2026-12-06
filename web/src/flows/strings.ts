// 흐름 관측 → 보안 그룹 제안(계획 89)의 문구: 첫 화면 묶음에 넣지 않고 화면을 읽을 때 두 언어를 함께 더한다(쿠버네티스
// `kubernetes/strings.ts`와 같은 규약 — 맨 위 키 `flows` 하나). 89-1은 보안 그룹 화면의 원격 그룹·기록만 문구(`flows.sg.*`),
// 89-8은 방화벽 탭·흐름·제안 화면·VM 모니터 "흐름" 보기·경보 `flow_denied` 문구. 시험은 `test/setup.ts`가 미리 더한다.
import { useEffect, useState } from "react";

import i18n from "@/i18n";

const loaded = () => i18n.exists("flows.sg.mode", { lng: "en" });

export async function loadFlowStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

/**
 * 경로 밖에서 이 문구를 쓰는 조각(VM 모니터 "흐름" 보기·경보 규칙 폼)이 부른다: 문구가 있으면 참, 없으면 받기 시작하고 받은 뒤
 * 다시 그린다. `enabled`가 거짓이면 받지 않는다(그 기능이 없는 클러스터).
 */
export function useFlowStrings(enabled = true): boolean {
  const [ready, setReady] = useState(loaded);
  useEffect(() => {
    if (ready || !enabled) {
      return;
    }
    let live = true;
    void loadFlowStrings().then(() => live && setReady(true));
    return () => {
      live = false;
    };
  }, [ready, enabled]);
  return ready;
}
