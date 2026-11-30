// 이전·가져오기 보기(계획 80 §5)의 문구: 첫 화면 묶음에 넣지 않고 목록·마법사·원본 연결 경로를 열 때 두 언어를 함께 더한다
// (`vmware/strings.ts`와 같은 규약 — 맨 위 키 `migrations` 하나라 얕게 더한다). 원본 부품이 VMware 문구도 쓰므로 함께 받는다.
// 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";
import { loadVmwareStrings } from "@/vmware/strings";

export async function loadMigrateStrings(): Promise<void> {
  await loadVmwareStrings();
  if (i18n.exists("migrations.wizard.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
