import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ActivityPage } from "@/activity/ActivityPage";
import type { AuditEntry, Task } from "@/api/types";
import type { HistoryEntry } from "@/history/api";
import { task, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

/** 그 시각의 UUIDv7(작업 시각은 id에서 읽는다) */
function v7(ago: number, tail: string): string {
  const h = (Date.now() - ago).toString(16).padStart(12, "0");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-7000-8000-${tail.padStart(12, "0")}`;
}

const START_ID = v7(60_000, "a1");
const started: Task = {
  ...task(START_ID, "vm-start", "web"),
  status: { state: "failed", error: "no memory" },
} as Task;

const change: HistoryEntry = {
  actor: { user: "bob" },
  at_ms: Date.now() - 120_000,
  id: "019a0f3c-0000-7000-8000-0000000000c1",
  kind: "vm",
  name: "web",
  op: "update",
  revision: 4,
  source: "web",
  request: "019a0f3c-0000-7000-8000-0000000000d2",
} as HistoryEntry;

const audit = (over: Partial<AuditEntry>): AuditEntry => ({
  id: "019a0f3c-0000-7000-8000-0000000000d1",
  time: Date.now() - 30_000,
  node: "node-a",
  user: "alice",
  auth: "session",
  ip: "10.0.0.5",
  method: "POST",
  path: "/auth/login",
  action: "POST /auth/login",
  status: 401,
  duration_ms: 3,
  detail: null,
  ...over,
});

function mockSources() {
  server.use(
    http.get(apiUrl("/history"), () => HttpResponse.json({ items: [change] })),
    http.get(apiUrl("/audit"), () =>
      HttpResponse.json({
        entries: [
          // 로그인 실패 — 작업·변경이 말하지 않는 요청이라 한 줄
          audit({}),
          // 작업을 시작한 요청·설정을 바꾼 요청은 그 작업·변경 줄로(따로 두지 않는다)
          audit({
            id: "019a0f3c-0000-7000-8000-0000000000d3",
            path: "/vms/web/actions/start",
            action: "POST /vms/{key}/actions/{action}",
            status: 202,
            task: START_ID,
          }),
          audit({
            id: "019a0f3c-0000-7000-8000-0000000000d2",
            path: "/vms/web",
            action: "PATCH /vms/{key}",
            status: 200,
          }),
        ],
        unreachable: [],
        disabled: [],
        truncated: false,
      }),
    ),
  );
}

it("puts tasks, changes and other requests on one timeline, newest first (plan 110-8)", async () => {
  mockLists({ task: [started], vm: [vm("web", "running")] });
  mockSources();
  renderPage(<ActivityPage />, { path: "/activity" });
  const table = await screen.findByRole("table", { name: "Timeline" });
  await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(4));
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows[0]).toHaveTextContent("Request");
  expect(rows[0]).toHaveTextContent("alice");
  expect(rows[0]).toHaveTextContent("Failed");
  expect(rows[1]).toHaveTextContent("Task");
  expect(rows[1]).toHaveTextContent("no memory");
  expect(rows[2]).toHaveTextContent("Change");
  expect(rows[2]).toHaveTextContent("bob");
});

it("filters by type and leaves requests out for non-admins", async () => {
  mockLists({ task: [started], vm: [vm("web", "running")] });
  mockSources();
  const user = userEvent.setup();
  const { router } = renderPage(<ActivityPage />, {
    path: "/activity",
    url: "/activity?kind=change",
    as: { ...ADMIN, role: "operator" },
  });
  const table = await screen.findByRole("table", { name: "Timeline" });
  await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(2));
  expect(table).toHaveTextContent("bob");
  // 기간을 바꾸면 주소에
  await user.click(screen.getByRole("radio", { name: "7 days" }));
  await waitFor(() => expect(router.state.location.search).toContain("period=7d"));
});
