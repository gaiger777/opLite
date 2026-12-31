import { fireEvent, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { useSideColumn } from "@/components/resize";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { readPref } from "@/lib/prefs";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";

// jsdom에는 포인터 잡기가 없다
beforeAll(() => {
  HTMLElement.prototype.setPointerCapture = () => {};
});
afterAll(() => {
  delete (HTMLElement.prototype as Partial<HTMLElement>).setPointerCapture;
});
afterEach(() => localStorage.clear());

const page = (
  <Sheet open>
    <SheetContent name="center" aria-describedby={undefined}>
      <SheetTitle>Panel</SheetTitle>
      <button type="button">First</button>
    </SheetContent>
  </Sheet>
);
const saved = () =>
  Object.keys(localStorage)
    .filter((k) => k.endsWith(".sheet.center"))
    .map((k) => readPref(k.slice("opl.".length)));
const widthOf = (panel: HTMLElement) => panel.style.getPropertyValue("--sheet-w");

/** 창 1000px, 오른쪽에 붙은 400px 서랍(jsdom은 배치하지 않는다) */
async function panel() {
  window.innerWidth = 1000;
  const el = await screen.findByRole("dialog", { name: "Panel" });
  el.getBoundingClientRect = () => {
    const width = parseInt(widthOf(el)) || 400;
    return DOMRect.fromRect({ x: 1000 - width, y: 0, width, height: 800 });
  };
  return el;
}

it("follows the pointer, remembers the width and goes back on a double click", async () => {
  const { unmount } = renderPage(page);
  const el = await panel();
  // 여는 순간의 포커스는 내용이 받는다
  expect(screen.getByRole("button", { name: "First" })).toHaveFocus();
  const edge = screen.getByRole("separator", { name: "Resize" });
  // 누르기만 하면 바뀌지 않는다
  fireEvent.pointerDown(edge, { button: 0, clientX: 602 });
  fireEvent.pointerUp(edge, { clientX: 602 });
  expect([widthOf(el), saved()]).toEqual(["", []]);
  fireEvent.pointerDown(edge, { button: 0, clientX: 602 });
  fireEvent.pointerMove(edge, { clientX: 302 });
  expect([widthOf(el), saved()]).toEqual(["700px", []]);
  // 화면 밖으로도, 읽을 수 없게 좁게도 가지 않는다
  fireEvent.pointerMove(edge, { clientX: -50 });
  expect(widthOf(el)).toBe("960px");
  fireEvent.pointerMove(edge, { clientX: 990 });
  expect(widthOf(el)).toBe("360px");
  fireEvent.pointerMove(edge, { clientX: 202 });
  fireEvent.pointerUp(edge, { clientX: 202 });
  fireEvent.pointerMove(edge, { clientX: 500 });
  expect([widthOf(el), saved()]).toEqual(["800px", ["800"]]);
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  unmount();

  renderPage(page);
  const again = await panel();
  expect(widthOf(again)).toBe("800px");
  fireEvent.doubleClick(screen.getByRole("separator", { name: "Resize" }));
  expect([widthOf(again), saved()]).toEqual(["", []]);
});

it("changes the width with the arrow keys", async () => {
  const user = userEvent.setup();
  renderPage(page);
  const el = await panel();
  const edge = screen.getByRole("separator", { name: "Resize" });
  edge.focus();
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  expect(edge).toHaveAttribute("aria-valuenow", "480");
  await user.keyboard("{ArrowRight}");
  expect([widthOf(el), saved()]).toEqual(["440px", ["440"]]);
});

it("remembers unnamed drawers by their size, and only right drawers have a handle", async () => {
  const user = userEvent.setup();
  const sheet = (side: "left" | "right", size: "lg" | "xl") => (
    <Sheet open>
      <SheetContent side={side} size={size} aria-describedby={undefined}>
        <SheetTitle>Panel</SheetTitle>
      </SheetContent>
    </Sheet>
  );
  const first = renderPage(sheet("right", "xl"));
  await panel();
  screen.getByRole("separator", { name: "Resize" }).focus();
  await user.keyboard("{ArrowLeft}");
  first.unmount();
  const second = renderPage(sheet("right", "xl"));
  expect(widthOf(await panel())).toBe("440px");
  second.unmount();
  const third = renderPage(sheet("right", "lg"));
  expect(widthOf(await panel())).toBe("");
  third.unmount();
  renderPage(sheet("left", "xl"));
  await panel();
  expect(screen.queryByRole("separator")).toBeNull();
});

function Columns() {
  const side = useSideColumn("create", { gap: 16, className: "flex" });
  return (
    <div data-testid="grid" style={side.style}>
      <p>main</p>
      {side.edge}
      <aside aria-label="Summary">right</aside>
    </div>
  );
}

it("widens a fixed right column up to 60 % of the page and remembers it", async () => {
  const first = renderPage(<Columns />);
  /** 1000px 그리드, 오른쪽 열 300px */
  const grid = async () => {
    const el = await screen.findByTestId("grid");
    const now = () =>
      parseInt(/min\((\d+)px/.exec(el.style.getPropertyValue("--side-w"))?.[1] ?? "300");
    el.getBoundingClientRect = () => DOMRect.fromRect({ width: 1000, height: 800 });
    screen.getByRole("complementary").getBoundingClientRect = () =>
      DOMRect.fromRect({ x: 1000 - now(), width: now(), height: 800 });
    return el;
  };
  const el = await grid();
  const edge = screen.getByRole("separator", { name: "Resize" });
  fireEvent.pointerDown(edge, { button: 0, clientX: 700 });
  fireEvent.pointerMove(edge, { clientX: 580 });
  expect(el.style.getPropertyValue("--side-w")).toBe("min(420px,60%)");
  fireEvent.pointerMove(edge, { clientX: 50 });
  expect(el.style.getPropertyValue("--side-w")).toBe("min(600px,60%)");
  fireEvent.pointerMove(edge, { clientX: 990 });
  expect(el.style.getPropertyValue("--side-w")).toBe("min(240px,60%)");
  fireEvent.pointerMove(edge, { clientX: 600 });
  fireEvent.pointerUp(edge, { clientX: 600 });
  first.unmount();
  renderPage(<Columns />);
  expect((await grid()).style.getPropertyValue("--side-w")).toBe("min(400px,60%)");
  fireEvent.doubleClick(screen.getByRole("separator", { name: "Resize" }));
  expect((await grid()).style.getPropertyValue("--side-w")).toBe("");
});
