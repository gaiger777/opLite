// GPU를 쓰는 길(계획 94-8b — VM 만들기 GPU 칸·대시보드 카드·비우기 대화상자 GPU 정책)의 문구: 첫 화면 묶음에 넣지 않고 그
// 조각을 그릴 때 두 언어를 함께 더한다(에너지 `energy/strings.ts`와 같은 규약 — 맨 위 키 `gpuUse` 하나). 시험은
// `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

const loaded = () => i18n.exists("gpuUse.slot", { lng: "en" });

export async function loadGpuUseStrings(): Promise<void> {
  if (loaded()) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
