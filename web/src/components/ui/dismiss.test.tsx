import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

function Both() {
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button>Menu</Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem>One</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Popover>
        <PopoverTrigger asChild>
          <Button>Columns</Button>
        </PopoverTrigger>
        <PopoverContent>
          <button type="button">inside</button>
        </PopoverContent>
      </Popover>
      <p>elsewhere</p>
    </>
  );
}

// 바깥을 눌러 닫으면 트리거에 포커스(테)가 남지 않고, 키보드로 닫으면 트리거로 돌아온다
it.each([
  ["Menu", "menu"],
  ["Columns", "dialog"],
])("%s: no focus back after an outside click, focus back after Escape", async (name, role) => {
  const user = userEvent.setup();
  render(<Both />);
  const trigger = screen.getByRole("button", { name });
  await user.click(trigger);
  await screen.findByRole(role);
  // 메뉴는 열린 동안 바깥의 포인터를 막는다(modal) — 바깥 누름은 pointerdown으로 닫힌다
  if (role === "menu") {
    fireEvent.pointerDown(screen.getByText("elsewhere"), { button: 0, pointerType: "mouse" });
  } else {
    await user.click(screen.getByText("elsewhere"));
  }
  await waitFor(() => expect(screen.queryByRole(role)).not.toBeInTheDocument());
  expect(trigger).not.toHaveFocus();

  trigger.focus();
  await user.keyboard("{Enter}");
  await screen.findByRole(role);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole(role)).not.toBeInTheDocument());
  expect(trigger).toHaveFocus();
});
