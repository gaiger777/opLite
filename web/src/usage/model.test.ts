import { segment, vmDetail } from "@/test/usage";
import { changes, defaultStep, diskLanes, pendings, stairs, stepFits } from "@/usage/model";

const DAY = 86_400_000;
const d0 = new Date(2026, 10, 1).getTime();

it("turns segments into stairs: 1 vCPU, then 2 from day 3, off from day 5", () => {
  const { segments } = vmDetail();
  expect(stairs(segments, (s) => s.vcpus)).toEqual([
    { from: d0, until: d0 + 2 * DAY, value: 1, off: false },
    { from: d0 + 2 * DAY, until: d0 + 4 * DAY, value: 2, off: false },
    { from: d0 + 4 * DAY, until: d0 + 7 * DAY, value: 2, off: true },
  ]);
  // 메모리는 바뀌지 않았으니 켜진 동안 한 칸 + 꺼진 동안 한 칸
  expect(stairs(segments, (s) => s.memory_mib).map((s) => [s.value, s.off])).toEqual([
    [2048, false],
    [2048, true],
  ]);
});

it("joins neighbours with the same value and skips deleted spans", () => {
  const segs = [
    segment(0, 10, { vcpus: 2 }),
    segment(10, 20, { vcpus: 2, name: "renamed" }),
    segment(20, 30, { vcpus: 2, power: "deleted" }),
  ];
  expect(stairs(segs, (s) => s.vcpus)).toEqual([{ from: 0, until: 20, value: 2, off: false }]);
});

it("marks where a value changed with who made the change", () => {
  const { segments } = vmDetail();
  const found = changes(segments, "vcpus");
  expect(found).toHaveLength(1);
  expect(found[0]).toMatchObject({ at: d0 + 2 * DAY, from: 1, to: 2 });
  expect(found[0]!.segment.changed_by).toMatchObject({ actor: "kim", source: "web" });
  // 전원만 바뀐 곳은 vCPU의 바뀜이 아니다
  expect(changes(segments, "memory")).toEqual([]);
});

it("finds values pending for the next restart", () => {
  expect(pendings(vmDetail().segments, "memory")).toEqual([
    { from: d0 + 4 * DAY, until: d0 + 7 * DAY, field: "memory", value: 4096 },
  ]);
  expect(pendings(vmDetail().segments, "vcpus")).toEqual([]);
});

it("draws one disk lane per volume", () => {
  const lanes = diskLanes(vmDetail().disks);
  expect(lanes.map((l) => [l.name, l.stairs.length])).toEqual([["web-01-root", 1]]);
});

it("picks the bar step for the period: hours for a day, days for a month, months for a year", () => {
  expect(defaultStep({ id: "1h" })).toBe("hour");
  expect(defaultStep({ id: "1d" })).toBe("hour");
  expect(defaultStep({ id: "1w" })).toBe("day");
  expect(defaultStep({ id: "1mo" })).toBe("day");
  expect(defaultStep({ id: "this_month" })).toBe("day");
  expect(defaultStep({ id: "1y" })).toBe("month");
  expect(defaultStep({ id: "prev_year" })).toBe("month");
  expect(defaultStep({ id: "custom", from: 0, until: 2 * DAY })).toBe("hour");
  expect(defaultStep({ id: "custom", from: 0, until: 90 * DAY })).toBe("month");
  // 1년을 시간별로 자르면 점이 1000을 넘는다(서버 400)
  expect(stepFits("hour", 0, 365 * DAY)).toBe(false);
  expect(stepFits("day", 0, 365 * DAY)).toBe(true);
});
