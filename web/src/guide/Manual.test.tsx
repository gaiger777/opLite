// 도움말 레이어(사용자 2026-12-31): 지금 화면의 설명에서 열리고, 본문까지 찾고, 화면을 옮기면 닫힌다
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { closeManual, ManualButton, ManualHost } from "@/guide/manualEntry";
import i18n from "@/i18n";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { act } from "react";

afterEach(() => act(closeManual));

const page = (
  <>
    <ManualButton />
    <ManualHost />
  </>
);
const contents = () => screen.getByRole("navigation", { name: "Contents" });
const units = () => within(contents()).getAllByRole("button");

it("opens at the page on screen and goes through the units in order", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { path: "/networks" });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  const dialog = await screen.findByRole("dialog", { name: "Help" });
  const lesson = await within(dialog).findByRole("article", { name: "Networks" });
  expect(await within(lesson).findByRole("img", { name: /diagram/ })).toBeVisible();
  expect(within(contents()).getByRole("button", { name: "Networks" })).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expectNoAxeViolations(dialog);
  await user.click(within(lesson).getByRole("button", { name: /^Next: / }));
  expect(within(dialog).queryByRole("article", { name: "Networks" })).not.toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Previous: Networks" }));
  expect(within(dialog).getByRole("article", { name: "Networks" })).toBeVisible();
});

it("finds a unit by the words of its explanation", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page);
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article", { name: "Dashboard" });
  const before = units().length;
  const search = screen.getByRole("searchbox", { name: "Search the help" });
  await user.type(search, "ransomware");
  expect(units().length).toBeGreaterThan(0);
  expect(units().length).toBeLessThan(before);
  await user.clear(search);
  await user.type(search, "zzzz");
  expect(within(contents()).queryAllByRole("button")).toEqual([]);
  expect(screen.getByText('No help matches "zzzz".')).toBeVisible();
});

it("starts with the user's own role: what it may do, what it may not, and whom to ask", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { as: { ...ADMIN, role: "viewer" } });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article");
  expect(within(contents()).getByText("Your role")).toBeVisible();
  await user.click(units()[0]!);
  const lesson = await screen.findByRole("article", { name: "Viewer" });
  for (const name of ["You can", "Restricted", "If you need more"]) {
    expect(within(lesson).getByRole("heading", { name })).toBeVisible();
  }
  expect(lesson).toHaveTextContent("Cannot change anything.");
});

it("closes when a link leads to a page", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page);
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article");
  await user.click(within(contents()).getByRole("button", { name: "Networks" }));
  await user.click(screen.getByRole("link", { name: "Open this page" }));
  expect(await screen.findByText("moved")).toBeVisible();
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("leaves out pages the user may not open", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { as: { ...ADMIN, role: "viewer" } });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article");
  expect(within(contents()).queryByRole("button", { name: "AI assistant" })).toBeNull();
  expect(within(contents()).getByRole("button", { name: "Dashboard" })).toBeInTheDocument();
});

it("searches only the parts of a page the user is shown", async () => {
  mockLists({});
  const user = userEvent.setup();
  renderPage(page, { as: { ...ADMIN, role: "viewer" } });
  await user.click(await screen.findByRole("button", { name: "Help" }));
  await screen.findByRole("article");
  const part = (name: string) => i18n.t(`helpInfo.networks.page.${name}`);
  const search = screen.getByRole("searchbox", { name: "Search the help" });
  const found = () => within(contents()).queryByRole("button", { name: "Networks" });
  await user.click(search);
  await user.paste(part("what").slice(0, 40));
  expect(found()).toBeInTheDocument();
  await user.clear(search);
  await user.paste(part("caution").slice(0, 40));
  expect(found()).toBeNull();
});
