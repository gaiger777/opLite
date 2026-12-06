import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { type RowAction, RowActions, useOpener } from "@/components/RowActions";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { expectNoAxeViolations } from "@/test/axe";

const action = (id: string, label: string, more: Partial<RowAction> = {}): RowAction => ({
  id,
  label,
  onSelect: vi.fn(),
  ...more,
});

it("shows one named primary action and keeps the rest in the ⋯ menu, delete last", async () => {
  const user = userEvent.setup();
  const open = action("open", "Open");
  const perms = action("perms", "Permissions");
  const del = action("delete", "Delete", { destructive: true });
  const { container } = render(
    <RowActions
      name="lan"
      primary={open}
      // 지우기를 먼저 줘도 맨 아래로 간다
      items={[del, perms, false, null]}
      menu={<DropdownMenuItem>Export as YAML</DropdownMenuItem>}
    />,
  );
  // 주 동작은 글이 보이는 단추 하나, 읽어 주기 이름에는 행 이름이 붙는다
  const primary = screen.getByRole("button", { name: "Open lan" });
  expect(primary).toHaveTextContent("Open");
  expect(screen.getAllByRole("button")).toHaveLength(2);
  await user.click(primary);
  expect(open.onSelect).toHaveBeenCalledWith(primary);
  await expectNoAxeViolations(container);

  const more = screen.getByRole("button", { name: "Actions for lan" });
  await user.click(more);
  const menu = await screen.findByRole("menu");
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Permissions", "Export as YAML", "Delete"]);
  expect(within(menu).getByRole("menuitem", { name: "Delete" })).toHaveAttribute(
    "data-variant",
    "destructive",
  );
  await expectNoAxeViolations(document.body, { disable: ["region"] });

  // 메뉴 항목은 닫히면 사라진다 — 포커스를 돌려줄 곳으로 ⋯ 단추를 넘긴다
  await user.click(within(menu).getByRole("menuitem", { name: "Delete" }));
  expect(del.onSelect).toHaveBeenCalledWith(more);
  await waitFor(() => expect(screen.queryByRole("menu")).not.toBeInTheDocument());
});

it("keeps an unavailable action reachable and says why", async () => {
  const user = userEvent.setup();
  const del = action("delete", "Delete", {
    destructive: true,
    reason: "Remove the VM interfaces first.",
  });
  const open = action("open", "Open", { reason: "Still being created." });
  render(<RowActions name="lan" primary={open} items={[del]} />);

  const primary = screen.getByRole("button", { name: "Open lan" });
  expect(primary).toHaveAttribute("aria-disabled", "true");
  expect(primary).toHaveAccessibleDescription("Still being created.");
  await user.click(primary);
  expect(open.onSelect).not.toHaveBeenCalled();
  // 까닭은 포커스(와 올리기)에 풍선으로 보인다 — `title`만이 아니다
  expect(primary).not.toHaveAttribute("title");
  await user.tab({ shift: true });
  await user.tab();
  expect(primary).toHaveFocus();
  expect(await screen.findByRole("tooltip")).toHaveTextContent("Still being created.");
  await user.keyboard("{Escape}");

  // 키보드로 열고 닿는다
  screen.getByRole("button", { name: "Actions for lan" }).focus();
  await user.keyboard("{Enter}");
  const item = await screen.findByRole("menuitem", { name: "Delete" });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveAccessibleDescription("Remove the VM interfaces first.");
  // 까닭은 메뉴 안에 보이는 글이다
  expect(within(item).getByText("Remove the VM interfaces first.")).toBeVisible();
  await user.keyboard("{Enter}");
  expect(del.onSelect).not.toHaveBeenCalled();
  // 막힌 항목을 골라도 메뉴는 닫히지 않는다
  expect(screen.getByRole("menu")).toBeInTheDocument();
  // Esc로 닫으면 ⋯ 단추로 포커스가 돌아온다
  await user.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Actions for lan" })).toHaveFocus(),
  );
});

it("draws nothing without actions and no ⋯ without menu items", () => {
  const { container, rerender } = render(<RowActions name="lan" items={[false, null]} />);
  expect(container).toBeEmptyDOMElement();
  rerender(<RowActions name="lan" primary={action("open", "Open")} />);
  expect(screen.getByRole("button", { name: "Open lan" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Actions for lan" })).not.toBeInTheDocument();
  // 빈 `menu`도 ⋯를 만들지 않는다
  for (const menu of [null, false, [], [null, false]]) {
    rerender(<RowActions name="lan" primary={action("open", "Open")} menu={menu} />);
    expect(screen.queryByRole("button", { name: "Actions for lan" })).not.toBeInTheDocument();
  }
  rerender(<RowActions name="lan" menu={<DropdownMenuItem>Export as YAML</DropdownMenuItem>} />);
  expect(screen.getByRole("button", { name: "Actions for lan" })).toBeInTheDocument();
});

function OpenerHarness() {
  const opener = useOpener();
  const [open, setOpen] = useState(false);
  return (
    <>
      <RowActions
        name="lan"
        items={[
          {
            id: "perms",
            label: "Permissions",
            onSelect: (el) => opener.from(el, () => setOpen(true)),
          },
        ]}
      />
      {open && (
        <div role="dialog" aria-label="Permissions of lan">
          <button
            type="button"
            onClick={() => {
              setOpen(false);
              opener.back();
            }}
          >
            Close
          </button>
        </div>
      )}
    </>
  );
}

it("returns focus to the ⋯ button when what a menu item opened closes (useOpener)", async () => {
  const user = userEvent.setup();
  render(<OpenerHarness />);
  await user.click(screen.getByRole("button", { name: "Actions for lan" }));
  await user.click(await screen.findByRole("menuitem", { name: "Permissions" }));
  await user.click(await screen.findByRole("button", { name: "Close" }));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Actions for lan" })).toHaveFocus(),
  );
});

it("offers create similar first in the ⋯ menu only when the flow turns it on", async () => {
  const user = userEvent.setup();
  const similar = vi.fn();
  const { rerender } = render(<RowActions name="lan" items={[action("perms", "Permissions")]} />);
  await user.click(screen.getByRole("button", { name: "Actions for lan" }));
  expect(
    within(await screen.findByRole("menu"))
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Permissions"]);
  await user.keyboard("{Escape}");
  rerender(<RowActions name="lan" items={[action("perms", "Permissions")]} similar={similar} />);
  const more = screen.getByRole("button", { name: "Actions for lan" });
  await user.click(more);
  const menu = await screen.findByRole("menu");
  expect(
    within(menu)
      .getAllByRole("menuitem")
      .map((i) => i.textContent),
  ).toEqual(["Create similar…", "Permissions"]);
  await user.click(within(menu).getByRole("menuitem", { name: "Create similar…" }));
  expect(similar).toHaveBeenCalledWith(more);
});

it("shows the ⋯ menu for create similar alone", async () => {
  const user = userEvent.setup();
  render(<RowActions name="lan" similar={vi.fn()} />);
  await user.click(screen.getByRole("button", { name: "Actions for lan" }));
  expect(await screen.findByRole("menuitem", { name: "Create similar…" })).toBeInTheDocument();
});
