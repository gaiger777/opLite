// 스토리지 균형(계획 192)의 문구: 첫 화면 묶음에 넣지 않고 풀 화면의 "균형" 보기를 처음 열 때 받는다(맨 위 키 `storageBalance`
// 하나). 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadBalanceView() {
  const [m, en, ko] = await Promise.all([
    import("./BalanceView"),
    import("./i18n/en.json"),
    import("./i18n/ko.json"),
  ]);
  if (!i18n.exists("storageBalance.mode", { lng: "en" })) {
    i18n.addResourceBundle("en", "translation", en.default, false, false);
    i18n.addResourceBundle("ko", "translation", ko.default, false, false);
  }
  return { default: m.BalanceView };
}
