// USB 장치 구획(계획 187)의 문구: 구획을 처음 그릴 때 두 언어를 함께 더한다(맨 위 키 `usb` 하나 — `lb/tls/strings.ts`와 같은 규약).
import i18n from "@/i18n";

export async function loadUsbStrings(): Promise<void> {
  if (i18n.exists("usb.title", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}
