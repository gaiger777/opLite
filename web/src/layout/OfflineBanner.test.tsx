import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { LiveStatus } from "@/api/LiveProvider";
import { AppLayout } from "@/layout/AppLayout";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

let status: LiveStatus = "offline";
vi.mock("@/api/LiveProvider", () => ({ useLiveStatus: () => status }));

beforeEach(() =>
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
  ),
);

it("says what happened and offers a refresh while the live connection is down", async () => {
  status = "offline";
  renderPage(<AppLayout />, { path: "*", url: "/vms" });
  const button = await screen.findByRole("button", { name: "Refresh" });
  const banner = button.closest("[data-offline-banner]");
  expect(banner).not.toBeNull();
  // 왜 떴는지 말하되 "다시 연결하는 중"처럼 연결되고 있다고 하지는 않는다
  expect(banner).toHaveTextContent(/may be out of date/);
  expect(banner).not.toHaveTextContent(/reconnecting/i);
  // 머리줄의 상태(role=status)가 읽어 주므로 띠는 역할이 없다.
  expect(banner).not.toHaveAttribute("role");
});

it("reloads the page from the banner", async () => {
  status = "offline";
  const reload = vi.fn();
  vi.stubGlobal("location", { ...window.location, reload });
  renderPage(<AppLayout />, { path: "*", url: "/vms" });
  await userEvent.click(await screen.findByRole("button", { name: "Refresh" }));
  expect(reload).toHaveBeenCalledOnce();
  vi.unstubAllGlobals();
});

it("has no banner while live", async () => {
  status = "live";
  renderPage(<AppLayout />, { path: "*", url: "/vms" });
  expect(await screen.findByRole("navigation", { name: "Main" })).toBeInTheDocument();
  expect(document.querySelector("[data-offline-banner]")).toBeNull();
});

// 머리줄의 연결 상태는 화면 읽기에만 있다 — 끊김은 띠의 새로고침 단추로 보인다
it("keeps the header connection status for screen readers only", async () => {
  status = "live";
  const { unmount } = renderPage(<AppLayout />, { path: "*", url: "/vms" });
  await screen.findByRole("navigation", { name: "Main" });
  const live = screen.getByRole("banner").querySelector<HTMLElement>("[data-live]")!;
  expect(live).toHaveAttribute("role", "status");
  // 화면 읽기에는 남고(이어졌을 때 한 번 읽는다) 눈에는 없다
  expect(live).toHaveTextContent("Live");
  expect(live.firstElementChild).toHaveClass("sr-only");
  expect(live.querySelector(".rounded-full")).toBeNull();
  unmount();

  status = "offline";
  renderPage(<AppLayout />, { path: "*", url: "/vms" });
  await screen.findByRole("navigation", { name: "Main" });
  const lost = screen.getByRole("banner").querySelector<HTMLElement>("[data-live]")!;
  expect(lost).toHaveTextContent("Live connection lost");
  expect(lost.firstElementChild).toHaveClass("sr-only");
  expect(lost.querySelector(".rounded-full")).toBeNull();
});
