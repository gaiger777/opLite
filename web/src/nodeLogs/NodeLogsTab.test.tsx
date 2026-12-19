// 계획 138-1 노드 상세 "로그" 탭: 줄·수준 글자, 출처·수준 바꾸면 다시 묻기, 빈 상태, 따라 보기(`after_cursor`), 더 앞 보기,
// 관리자가 아니면 탭이 없다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { FOLLOW_MS } from "@/nodeLogs/NodeLogsTab";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const at = { path: "/nodes/:name", url: "/nodes/node-a?tab=logs" };

const LINES = [
  {
    at: Date.UTC(2026, 11, 19, 3, 0, 2),
    level: "error",
    unit: "orbivisord.service",
    pid: 7,
    message: "VM web failed to start: token=••••",
    cursor: "c2",
  },
  {
    at: Date.UTC(2026, 11, 19, 3, 0, 1),
    level: "warning",
    unit: "orbivisord.service",
    message: "slow disk",
    cursor: "c1",
  },
];

function mockLogs(pages: (q: URLSearchParams) => object) {
  const asked: URLSearchParams[] = [];
  server.use(
    http.get(apiUrl("/nodes/:key/logs/sources"), () =>
      HttpResponse.json({
        node: "node-a",
        sources: [
          { id: "orbivisord", available: true },
          { id: "kernel", available: true },
          { id: "network", available: false },
          { id: "storage", available: false },
          { id: "ceph", available: false },
          { id: "system", available: true },
        ],
      }),
    ),
    http.get(apiUrl("/nodes/:key/logs"), ({ request }) => {
      const q = new URL(request.url).searchParams;
      asked.push(q);
      return HttpResponse.json(pages(q));
    }),
  );
  return asked;
}

it("shows lines with level words and asks again when the source or level changes", async () => {
  mockLists({ node: [NODE], vm: [] });
  const asked = mockLogs(() => ({ lines: LINES, cursor: "c1", more: false }));
  const user = userEvent.setup();
  const { container } = renderPage(<NodeDetailPage />, at);
  const list = await screen.findByRole("list", { name: "Log lines" });
  const rows = within(list).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("Error");
  expect(rows[0]).toHaveTextContent("orbivisord.service");
  expect(rows[0]).toHaveTextContent("VM web failed to start: token=••••");
  expect(rows[1]).toHaveTextContent("Warning");
  // 기본: Orbivisor 출처, 주의 이상, 지난 1시간
  expect(asked[0]!.get("source")).toBe("orbivisord");
  expect(asked[0]!.get("level")).toBe("warning");
  const since = Number(asked[0]!.get("since"));
  expect(Date.now() - since).toBeGreaterThanOrEqual(3_600_000 - 1000);
  expect(asked[0]!.has("after_cursor")).toBe(false);
  // 없는 출처는 흐리게(고를 수는 있다)
  expect(screen.getByRole("radio", { name: "Network" })).toHaveClass("opacity-60");
  await user.click(screen.getByRole("radio", { name: "Kernel" }));
  await waitFor(() => expect(asked.at(-1)!.get("source")).toBe("kernel"));
  await user.click(screen.getByRole("radio", { name: "Errors" }));
  await waitFor(() => expect(asked.at(-1)!.get("level")).toBe("error"));
  // 줄을 누르면 글 전체와 복사
  const again = await screen.findByRole("list", { name: "Log lines" });
  await user.click(within(again).getAllByRole("button", { expanded: false })[0]!);
  expect(await screen.findByRole("button", { name: "Copy text" })).toBeInTheDocument();
  expect(screen.getByText("PID 7")).toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("says when there are no lines and searches by plain text", async () => {
  mockLists({ node: [NODE], vm: [] });
  const asked = mockLogs(() => ({ lines: [], more: false }));
  const user = userEvent.setup();
  renderPage(<NodeDetailPage />, at);
  expect(
    await screen.findByText("No logs at this level or above in this time."),
  ).toBeInTheDocument();
  await user.type(screen.getByRole("searchbox", { name: "Search" }), "disk full{Enter}");
  await waitFor(() => expect(asked.at(-1)!.get("search")).toBe("disk full"));
});

it("does not read again every tick while following with no lines yet", async () => {
  mockLists({ node: [NODE], vm: [] });
  const asked = mockLogs(() => ({ lines: [], more: false }));
  const user = userEvent.setup();
  renderPage(<NodeDetailPage />, at);
  await screen.findByText("No logs at this level or above in this time.");
  await user.click(screen.getByRole("switch", { name: "Follow" }));
  // 처음 읽기는 감사에 적힌다 — 2초 틱마다 다시 묻지 않는다(30초마다).
  await new Promise((r) => setTimeout(r, FOLLOW_MS + 500));
  expect(asked).toHaveLength(1);
});

it("opens a diagnose timeline link at its source and time, then goes back to now", async () => {
  mockLists({ node: [NODE], vm: [] });
  const asked = mockLogs(() => ({ lines: LINES, cursor: "c1", more: false }));
  const user = userEvent.setup();
  const when = Date.UTC(2026, 11, 19, 3, 0, 2);
  renderPage(<NodeDetailPage />, {
    ...at,
    url: `/nodes/node-a?tab=logs&source=kernel&until=${when}`,
  });
  await screen.findByRole("list", { name: "Log lines" });
  // 그 출처의 그 시각 무렵: 1시간 앞부터 1분 뒤까지
  expect(asked[0]!.get("source")).toBe("kernel");
  expect(Number(asked[0]!.get("until"))).toBe(when + 60_000);
  expect(Number(asked[0]!.get("since"))).toBe(when - 3_600_000);
  expect(screen.getByRole("radio", { name: "Kernel" })).toHaveAttribute("data-state", "on");
  expect(screen.getByText(/Showing logs around/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Show latest" }));
  await waitFor(() => expect(asked.at(-1)!.has("until")).toBe(false));
  expect(asked.at(-1)!.get("source")).toBe("kernel");
  expect(screen.queryByText(/Showing logs around/)).not.toBeInTheDocument();
});

it("shows earlier lines and follows new ones after the newest cursor", async () => {
  mockLists({ node: [NODE], vm: [] });
  const asked = mockLogs((q) => {
    if (q.get("before_cursor") === "c1") {
      return {
        lines: [{ ...LINES[1], message: "older line", cursor: "c0" }],
        cursor: "c0",
        more: false,
      };
    }
    if (q.get("after_cursor") === "c2") {
      return {
        lines: [{ ...LINES[0], message: "newer line", cursor: "c3" }],
        cursor: "c3",
        more: false,
      };
    }
    return { lines: LINES, cursor: "c1", more: true };
  });
  const user = userEvent.setup();
  renderPage(<NodeDetailPage />, at);
  await screen.findByRole("list", { name: "Log lines" });
  await user.click(screen.getByRole("button", { name: "Show earlier" }));
  expect(await screen.findByText("older line")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Show earlier" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("switch", { name: "Follow" }));
  expect(await screen.findByText("newer line", {}, { timeout: 4000 })).toBeInTheDocument();
  const rows = within(screen.getByRole("list", { name: "Log lines" })).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("newer line");
  expect(rows.at(-1)).toHaveTextContent("older line");
  expect(asked.some((q) => q.get("after_cursor") === "c2")).toBe(true);
});

it("has no logs tab for users who cannot change node settings", async () => {
  mockLists({ node: [NODE], vm: [] });
  renderPage(<NodeDetailPage />, { ...at, as: { ...ADMIN, role: "viewer" } });
  await screen.findByRole("tab", { name: "Hardware" });
  expect(screen.queryByRole("tab", { name: "Logs" })).not.toBeInTheDocument();
});
