import { expect, it } from "vitest";

import { timeText } from "@/charts/MetricChart";

it("shows seconds for the hour range, whose samples are closer than a minute", () => {
  const at = new Date(2026, 11, 28, 9, 43, 15).getTime();
  expect(timeText(at, "hour", "en-GB")).toBe("09:43:15");
  expect(timeText(at, "day", "en-GB")).toBe("09:43");
});
