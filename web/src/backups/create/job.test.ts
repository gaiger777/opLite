import {
  initialJob,
  jobFrom,
  jobProblems,
  type JobWorld,
  paintDay,
  pressCell,
  withAutoName,
} from "@/backups/create/job";
import { specOf } from "@/backups/jobs";
import { backupJob, NODE, pool, poolState } from "@/test/fixtures";

function world(extra: Partial<JobWorld> = {}): JobWorld {
  return {
    jobs: [],
    pools: [pool("bk", { backups: true })],
    nodes: [NODE],
    stores: [],
    allStores: [],
    vms: [],
    job: null,
    offset: 0,
    ...extra,
  };
}

it("starts with the roomiest backup pool, a quiet night time and the recommended retention", () => {
  const w = world({
    pools: [pool("local"), pool("small", { backups: true }), pool("big", { backups: true })],
    nodes: [
      {
        ...NODE,
        status: {
          ...NODE.status,
          pools: {
            small: poolState("small", { available_bytes: 10 }),
            big: poolState("big", { available_bytes: 1000 }),
          },
        },
      },
    ],
    jobs: [backupJob("a", 1, { spec: { schedule: { at: "01:00", days: [] } } })],
  });
  const v = initialJob(w);
  expect(v).toMatchObject({ pool: "big", at: "01:30", atWhy: "quietNight", name: "daily-all" });
  expect(specOf(v)).toEqual({
    vms: { all: true },
    pool: "big",
    schedule: { at: "01:30", days: [] },
    keep: { last: 0, daily: 7, weekly: 4, monthly: 0 },
    enabled: true,
  });
});

it("follows what it backs up in the name until a person changes the name", () => {
  const v = initialJob(world({ jobs: [backupJob("daily-web", 1)] }));
  expect(withAutoName({ ...v, target: "names", names: "web, db" }, world()).name).toBe("daily-web");
  expect(
    withAutoName(
      { ...v, target: "names", names: "web" },
      world({ jobs: [backupJob("daily-web", 1)] }),
    ).name,
  ).toBe("daily-web-2");
  expect(withAutoName({ ...v, target: "labels", labels: "tier=prod" }, world()).name).toBe(
    "daily-prod",
  );
  expect(withAutoName({ ...v, nameAuto: false, name: "mine", target: "names" }, world()).name).toBe(
    "mine",
  );
});

it("copies a job for a similar one with a free name and turned on", () => {
  const job = backupJob("nightly", 1, {
    spec: { enabled: false, keep: { last: 2, daily: 0, weekly: 4, monthly: 0 } },
  });
  const v = jobFrom(job, world({ jobs: [job] }));
  expect(v).toMatchObject({ name: "nightly-2", enabled: true, nameAuto: false });
  expect(specOf(v)).toEqual({ ...job.spec, enabled: true });
});

it("paints the weekly grid: same hour toggles a day, another hour moves the time", () => {
  // 매일에서 월을 끄면 나머지 여섯
  expect(pressCell({ at: "03:00", days: [] }, "mon", 3)).toEqual({
    at: "03:00",
    days: ["tue", "wed", "thu", "fri", "sat", "sun"],
    on: false,
  });
  // 마지막 요일을 끄면 매일
  expect(pressCell({ at: "03:00", days: ["mon"] }, "mon", 3)).toEqual({
    at: "03:00",
    days: [],
    on: false,
  });
  // 다른 시: 요일을 두고 옮기며 그 요일을 켠다(분은 그대로)
  expect(pressCell({ at: "03:15", days: ["sun"] }, "mon", 5)).toEqual({
    at: "05:15",
    days: ["mon", "sun"],
    on: true,
  });
  expect(paintDay(["mon"], "wed", true)).toEqual(["mon", "wed"]);
  expect(paintDay([], "wed", true)).toEqual([]);
  expect(paintDay(["mon", "wed"], "mon", false)).toEqual(["wed"]);
});

it("places form problems on their panels", () => {
  const v = { ...initialJob(world()), target: "labels" as const, labels: "", name: "" };
  expect(jobProblems(v, world()).map((p) => [p.at, p.field])).toEqual(
    expect.arrayContaining([
      ["what", "job-labels"],
      ["name", "job-name"],
    ]),
  );
});
