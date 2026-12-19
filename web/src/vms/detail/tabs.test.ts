import { legacyTarget, tabOf, VM_TABS } from "@/vms/detail/tabs";

it("has eight tabs in the T2 order", () => {
  expect(VM_TABS).toEqual([
    "overview",
    "monitor",
    "hardware",
    "recovery",
    "guest",
    "logs",
    "history",
    "permissions",
  ]);
});

it.each([
  // 옛 탭 값 → 새 주소
  ["?tab=summary", "/vms/web"],
  ["?tab=metrics", "/vms/web?tab=monitor"],
  ["?tab=metrics&range=year", "/vms/web?range=year&tab=monitor"],
  ["?tab=snapshots", "/vms/web?tab=recovery"],
  ["?tab=backups", "/vms/web?tab=recovery#backups"],
  ["?tab=tasks", "/vms/web?tab=history"],
  ["?tab=tasks&task=t1", "/vms/web?task=t1&tab=history"],
  ["?tab=json", "/vms/web?raw=1"],
  ["?tab=console", "/vms/web/console"],
  // 모르는 값·이름만 남은 개요는 탭 쿼리를 지운다
  ["?tab=nope&from=list", "/vms/web?from=list"],
  ["?tab=overview", "/vms/web"],
])("moves the old address %s to %s", (search, to) => {
  expect(legacyTarget("web", search)).toBe(to);
});

it.each(["", "?from=list", "?tab=monitor", "?tab=hardware", "?tab=recovery", "?tab=guest"])(
  "leaves the current address %s alone",
  (search) => {
    expect(legacyTarget("web", search)).toBeNull();
  },
);

it("keeps the VM name encoded and reads the tab from the query", () => {
  expect(legacyTarget("a b", "?tab=console")).toBe("/vms/a%20b/console");
  expect(tabOf(new URLSearchParams("tab=history"))).toBe("history");
  expect(tabOf(new URLSearchParams("tab=summary"))).toBe("overview");
  expect(tabOf(new URLSearchParams(""))).toBe("overview");
});
