import { nowValue } from "@/charts/MetricChart";

// 계획 85 리뷰 1: "지금"은 끝 칸의 값이다 — 몇 시간 전의 마지막 값을 지금이라 하지 않는다
it("takes the current value only from the final buckets", () => {
  expect(nowValue([10, 20, 30])).toBe(30);
  // 마지막 칸이 아직 차는 중이면 그 앞 칸
  expect(nowValue([10, 20, null])).toBe(20);
  // 멈춘 VM: 끝 칸들이 비었으면 모른다("—")
  expect(nowValue([10, null, null])).toBeNull();
  expect(nowValue([10, 20, null, null, null])).toBeNull();
  expect(nowValue([7])).toBe(7);
  expect(nowValue([0, 0])).toBe(0);
  expect(nowValue([])).toBeNull();
});
