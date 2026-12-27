// 변경 예행(계획 180)의 문구 — 미리 보기 단추를 그릴 때 받는다(맨 위 키 `rehearsal`).
import i18n from "@/i18n";

export async function loadRehearsalStrings(): Promise<void> {
  if (i18n.exists("rehearsal.button", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
