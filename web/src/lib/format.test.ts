import {
  formatBytes,
  formatCapacity,
  formatDate,
  formatMib,
  formatRelative,
  formatStamp,
  formatTime,
  formatZoned,
  uuidTime,
  zoneName,
} from "@/lib/format";

it("reads the time from a UUIDv7", () => {
  expect(uuidTime("019a0f3c-8a10-7000-8000-000000000000").toISOString()).toBe(
    "2025-10-23T04:03:37.104Z",
  );
});

it("formats memory sizes", () => {
  expect(formatMib(512)).toBe("512 MiB");
  expect(formatMib(4096)).toBe("4 GiB");
  expect(formatMib(1536)).toBe("1536 MiB");
});

it("formats capacities to one decimal", () => {
  expect(formatCapacity(512)).toBe("512 MiB");
  expect(formatCapacity(1024)).toBe("1 GiB");
  expect(formatCapacity(1536)).toBe("1.5 GiB");
  expect(formatCapacity(15890)).toBe("15.5 GiB");
});

it("shows the full year", () => {
  const time = new Date("2025-10-23T04:03:37.104Z");
  expect(formatTime(time, "en")).toContain("2025");
  expect(formatTime(time, "ko")).toContain("2025");
  expect(formatDate(time, "en")).toContain("2025");
  expect(formatDate(time, "en")).not.toContain(":");
});

it("shows dates in UTC like the server and oplctl", () => {
  // 어느 시간대의 브라우저에서도 같은 날이다(둘 중 하나는 로컬 시간대에서 다른 날이 된다).
  expect(formatDate(new Date("2026-01-01T00:30:00Z"), "en")).toBe("Jan 1, 2026");
  expect(formatDate(new Date("2025-12-31T23:30:00Z"), "en")).toBe("Dec 31, 2025");
});

it("formats byte counts", () => {
  expect(formatBytes(0)).toBe("0 B");
  expect(formatBytes(512 * 1024 ** 2)).toBe("512 MiB");
  expect(formatBytes(1.5 * 1024 ** 3)).toBe("1.5 GiB");
  expect(formatBytes(64 * 1024 ** 4)).toBe("64 TiB");
});

it("moves to the next unit when rounding reaches 1024", () => {
  expect(formatBytes(1048570)).toBe("1 MiB");
  expect(formatBytes(1024 ** 3 - 1)).toBe("1 GiB");
  expect(formatBytes(1023)).toBe("1023 B");
});

it("puts the browser time zone name after a zoned time", () => {
  const date = new Date("2026-12-30T14:59:00Z");
  const zone = zoneName(date, "en");
  expect(zone).not.toBe("");
  expect(formatZoned(date, "en").endsWith(` ${zone}`)).toBe(true);
});

it("formats list times relative to now, in the screen language", () => {
  const now = Date.UTC(2026, 11, 2, 12, 0, 0);
  const ago = (secs: number) => new Date(now - secs * 1000);
  expect(formatRelative(ago(12), now, "en")).toBe("12 sec. ago");
  expect(formatRelative(ago(3 * 60 + 5), now, "en")).toBe("3 min. ago");
  expect(formatRelative(ago(2 * 3600), now, "en")).toBe("2 hr. ago");
  expect(formatRelative(ago(3 * 86400), now, "en")).toBe("3 days ago");
  expect(formatRelative(ago(29 * 86400), now, "en")).toBe("29 days ago");
  // 한 달·한 해를 넘으면 달·해로("400일 전"이 아니다)
  expect(formatRelative(ago(45 * 86400), now, "en")).toBe("1 mo. ago");
  expect(formatRelative(ago(200 * 86400), now, "ko")).toBe("6개월 전");
  expect(formatRelative(ago(800 * 86400), now, "en")).toBe("2 yr. ago");
  expect(formatRelative(ago(3 * 60), now, "ko")).toBe("3분 전");
  // 시계가 어긋나 앞날로 보여도 "0초 전"
  expect(formatRelative(ago(-30), now, "en")).toBe("0 sec. ago");
});

it("builds the relative-time formatter once per language", () => {
  const spy = vi.spyOn(Intl, "RelativeTimeFormat");
  const now = Date.now();
  for (let i = 0; i < 50; i += 1) {
    formatRelative(new Date(now - i * 1000), now, "fr");
  }
  expect(spy).toHaveBeenCalledTimes(1);
  spy.mockRestore();
});

it("writes an exact compact timestamp, with the year only when it is not this year", () => {
  const now = new Date(2026, 11, 3, 9, 0, 0);
  // 브라우저 시간대의 값 그대로, 24시간, 자릿수는 늘 같다
  expect(formatStamp(new Date(2026, 11, 2, 20, 41, 7), now)).toBe("12-02 20:41:07");
  expect(formatStamp(new Date(2026, 0, 5, 3, 4, 5), now)).toBe("01-05 03:04:05");
  expect(formatStamp(new Date(2025, 11, 31, 23, 59, 59), now)).toBe("2025-12-31 23:59:59");
  // 상대 낱말은 쓰지 않는다 — 방금 것도 시각으로
  expect(formatStamp(new Date(2026, 11, 3, 8, 59, 58), now)).toBe("12-03 08:59:58");
  expect(formatStamp(new Date(Number.NaN), now)).toBe("—");
  // 시간이 흘러도 같은 글이다(상대 시각처럼 바뀌지 않는다)
  const at = new Date(2026, 11, 2, 20, 41, 7);
  expect(formatStamp(at, new Date(2026, 11, 30))).toBe("12-02 20:41:07");
  expect(formatStamp(at, new Date(2027, 0, 1))).toBe("2026-12-02 20:41:07");
  expect(formatStamp(at, now)).not.toMatch(/ago|전|방금|just/);
});
