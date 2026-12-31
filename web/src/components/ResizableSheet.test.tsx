import { fireEvent, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { ResizableSheetContent } from "@/components/ResizableSheet";
import { Sheet, SheetTitle } from "@/components/ui/sheet";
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
    <ResizableSheetContent name="center" aria-describedby={undefined}>
      <SheetTitle>Panel</SheetTitle>
      <button type="button">First</button>
    </ResizableSheetContent>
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
