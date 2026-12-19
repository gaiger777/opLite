// 홈 "지난 24시간"의 창 고르기(계획 115): 서버가 그 앞 로그인 때를 알려 주면 "24시간 | 접속 이후"를 고르고, 고른 것을 기억한다.
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { Recent24h } from "@/dashboard/Recent24h";
import { task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const HOUR = 60 * 60 * 1000;

/** `ago` 전에 만든 작업의 UUIDv7 id */
function idAgo(ago: number, n: number): string {
  const hex = (Date.now() - ago).toString(16).padStart(12, "0");
  return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${n.toString(16).padStart(12, "0")}`;
}

function failed(ago: number, n: number, target: string) {
  const t = task(idAgo(ago, n), "vm-start", target);
  return { ...t, status: { ...t.status, state: "failed" as const, error: "boom" } };
}

function setup(previousHoursAgo?: number) {
  window.localStorage.clear();
  const since: string[] = [];
  mockLists({ task: [failed(30 * HOUR, 1, "old-vm"), failed(2 * HOUR, 2, "new-vm")] });
  server.use(
    http.get(apiUrl("/alerts/history"), ({ request }) => {
      since.push(new URL(request.url).searchParams.get("since") ?? "");
      return HttpResponse.json({ records: [], truncated: false, unreachable: [], unsupported: [] });
    }),
  );
  const as =
    previousHoursAgo === undefined
      ? ADMIN
      : {
          ...ADMIN,
          previous_login_at: Math.floor((Date.now() - previousHoursAgo * HOUR) / 1000),
        };
  renderPage(<Recent24h />, { as });
  return { since };
}

it("has no period choice when the server does not know the previous login", async () => {
  setup();
  const card = await screen.findByRole("region", { name: "Last 24 hours" });
  await within(card).findByRole("link", { name: /new-vm/ });
  expect(within(card).queryByRole("group", { name: "Period" })).not.toBeInTheDocument();
  expect(within(card).queryByRole("link", { name: /old-vm/ })).not.toBeInTheDocument();
});

it("shows what happened since the login before this one and remembers the choice", async () => {
  const user = userEvent.setup();
  const { since } = setup(40);
  const card = await screen.findByRole("region", { name: "Last 24 hours" });
  await within(card).findByRole("link", { name: /new-vm/ });
  expect(within(card).queryByRole("link", { name: /old-vm/ })).not.toBeInTheDocument();

  await user.click(within(card).getByRole("radio", { name: "Since login" }));
  const login = await screen.findByRole("region", { name: "Since last login" });
  expect(await within(login).findByRole("link", { name: /old-vm/ })).toBeInTheDocument();
  expect(within(login).getByRole("link", { name: /new-vm/ })).toBeInTheDocument();
  // 하루보다 오래 전 접속이라 알림 기록은 7일, 활동도 7일
  expect(Number(since.at(-1))).toBeLessThan(Date.now() - 6 * 24 * HOUR);
  expect(within(login).getByRole("link", { name: "All activity" })).toHaveAttribute(
    "href",
    "/activity?period=7d",
  );
  expect(window.localStorage.getItem(`opl.${ADMIN.user}.home.recent.since`)).toBe("login");
});

it("starts with the remembered choice", async () => {
  setup(40);
  window.localStorage.setItem(`opl.${ADMIN.user}.home.recent.since`, "login");
  const card = await screen.findByRole("region", { name: "Since last login" });
  expect(await within(card).findByRole("link", { name: /old-vm/ })).toBeInTheDocument();
  expect(within(card).getByRole("radio", { name: "Since login" })).toBeChecked();
});
