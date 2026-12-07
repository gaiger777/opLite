// SAN(계획 91 — CHAP·추가 포털·노드 iSCSI·공유 VG·qcow2 공유 LVM·스냅샷 예약)의 문구: 첫 화면 묶음에 넣지 않고 풀·볼륨·스냅샷·백업
// 화면이 처음 쓸 때 두 언어를 함께 더한다(`usage/strings.ts`와 같은 규약 — 맨 위 키 `san` 하나). 시험은 `test/setup.ts`가 미리 더한다.
import { useEffect, useState } from "react";

import i18n from "@/i18n";

const loaded = () => i18n.exists("san.chap.title", { lng: "en" });

export async function loadSanStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

/** SAN 문구가 들었는지 — 아니면 받기 시작하고 다 받으면 다시 그린다. 그 전에는 SAN 칸을 그리지 않는다. */
export function useSanStrings(): boolean {
  const [ready, setReady] = useState(loaded);
  useEffect(() => {
    if (!ready) void loadSanStrings().then(() => setReady(true));
  }, [ready]);
  return ready;
}
