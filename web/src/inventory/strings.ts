// 통합 폴더 화면(계획 83)의 문구: 첫 화면 묶음에 넣지 않고 `/inventory`·권한 탭을 열 때 두 언어를 함께 더한다(DR `dr/strings.ts`와
// 같은 규약 — 맨 위 키 `inventory` 하나라 얕게 더한다). 기록 탭의 감사 문구도 함께. 시험은 `test/setup.ts`가 미리 더한다.
import { loadAuditStrings } from "@/audit/strings";
import i18n from "@/i18n";

export async function loadInventoryStrings(): Promise<void> {
  if (!i18n.exists("inventory.title", { lng: "en" })) {
    const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
    i18n.addResourceBundle("en", "translation", en.default, false, false);
    i18n.addResourceBundle("ko", "translation", ko.default, false, false);
  }
  await loadAuditStrings();
}
