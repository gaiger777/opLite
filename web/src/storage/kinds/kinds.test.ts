// 계획 116: 스토리지 종류 안내의 세 질문 → 추천
import { recommend } from "@/storage/kinds/kinds";

it.each([
  [{ nodes: "two", device: "nas", ha: true }, "nfs", "nas"],
  [{ nodes: "more", device: "san", ha: false }, "lvm-shared", "san"],
  [{ nodes: "one", device: "none", ha: true }, "lvm-thin", "single"],
  [{ nodes: "two", device: "none", ha: false }, "lvm-thin", "localOk"],
  [{ nodes: "more", device: "none", ha: true }, "rbd", "ceph"],
  [{ nodes: "two", device: "none", ha: true }, "nfs", "needDevice"],
] as const)("recommends for %o", (answers, kind, reason) => {
  expect(recommend(answers)).toMatchObject({ kind, reason });
});
