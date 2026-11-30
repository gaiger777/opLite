import {
  activeLock,
  autoSuspect,
  DAY,
  isSuspicious,
  lastCleanBackup,
  lockUntil,
  manualUser,
  minLockDays,
  percent,
  policyDays,
  policyDaysError,
} from "@/backups/locks";
import { storeBackup, vm } from "@/test/fixtures";

const web = vm("web", "running");
const T = 1_793_761_200;
const SUSPICION = {
  at: T,
  change: 0.62,
  ratio: 0.99,
  baseline_change: 0.03,
  baseline_ratio: 0.41,
  reason: "62% of the disk changed",
};

it("tells an active lock from an ended one and reads its reason", () => {
  const locked = storeBackup("a", web, 1, "st", {
    status: { lock: { until: T + 30 * DAY, source: "policy" } },
  });
  expect(activeLock(locked, T)?.until).toBe(T + 30 * DAY);
  expect(activeLock(locked, T + 30 * DAY)).toBeUndefined();
  expect(activeLock(storeBackup("b", web, 2, "st"), T)).toBeUndefined();
  expect(policyDays(locked, locked.status.lock!)).toBe(30);
  expect(manualUser("manual by alice")).toBe("alice");
  expect(manualUser("last clean backup before suspicious web-9")).toBeUndefined();
  expect(autoSuspect("last clean backup before suspicious web-9")).toBe("web-9");
  expect(autoSuspect(undefined)).toBeUndefined();
});

it("finds the last clean backup of the same VM and store before a suspicious one", () => {
  const old = storeBackup("old", web, 1, "st", { status: { created_at: T - 2 * DAY } });
  const clean = storeBackup("clean", web, 2, "st", { status: { created_at: T - DAY } });
  const elsewhere = storeBackup("elsewhere", web, 3, "other", {
    status: { created_at: T - 10 },
  });
  const failed = storeBackup("failed", web, 4, "st", {
    status: { created_at: T - 20, phase: "failed" },
  });
  const earlierSuspect = storeBackup("sus0", web, 5, "st", {
    status: { created_at: T - 30, suspicion: SUSPICION },
  });
  const suspect = storeBackup("sus", web, 6, "st", {
    status: { created_at: T, suspicion: SUSPICION },
  });
  const later = storeBackup("later", web, 7, "st", { status: { created_at: T + DAY } });
  const all = [old, clean, elsewhere, failed, earlierSuspect, suspect, later];
  expect(isSuspicious(suspect)).toBe(true);
  expect(lastCleanBackup(suspect, all)?.name).toBe("clean");
  // 오탐으로 표시한 백업은 깨끗한 것으로 센다.
  const dismissed = storeBackup("sus0", web, 5, "st", {
    status: { created_at: T - 30, suspicion: { ...SUSPICION, dismissed_at: T, dismissed_by: "a" } },
  });
  expect(isSuspicious(dismissed)).toBe(false);
  expect(lastCleanBackup(suspect, [old, clean, dismissed, suspect])?.name).toBe("sus0");
  expect(lastCleanBackup(old, all)).toBeUndefined();
});

it("turns lock input into an end time that only grows", () => {
  expect(lockUntil({ mode: "days", days: "30" }, undefined, T)).toEqual({ until: T + 30 * DAY });
  for (const days of ["0", "3651", "1.5", "x", ""]) {
    expect(lockUntil({ mode: "days", days }, undefined, T)).toEqual({
      error: "backups.lock.errors.days",
    });
  }
  // 지금 잠금보다 길어야 한다.
  const current = T + 10 * DAY;
  expect(lockUntil({ mode: "days", days: "10" }, current, T)).toEqual({
    error: "backups.lock.errors.shorter",
  });
  expect(lockUntil({ mode: "days", days: "11" }, current, T)).toEqual({ until: T + 11 * DAY });
  expect(minLockDays(current, T)).toBe(11);
  expect(minLockDays(undefined, T)).toBe(1);
  // 날짜는 그날 UTC 끝까지
  const day = new Date((T + 40 * DAY) * 1000).toISOString().slice(0, 10);
  const until = lockUntil({ mode: "date", date: day }, current, T);
  expect("until" in until && new Date(until.until * 1000).toISOString()).toBe(
    `${day}T23:59:59.000Z`,
  );
  expect(lockUntil({ mode: "date", date: "2000-01-01" }, undefined, T)).toEqual({
    error: "backups.lock.errors.past",
  });
  expect(lockUntil({ mode: "date", date: "2099-01-01" }, undefined, T)).toEqual({
    error: "backups.lock.errors.tooFar",
  });
  expect(lockUntil({ mode: "date", date: "" }, undefined, T)).toEqual({
    error: "backups.lock.errors.date",
  });
});

it("refuses to shorten or turn off a lock policy", () => {
  expect(policyDaysError("", undefined)).toBeNull();
  expect(policyDaysError("30", undefined)).toBeNull();
  expect(policyDaysError("", 30)).toBe("backups.policy.errors.off");
  expect(policyDaysError("29", 30)).toBe("backups.policy.errors.shorter");
  expect(policyDaysError("30", 30)).toBeNull();
  expect(policyDaysError("60", 30)).toBeNull();
  expect(policyDaysError("0", undefined)).toBe("backups.policy.errors.range");
  expect(policyDaysError("3651", undefined)).toBe("backups.policy.errors.range");
});

it("writes ratios as percentages", () => {
  expect(percent(0.62)).toBe("62%");
  expect(percent(0.034)).toBe("3.4%");
  expect(percent(0)).toBe("0%");
});
