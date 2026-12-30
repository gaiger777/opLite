// 계획 198: 학습 경로 — 만든 것은 저절로 완료, 만들 것이 없는 단원은 읽음 표시(사용자 설정), 볼 수 없는 화면은 없다
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { LearnPage } from "@/guide/LearnPage";
import { expectNoAxeViolations } from "@/test/axe";
import { pool } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";

afterEach(() => localStorage.clear());

const contents = () => screen.getByRole("navigation", { name: "Learning contents" });
const unit = (name: string) => within(contents()).getByRole("link", { name, hidden: true });

it("opens the first unit that is not done, marks it as read and goes on", async () => {
  mockLists({});
  const user = userEvent.setup();
  const first = renderPage(<LearnPage />, { path: "/learn" });
  const lesson = await screen.findByRole("article", { name: "Dashboard" });
  expect(await within(lesson).findByRole("img", { name: /Dashboard diagram/ })).toBeVisible();
  expect(within(lesson).getByRole("link", { name: "Try it on the page" })).toHaveAttribute(
    "href",
    "/",
  );
  await expectNoAxeViolations(first.container);
  await user.click(within(lesson).getByRole("link", { name: /^Next: Nodes/ }));
  expect(await screen.findByRole("article", { name: "Nodes" })).toBeVisible();
  // 읽은 것은 사용자 설정에 남는다
  expect(localStorage.getItem(`opl.${ADMIN.user}.learn.read`)).toBe("home");
  first.unmount();
  renderPage(<LearnPage />, { path: "/learn" });
  expect(await screen.findByRole("article", { name: "Nodes" })).toBeVisible();
  expect(unit("Done Dashboard")).toBeInTheDocument();
});

it("checks off a unit from what was really made and ignores unknown read marks", async () => {
  mockLists({ "storage-pool": [{ ...pool("nas"), spec: { ...pool("nas").spec, shared: true } }] });
  localStorage.setItem(`opl.${ADMIN.user}.learn.read`, "home,not-a-unit");
  renderPage(<LearnPage />, { path: "/learn", url: "/learn?unit=networks" });
  expect(await screen.findByRole("article", { name: "Networks" })).toBeVisible();
  expect(unit("Done Dashboard")).toBeInTheDocument();
  expect(screen.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    expect.stringMatching(/^[12]$/),
  );
});

it("leaves out units of pages the user may not open", async () => {
  mockLists({});
  renderPage(<LearnPage />, { path: "/learn", as: { ...ADMIN, role: "viewer" } });
  await screen.findByRole("article");
  expect(within(contents()).queryByRole("link", { name: "AI assistant", hidden: true })).toBeNull();
  expect(unit("Dashboard")).toBeInTheDocument();
});
