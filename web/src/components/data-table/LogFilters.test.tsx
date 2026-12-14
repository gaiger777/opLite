import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { LogFilters } from "@/components/data-table/LogFilters";
import { useTableState } from "@/components/data-table/state";
import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";

const KEYS = ["status", "node"] as const;

function Harness() {
  const state = useTableState("log-demo", KEYS);
  return (
    <LogFilters
      label="Filter tasks"
      state={state}
      statuses={[
        { value: "", label: "All", count: 1337 },
        { value: "running", label: "In progress", count: 1 },
        { value: "failed", label: "Failed", count: 2, tone: "danger" },
        { value: "mine", label: "Mine" },
      ]}
      searchLabel="Find by target or task"
      filters={[
        {
          id: "node",
          label: "Node",
          options: [
            { value: "svc01", label: "svc01" },
            { value: "svc02", label: "svc02" },
          ],
        },
      ]}
    >
      <span>Last 24 hours</span>
    </LogFilters>
  );
}

beforeEach(() => mockLists({}));

it("filters at once from status chips with counts, a search box and filter chips — no Apply button", async () => {
  const user = userEvent.setup();
  const { router, container } = renderPage(<Harness />, { url: "/?tab=x" });
  const bar = await screen.findByRole("search", { name: "Filter tasks" });
  const statuses = within(bar).getByRole("list", { name: "Filter by status" });
  expect(
    within(statuses)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["All1337", "In progress1", "Failed2", "Mine"]);
  // 기본은 "모두"
  expect(within(statuses).getByRole("button", { name: /^All/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  // 실패가 있으면 수를 강조한다
  expect(within(statuses).getByText("2")).toHaveClass("text-danger-fg");
  expect(within(bar).queryByRole("button", { name: /apply/i })).not.toBeInTheDocument();
  expect(within(bar).getByText("Last 24 hours")).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });

  await user.click(within(statuses).getByRole("button", { name: /^Failed/ }));
  expect(router.state.location.search).toBe("?tab=x&status=failed");
  expect(within(statuses).getByRole("button", { name: /^Failed/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await user.type(within(bar).getByRole("searchbox", { name: "Find by target or task" }), "web");
  expect(router.state.location.search).toBe("?tab=x&status=failed&q=web");

  // 켠 조건은 칩으로 보이고 ×로 지운다
  await user.click(within(bar).getByRole("button", { name: "Filter by Node" }));
  await user.click(await screen.findByRole("button", { name: "svc02" }));
  expect(router.state.location.search).toBe("?tab=x&status=failed&q=web&node=svc02");
  expect(within(bar).getByRole("button", { name: "Node: svc02" })).toBeVisible();
  await user.click(within(bar).getByRole("button", { name: "Clear filter Node" }));
  await user.click(within(statuses).getByRole("button", { name: /^All/ }));
  expect(router.state.location.search).toBe("?tab=x&q=web");
});

function PeriodHarness() {
  const state = useTableState("log-period", ["period"]);
  return (
    <LogFilters
      label="Filter changes"
      state={state}
      filters={[
        {
          id: "period",
          label: "Period",
          fallback: "7d",
          options: [
            { value: "7d", label: "Last 7 days" },
            { value: "30d", label: "Last 30 days" },
          ],
        },
      ]}
    />
  );
}

it("centres a default-valued chip and narrows its right side only when × follows", async () => {
  const user = userEvent.setup();
  renderPage(<PeriodHarness />, { url: "/" });
  const chip = await screen.findByRole("button", { name: "Period: Last 7 days" });
  expect(chip).not.toHaveClass("pr-1");
  await user.click(chip);
  await user.click(await screen.findByRole("button", { name: "Last 30 days" }));
  expect(await screen.findByRole("button", { name: "Period: Last 30 days" })).toHaveClass("pr-1");
});
