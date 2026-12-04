import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { DetailTabsList } from "@/components/DetailTabsList";
import { Tabs } from "@/components/ui/tabs";

const TABS = ["overview", "monitor", "hardware", "cpu", "numa", "network", "vms", "history"].map(
  (id) => ({ id, label: id.toUpperCase() }),
);

function Detail({ start = "overview" }: { start?: string }) {
  const [tab, setTab] = useState(start);
  return (
    <Tabs value={tab} onValueChange={setTab}>
      <DetailTabsList tabs={TABS} value={tab} onSelect={setTab} />
    </Tabs>
  );
}

/**
 * 탭 줄 옆 스크롤바(2026-11-27 `e43c6d83`, 화면 고도화 1 1일차 다시 봄): 탭 줄은 스스로 가로로 넘기고(문서를 넓히지 않음) 세로는
 * 숨긴다 — 트리거 밑줄이 1px 넘쳐 세로 스크롤바가 생기지 않게. jsdom은 크기를 재지 않으므로 넘침 0은 클래스와 함께 본다(실제
 * 폭 1920·1024·390의 잰 값은 `docs/superpowers/plans/2026-12-04-infra-map-upgrade.md`).
 */
function expectNoOverflow(list: HTMLElement) {
  expect(list).toHaveClass(
    "max-w-full",
    "group-data-horizontal/tabs:overflow-x-auto",
    "group-data-horizontal/tabs:overflow-y-hidden",
  );
  expect(list.scrollWidth - list.clientWidth).toBe(0);
  expect(list.scrollHeight - list.clientHeight).toBe(0);
}

const tabNames = () => screen.getAllByRole("tab").map((tab) => tab.textContent);

describe("on a phone", () => {
  let original: typeof window.matchMedia;
  beforeEach(() => {
    original = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      ...original(query),
      matches: query === "(max-width: 767px)",
    })) as typeof window.matchMedia;
  });
  afterEach(() => {
    window.matchMedia = original;
  });

  it("shows five tabs and puts the rest under More", async () => {
    const user = userEvent.setup();
    render(<Detail />);
    expect(tabNames()).toEqual(["OVERVIEW", "MONITOR", "HARDWARE", "CPU", "NUMA"]);
    await user.click(screen.getByRole("button", { name: "More" }));
    const menu = screen.getByRole("menu");
    expect(
      within(menu)
        .getAllByRole("menuitem")
        .map((m) => m.textContent),
    ).toEqual(["NETWORK", "VMS", "HISTORY"]);
    await user.click(within(menu).getByRole("menuitem", { name: "VMS" }));
    // 고른 탭이 다섯째 자리에 들어 늘 보인다
    expect(tabNames()).toEqual(["OVERVIEW", "MONITOR", "HARDWARE", "CPU", "VMS"]);
    expect(screen.getByRole("tab", { name: "VMS" })).toHaveAttribute("aria-selected", "true");
  });

  it("keeps the tab row inside its own scroll box with More beside it (no scrollbar beside the tabs)", () => {
    render(<Detail />);
    expectNoOverflow(screen.getByRole("tablist"));
    // "더 보기"는 탭 줄 밖 옆자리 — 줄어들지 않고, 탭 줄을 감싼 줄이 화면보다 넓어지지 않는다
    const more = screen.getByRole("button", { name: "More" });
    expect(screen.getByRole("tablist")).not.toContainElement(more);
    expect(more).toHaveClass("flex-none");
    expect(more.parentElement).toHaveClass("min-w-0", "max-w-full");
  });

  it("shows the current tab even when it starts under More", () => {
    render(<Detail start="history" />);
    expect(tabNames()).toEqual(["OVERVIEW", "MONITOR", "HARDWARE", "CPU", "HISTORY"]);
  });
});

it("shows every tab on a wide screen", () => {
  render(<Detail />);
  expect(tabNames()).toHaveLength(8);
  expect(screen.queryByRole("button", { name: "More" })).toBeNull();
  expectNoOverflow(screen.getByRole("tablist"));
});
