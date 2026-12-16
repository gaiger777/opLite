// 계획 116: 항목의 화면 탭 줄은 그 항목의 어느 화면에서 보아도 같다(사용자: "노드와 용량 계획의 탭 개수가 달라 헷갈려").
import { Permissions } from "@/auth/permissions";
import { GROUPS, visiblePages } from "@/layout/nav";
import { areaTabs } from "@/layout/PageTabs";

const admin = Permissions.fromRole("admin");

it("shows the same tabs in the same order on every page of an item", () => {
  let checked = 0;
  for (const item of GROUPS.flatMap((g) => g.items)) {
    const pages = visiblePages(item, admin);
    const bars = pages.map((page) => areaTabs(page.to, admin, () => true));
    const shape = (bar: ReturnType<typeof areaTabs>) => bar?.map((tab) => tab.to) ?? null;
    for (const bar of bars) {
      expect(shape(bar), item.id).toEqual(shape(bars[0]!));
    }
    // 지금 화면이 하나만 표시된다
    bars.forEach((bar, i) => {
      if (bar) {
        expect(bar.filter((tab) => tab.current).map((tab) => tab.to)).toEqual([pages[i]!.to]);
        checked++;
      }
    });
  }
  expect(checked).toBeGreaterThan(10);
});

it("keeps the capacity page's own views out of the hosts tab bar", () => {
  const nodes = areaTabs("/nodes", admin, () => true)!.map((tab) => tab.key);
  const capacity = areaTabs("/capacity-planning", admin, () => true)!.map((tab) => tab.key);
  expect(capacity).toEqual(nodes);
  expect(nodes).toContain("nav.capacityPlanning");
});
