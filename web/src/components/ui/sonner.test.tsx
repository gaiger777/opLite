import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { toast } from "sonner";

import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Toaster } from "@/components/ui/sonner";
import { ThemeProvider } from "@/lib/theme";

beforeAll(() => {
  // sonner가 부르는 포인터 캡처는 jsdom에 없다
  Element.prototype.setPointerCapture ??= () => undefined;
});
afterEach(() => toast.dismiss());

// 창이 열린 동안 Radix가 창 바깥의 포인터를 막고 바깥을 누르면 창을 닫는다 — 알림은 그 바깥이 아니다
it.each([
  ["drawer", Sheet, SheetContent, SheetTitle],
  ["dialog", Dialog, DialogContent, DialogTitle],
] as const)("keeps toasts usable over an open %s without closing it", async (_, Root, Content, Title) => {
  const view = vi.fn();
  render(
    <ThemeProvider>
      <Root defaultOpen>
        <Content aria-describedby={undefined}>
          <Title>Advanced</Title>
        </Content>
      </Root>
      <Toaster />
    </ThemeProvider>,
  );
  const user = userEvent.setup();
  toast("Downloading noble", { action: { label: "View", onClick: view }, closeButton: true });
  await user.click(await screen.findByRole("button", { name: "View" }));
  expect(view).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("dialog", { name: "Advanced" })).toBeInTheDocument();
  toast("Another one", { closeButton: true, id: "other" });
  await screen.findByText("Another one");
  await user.click(screen.getAllByRole("button", { name: "Close toast" })[0]!);
  expect(screen.getByRole("dialog", { name: "Advanced" })).toBeInTheDocument();
});
