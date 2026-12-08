// 노드 그룹 화면·대화상자의 문구(계획 94-8a): 첫 화면 묶음 밖(맨 위 키 `nodeGroups` 하나). GPU 화면의 "GPU 노드 그룹 만들기"도
// 이 대화상자를 쓰므로 GPU 화면도 함께 받는다. 시험은 `test/setup.ts`가 미리 더한다.
import i18n from "@/i18n";

export async function loadNodeGroupStrings(): Promise<void> {
  if (i18n.exists("nodeGroups.members", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, true, false);
  i18n.addResourceBundle("ko", "translation", ko.default, true, false);
}
