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

it("does not call the last bucket current when the series itself ends in the past", () => {
  const step = 60_000;
  const start = 1_800_000_000_000;
  const at = (now: number) => ({ start, step, now });
  // 칸 셋(0·1·2분). 3분째에 보면 지금이다
  expect(nowValue([1, 2, 3], at(start + 3 * step))).toBe(3);
  // 마지막 칸이 비면 그 앞 칸(1분) — 4분째까지는 지금이다
  expect(nowValue([1, 2, null], at(start + 4 * step))).toBe(2);
  // 서버가 지금까지 채워 주지 않은 열: 한 시간 뒤에 보면 "—"
  expect(nowValue([1, 2, 3], at(start + 60 * step))).toBeNull();
});
