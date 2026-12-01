import { render, screen, within } from "@testing-library/react";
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
