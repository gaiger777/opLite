import i18n from "@/i18n";
import type { ScheduleRow } from "@/snapshots/schedule";
import { nextRun, rowOf, scheduleErrors, specOf, whenText } from "@/snapshots/schedule";

const SEOUL = 9 * 60;
const base: ScheduleRow = { every: "daily", keep: "7", memory: false };

it("keeps the time in UTC and shows it in the browser's zone", () => {
  // 서울 월·목 02:00 = UTC 일·수 17:00
  const spec = specOf({ ...base, every: "weekly", at: "02:00", days: ["mon", "thu"] }, SEOUL);
  expect(spec).toEqual({
    every: "weekly",
    keep: 7,
    memory: false,
    time: { at: "17:00", days: ["wed", "sun"] },
  });
  expect(rowOf(spec, SEOUL)).toEqual({
    every: "weekly",
    keep: "7",
    memory: false,
    at: "02:00",
    days: ["mon", "thu"],
  });
});

it("sends no time when it is empty, hourly or off", () => {
  expect(specOf({ ...base, at: "" }, SEOUL)).toEqual({ every: "daily", keep: 7, memory: false });
  // 매일이면 남아 있던 요일은 보내지 않는다
  expect(specOf({ ...base, at: "02:00", days: ["mon"] }, 0)?.time).toEqual({
    at: "02:00",
    days: [],
  });
  expect(specOf({ ...base, every: "hourly", at: "02:00" }, 0)).not.toHaveProperty("time");
  expect(specOf({ ...base, every: "off" }, 0)).toBeNull();
  expect(rowOf(null, 0).every).toBe("off");
});

it("checks the count and asks for a weekday only with a weekly time", () => {
  expect(scheduleErrors({ ...base, keep: "0" })).toEqual({ keep: "vmForm.errors.keep" });
  expect(scheduleErrors({ ...base, keep: "101" })).toEqual({ keep: "vmForm.errors.keep" });
  expect(scheduleErrors({ ...base, every: "off", keep: "0" })).toEqual({});
  expect(scheduleErrors({ ...base, every: "weekly", at: "02:00", days: [] })).toEqual({
    days: "vmForm.errors.scheduleDays",
  });
  expect(scheduleErrors({ ...base, every: "weekly", at: "", days: [] })).toEqual({});
});

it("tells the next run", () => {
  const at = (iso: string) => Date.parse(iso) / 1000;
  const now = at("2027-01-02T05:00:00Z"); // 토요일
  const daily = { every: "daily", keep: 7, memory: false } as const;
  expect(nextRun({ ...daily, time: { at: "17:00", days: [] } }, null, now)).toBe(
    at("2027-01-02T17:00:00Z"),
  );
  expect(nextRun({ ...daily, time: { at: "05:00", days: [] } }, null, now)).toBe(
    at("2027-01-03T05:00:00Z"),
  );
  expect(
    nextRun({ ...daily, every: "weekly", time: { at: "17:00", days: ["wed"] } }, null, now),
  ).toBe(at("2027-01-06T17:00:00Z"));
  // 시각이 없으면 마지막 예약 스냅샷에서 주기를 센다. 지났거나 없으면 곧이다.
  expect(nextRun(daily, now - 3600, now)).toBe(now + 23 * 3600);
  expect(nextRun(daily, now - 90_000, now)).toBeNull();
  expect(nextRun(daily, null, now)).toBeNull();
});

it("writes the days and the time in the time zone of the browser", () => {
  const time = { at: "18:00", days: ["sat" as const, "tue" as const] };
  expect(whenText(i18n.t, { every: "weekly", keep: 4, memory: false, time }, SEOUL)).toBe(
    "Weekly Wed·Sun 03:00",
  );
  expect(whenText(i18n.t, { every: "daily", keep: 7, memory: false }, SEOUL)).toBe("Daily");
});
