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

  it("shows the current tab even when it starts under More", () => {
    render(<Detail start="history" />);
    expect(tabNames()).toEqual(["OVERVIEW", "MONITOR", "HARDWARE", "CPU", "HISTORY"]);
  });
});

it("shows every tab on a wide screen", () => {
  render(<Detail />);
  expect(tabNames()).toHaveLength(8);
  expect(screen.queryByRole("button", { name: "More" })).toBeNull();
});
