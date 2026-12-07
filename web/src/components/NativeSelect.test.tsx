import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import {
  NativeSelect,
  NativeSelectOptGroup,
  NativeSelectOption,
} from "@/components/ui/native-select";
import { expectNoAxeViolations } from "@/test/axe";

function Metric({ onValue = () => {} }: { onValue?: (v: string) => void }) {
  const [value, setValue] = useState("cpu");
  return (
    <form aria-label="rule" onSubmit={(e) => e.preventDefault()}>
      <label htmlFor="m">Metric</label>
      <NativeSelect
        id="m"
        name="metric"
        value={value}
        onChange={(e) => {
          setValue(e.target.value);
          onValue(e.target.value);
        }}
      >
        <NativeSelectOption value="cpu">CPU</NativeSelectOption>
        <NativeSelectOption value="mem" disabled>
          Memory
        </NativeSelectOption>
        <NativeSelectOptGroup label="Disk">
          <NativeSelectOption value="read">Disk read</NativeSelectOption>
          <NativeSelectOption value="write">Disk write</NativeSelectOption>
        </NativeSelectOptGroup>
      </NativeSelect>
    </form>
  );
}

it("opens a styled listbox on click and picks an option", async () => {
  const onValue = vi.fn();
  render(<Metric onValue={onValue} />);
  const select = screen.getByRole("combobox", { name: "Metric" });
  await userEvent.click(select);
  const list = screen.getByRole("listbox", { name: "Metric" });
  expect(select).toHaveAttribute("aria-expanded", "true");
  expect(list).toHaveFocus();
  expect(within(list).getByRole("option", { name: "CPU", selected: true })).toBeVisible();
  expect(within(list).getByRole("group", { name: "Disk" })).toBeInTheDocument();
  expect(within(list).getByRole("option", { name: "Memory" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await userEvent.click(within(list).getByRole("option", { name: "Disk read" }));
  expect(onValue).toHaveBeenCalledWith("read");
  expect(select).toHaveValue("read");
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  expect(select).toHaveFocus();
});

it("leaves ⌘/Ctrl+Enter to the form (the create shortcut) instead of opening", async () => {
  const keys: boolean[] = [];
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Enter") {
      keys.push(e.defaultPrevented);
    }
  };
  document.addEventListener("keydown", onKey);
  render(<Metric />);
  const select = screen.getByRole("combobox", { name: "Metric" });
  select.focus();
  await userEvent.keyboard("{Meta>}{Enter}{/Meta}{Control>}{Enter}{/Control}");
  document.removeEventListener("keydown", onKey);
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  expect(keys).toEqual([false, false]);
});

it("works by keyboard: arrows skip disabled, Home/End, type-ahead, Enter, Escape", async () => {
  const onValue = vi.fn();
  render(<Metric onValue={onValue} />);
  const select = screen.getByRole("combobox", { name: "Metric" });
  select.focus();
  await userEvent.keyboard("{ArrowDown}");
  const active = () =>
    document.getElementById(screen.getByRole("listbox").getAttribute("aria-activedescendant")!);
  expect(active()).toHaveTextContent("CPU");
  await userEvent.keyboard("{ArrowDown}");
  expect(active()).toHaveTextContent("Disk read");
  await userEvent.keyboard("{End}");
  expect(active()).toHaveTextContent("Disk write");
  await userEvent.keyboard("{Home}");
  expect(active()).toHaveTextContent("CPU");
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  expect(onValue).not.toHaveBeenCalled();
  expect(select).toHaveFocus();

  await userEvent.keyboard("{Enter}");
  await userEvent.keyboard("d");
  expect(active()).toHaveTextContent("Disk read");
  await userEvent.keyboard("{Enter}");
  expect(onValue).toHaveBeenCalledWith("read");
  expect(select).toHaveValue("read");
});

it("keeps the native select for forms and selectOptions", async () => {
  const onValue = vi.fn();
  render(<Metric onValue={onValue} />);
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Metric" }), "write");
  expect(onValue).toHaveBeenCalledWith("write");
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  const data = new FormData(screen.getByRole("form") as HTMLFormElement);
  expect(data.get("metric")).toBe("write");
});

it("does not open when disabled", async () => {
  render(
    <NativeSelect aria-label="Pick" disabled>
      <NativeSelectOption value="a">A</NativeSelectOption>
    </NativeSelect>,
  );
  await userEvent.click(screen.getByRole("combobox", { name: "Pick" }), {
    pointerEventsCheck: 0,
  });
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
});

it("has no axe violations when open", async () => {
  render(<Metric />);
  await userEvent.click(screen.getByRole("combobox", { name: "Metric" }));
  await expectNoAxeViolations(document.body, { disable: ["region"] });
});

// 2026-12-02 사용자: 고르는 칸을 열었다가 빈 곳을 눌러 닫았는데 파란 포커스 테가 남았다
it("drops focus when dismissed by a click outside and keeps it when dismissed from the keyboard", async () => {
  const user = userEvent.setup();
  render(
    <>
      <Metric />
      <p>elsewhere</p>
    </>,
  );
  const select = screen.getByLabelText("Metric");
  await user.click(select);
  expect(await screen.findByRole("listbox")).toBeInTheDocument();
  await user.click(screen.getByText("elsewhere"));
  await waitFor(() => expect(screen.queryByRole("listbox")).not.toBeInTheDocument());
  // 사용자는 다른 곳을 눌렀다 — 칸에 포커스(테)를 돌려 두지 않는다
  expect(select).not.toHaveFocus();

  // 키보드로 열고 Esc: 칸으로 돌아온다(키보드 사용자는 테가 보여야 한다)
  select.focus();
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("listbox")).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("listbox")).not.toBeInTheDocument());
  expect(select).toHaveFocus();
  // 마우스로 고르면 칸으로 돌아온다
  await user.click(select);
  await user.click(
    within(await screen.findByRole("listbox")).getByRole("option", { name: "Disk read" }),
  );
  await waitFor(() => expect(screen.queryByRole("listbox")).not.toBeInTheDocument());
  expect(select).toHaveFocus();
});
