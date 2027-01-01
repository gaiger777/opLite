import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";

import { PageHeader } from "@/components/PageHeader";
import { ResourceHeader } from "@/components/ResourceHeader";
import { Button } from "@/components/ui/button";

// 제목 줄 높이가 오른쪽 동작(단추)이 있을 때와 없을 때 같아야 한다 — 단추 높이(--control-h)를 줄의 최소 높이로 둔다.
// jsdom은 배치를 셈하지 않으므로 그 규칙(클래스)이 줄에 있는지를 본다.
const ROW = "min-h-(--control-h)";

it.each([
  ["without actions", undefined],
  ["with actions", <Button key="a">Add</Button>],
])("keeps the page title row at least a button tall %s", (_, actions) => {
  render(<PageHeader title="Nodes" actions={actions} />);
  expect(screen.getByRole("heading", { level: 1 }).parentElement!.parentElement).toHaveClass(ROW);
});

it("keeps the resource title row at least a button tall", () => {
  render(
    <MemoryRouter>
      <ResourceHeader name="vm1" />
    </MemoryRouter>,
  );
  expect(screen.getByRole("heading", { level: 1 }).parentElement!.parentElement).toHaveClass(ROW);
});

// 타이틀 아래에 글이 있으면 그 화면만 화면 안 탭이 내려간다. 메뉴 화면의 설명은 ⓘ 패널(`intro`)에만 둔다.
it("keeps the description of a menu screen out of the page", () => {
  render(<PageHeader nav="/vms" intro="What this screen is for" />);
  expect(screen.getByRole("button", { name: "Help: About Virtual machines" })).toBeVisible();
  expect(screen.queryByText("What this screen is for")).not.toBeInTheDocument();
  // @ts-expect-error 메뉴 화면은 description을 받지 않는다
  void (<PageHeader nav="/vms" description="Moves the tabs" />);
});

// 단추가 제목 줄에 들어가지 않으면(휴대폰) 제목 아래로 넘어가 그 화면만 탭이 내려간다. 그때는 단추를 탭 아래에 둔다.
it.each([
  ["below the tabs when they do not fit next to the title", 358, true],
  ["next to the title when they fit", 1136, false],
])("puts the buttons of a menu screen %s", (_, width, below) => {
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(200);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(width);
  render(<PageHeader nav="/vms" actions={<Button>Add</Button>} />);
  const buttons = screen.getByRole("button", { name: "Add" }).parentElement!;
  expect(buttons.classList.contains("order-1")).toBe(below);
  expect(buttons.parentElement!.classList.contains("contents")).toBe(below);
  vi.restoreAllMocks();
});
