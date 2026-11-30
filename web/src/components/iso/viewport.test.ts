import { expect, it } from "vitest";

import { unitsPerPixel, wheelFactor, zoomAt } from "@/components/iso/viewport";

// 2026-11-30 사용자: 끌기가 손보다 느렸다 — meet로 맞춘 그림은 세로가 더 줄어든 쪽이면 세로 비로 셈해야 한다.
it("pans by the axis the picture is fitted to", () => {
  const view = { x: 0, y: 0, w: 1000, h: 1000 };
  // 상자 2000 × 500: 그림은 세로에 맞춰 500px 크기 → 1px = 2단위(가로 비 0.5가 아니다)
  expect(unitsPerPixel(view, 2000, 500)).toBe(2);
  expect(unitsPerPixel(view, 500, 2000)).toBe(2);
  expect(unitsPerPixel(view, 0, 500)).toBe(1);
});

it("zooms by the wheel in proportion to how far it turned", () => {
  expect(wheelFactor(-100)).toBeCloseTo(1.35);
  expect(wheelFactor(100)).toBeCloseTo(1 / 1.35);
  // 트랙패드의 잘게 나뉜 deltaY는 조금씩
  expect(wheelFactor(-10)).toBeGreaterThan(1);
  expect(wheelFactor(-10)).toBeLessThan(1.05);
  // 한 번에 두 눈금까지만
  expect(wheelFactor(-1000)).toBeCloseTo(1.35 ** 2);
  // 줄 단위(Firefox deltaMode 1)
  expect(wheelFactor(-3, 1)).toBeCloseTo(1.35 ** 0.99);
});

it("lets the map zoom in far enough to read names on a big cluster", () => {
  const fit = { x: 0, y: 0, w: 10000, h: 5000 };
  let view = fit;
  for (let i = 0; i < 20; i++) {
    view = zoomAt(view, 1.5, 5000, 2500, fit);
  }
  expect(fit.w / view.w).toBeCloseTo(24);
});
