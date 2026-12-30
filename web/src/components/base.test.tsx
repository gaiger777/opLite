import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Inbox, TriangleAlert } from "lucide-react";

import type { Vm } from "@/api/types";
import { EmptyState } from "@/components/EmptyState";
import { ACTION_ICONS, GROUP_ICONS } from "@/components/icons";
import { CHANGED_MS, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Kbd } from "@/components/ui/kbd";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { Skeleton } from "@/components/ui/skeleton";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { expectNoAxeViolations } from "@/test/axe";
import { PHASE_TONE, VmPhaseBadge } from "@/vms/VmPhaseBadge";

describe("StatusChip", () => {
  it("explains itself: a hint opens on hover and is always there for assistive tech", async () => {
    render(
      <TooltipProvider>
        <StatusChip tone="neutral" hint="No check has run yet.">
          Not verified
        </StatusChip>
      </TooltipProvider>,
    );
    const chip = screen.getByText("Not verified").closest("[data-slot=status-chip]") as HTMLElement;
    expect(chip).toHaveAttribute("tabindex", "0");
    expect(chip).toHaveAccessibleDescription("No check has run yet.");
    await userEvent.hover(chip);
    expect(await screen.findByRole("tooltip")).toHaveTextContent("No check has run yet.");
  });

  it("does not open by itself when a drawer moves the first focus to the chip", async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <Sheet>
          <SheetTrigger>Open</SheetTrigger>
          <SheetContent>
            <SheetTitle>svc01</SheetTitle>
            <SheetDescription>node</SheetDescription>
            <StatusChip tone="danger" hint="The node does not answer.">
              Offline
            </StatusChip>
            <button type="button">Next</button>
          </SheetContent>
        </Sheet>
      </TooltipProvider>,
    );
    await user.click(screen.getByRole("button", { name: "Open" }));
    await waitFor(() =>
      expect(screen.getByText("Offline").closest("[data-slot=status-chip]")).toHaveFocus(),
    );
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
    // 탭으로 옮겨 가면 보인다.
    await user.tab();
    await user.tab({ shift: true });
    expect(await screen.findByRole("tooltip")).toHaveTextContent("The node does not answer.");
    await user.tab();
    // Esc 한 번에 서랍이 닫힌다(툴팁이 먼저 받지 않는다).
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("flashes data-changed for a moment when its state changes, not when first drawn", () => {
    vi.useFakeTimers();
    try {
      const { rerender } = render(<StatusChip tone="neutral">Stopped</StatusChip>);
      expect(screen.getByText("Stopped")).not.toHaveAttribute("data-changed");
      rerender(<StatusChip tone="success">Running</StatusChip>);
      expect(screen.getByText("Running")).toHaveAttribute("data-changed");
      act(() => vi.advanceTimersByTime(CHANGED_MS));
      expect(screen.getByText("Running")).not.toHaveAttribute("data-changed");
      // 같은 상태로 다시 그려도 강조하지 않는다.
      rerender(<StatusChip tone="success">Running</StatusChip>);
      expect(screen.getByText("Running")).not.toHaveAttribute("data-changed");
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows the text with a tone and a hidden dot", async () => {
    const { container } = render(<StatusChip tone="success">Running</StatusChip>);
    const chip = screen.getByText("Running");
    expect(chip).toHaveAttribute("data-tone", "success");
    expect(chip).toHaveClass("bg-success-soft", "text-success-fg");
    // 점은 꾸밈이라 읽지 않는다.
    expect(chip.querySelector("[aria-hidden]")).toHaveClass("bg-success");
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("can show an icon instead of the dot and pulse while busy", () => {
    const { rerender } = render(
      <StatusChip tone="warning" icon={TriangleAlert}>
        Degraded
      </StatusChip>,
    );
    expect(screen.getByText("Degraded").querySelector("svg")).toBeInTheDocument();
    rerender(
      <StatusChip tone="info" busy>
        Starting
      </StatusChip>,
    );
    expect(screen.getByText("Starting").querySelector("[aria-hidden]")).toHaveClass(
      "animate-pulse",
    );
  });
});

describe("VmPhaseBadge", () => {
  const vm = (phase: Vm["status"]["phase"]) => ({ status: { phase } }) as Vm;

  it.each(Object.entries(PHASE_TONE))("shows %s as a %s chip", (phase, tone) => {
    render(<VmPhaseBadge vm={vm(phase as Vm["status"]["phase"])} />, {
      wrapper: TooltipProvider,
    });
    expect(screen.getByTestId("vm-phase")).toHaveAttribute("data-tone", tone);
  });

  it("keeps the translated phase text", async () => {
    const { rerender } = render(<VmPhaseBadge vm={vm("failed")} />, { wrapper: TooltipProvider });
    expect(screen.getByTestId("vm-phase")).toHaveTextContent("Failed");
    // 실패한 까닭은 서버가 적은 글을 그대로 보인다.
    const failed = { status: { phase: "failed", last_error: "no such disk" } } as Vm;
    rerender(<VmPhaseBadge vm={failed} />);
    await waitFor(() =>
      expect(screen.getByTestId("vm-phase")).toHaveAccessibleDescription(/no such disk/),
    );
  });
});

describe("EmptyState", () => {
  it("shows the description, the action and the guide link", async () => {
    const { container } = render(
      <EmptyState
        icon={Inbox}
        title="No storage pools"
        description="Create a pool to store disks."
        action={<Button>Create pool</Button>}
        docsHref="https://example.test/guide#pools"
      />,
    );
    expect(screen.getByText("No storage pools")).toBeInTheDocument();
    expect(screen.getByText("Create a pool to store disks.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create pool" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Read the guide" })).toHaveAttribute(
      "href",
      "https://example.test/guide#pools",
    );
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("leaves out what is not given", () => {
    render(<EmptyState title="Nothing here" />);
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});

describe("icons", () => {
  it("has its own icon for each sidebar group", () => {
    expect(Object.keys(GROUP_ICONS)).toHaveLength(6);
    expect(new Set(Object.values(GROUP_ICONS)).size).toBe(6);
  });

  it("does not reuse an action icon for another action", () => {
    expect(new Set(Object.values(ACTION_ICONS)).size).toBe(Object.keys(ACTION_ICONS).length);
  });
});

describe("ui primitives", () => {
  it("opens a sheet, traps focus and returns it on close", async () => {
    const user = userEvent.setup();
    render(
      <Sheet>
        <SheetTrigger asChild>
          <Button>Open center</Button>
        </SheetTrigger>
        <SheetContent>
          <SheetHeader>
            <SheetTitle>Notification center</SheetTitle>
            <SheetDescription>Running tasks and alerts</SheetDescription>
          </SheetHeader>
        </SheetContent>
      </Sheet>,
    );
    const trigger = screen.getByRole("button", { name: "Open center" });
    await user.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "Notification center" });
    await expectNoAxeViolations(dialog, { disable: ["region"] });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(trigger).toHaveFocus();
  });

  it("shows a tooltip on keyboard focus", async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button aria-label="Home">H</Button>
          </TooltipTrigger>
          <TooltipContent>Home</TooltipContent>
        </Tooltip>
      </TooltipProvider>,
    );
    await user.tab();
    expect(await screen.findByRole("tooltip")).toHaveTextContent("Home");
  });

  it("opens a popover", async () => {
    const user = userEvent.setup();
    render(
      <Popover>
        <PopoverTrigger asChild>
          <Button>Columns</Button>
        </PopoverTrigger>
        <PopoverContent>Pick columns</PopoverContent>
      </Popover>,
    );
    await user.click(screen.getByRole("button", { name: "Columns" }));
    expect(await screen.findByText("Pick columns")).toBeInTheDocument();
  });

  it("moves a toggle group with arrow keys", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const { container } = render(
      <ToggleGroup type="single" aria-label="View" defaultValue="nodes" onValueChange={onChange}>
        <ToggleGroupItem value="nodes">Nodes</ToggleGroupItem>
        <ToggleGroupItem value="cluster">Cluster</ToggleGroupItem>
      </ToggleGroup>,
    );
    const nodes = screen.getByRole("radio", { name: "Nodes" });
    expect(nodes).toHaveAttribute("aria-checked", "true");
    await user.click(nodes);
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("radio", { name: "Cluster" })).toHaveFocus();
    await user.keyboard(" ");
    expect(onChange).toHaveBeenLastCalledWith("cluster");
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("renders a skeleton and a key hint", () => {
    render(
      <>
        <Skeleton data-testid="loading" className="h-4 w-20" />
        <Kbd>⌘K</Kbd>
      </>,
    );
    expect(screen.getByTestId("loading")).toHaveClass("animate-pulse");
    expect(screen.getByText("⌘K").tagName).toBe("KBD");
  });
});

describe("expectNoAxeViolations", () => {
  it("fails on a button without a name", async () => {
    const { container } = render(
      <main>
        <button />
      </main>,
    );
    await expect(expectNoAxeViolations(container)).rejects.toThrow(/button-name/);
  });
});

it("scrolls a wide tab list by itself instead of widening the page, without a vertical scrollbar", () => {
  render(
    <Tabs defaultValue="a">
      <TabsList>
        {["a", "b", "c"].map((v) => (
          <TabsTrigger key={v} value={v}>
            {v}
          </TabsTrigger>
        ))}
      </TabsList>
    </Tabs>,
  );
  const list = screen.getByRole("tablist");
  // 휴대폰 폭의 VM 상세 탭이 문서를 넓혀 가로 스크롤이 생겼고, 트리거 밑줄(::after)이 넘쳐 세로 스크롤바가 생길 수 있었다
  expect(list).toHaveClass(
    "max-w-full",
    "group-data-horizontal/tabs:overflow-x-auto",
    "group-data-horizontal/tabs:overflow-y-hidden",
  );
  // 넘칠 때 왼쪽이 잘리지 않게 처음부터 놓는다
  expect(list).toHaveClass("justify-start");
  expect(list).not.toHaveClass("justify-center");
});
