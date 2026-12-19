// 계획 138-3 원인 찾기 화면: 머리(대상·증상), 점검 순서(첫 문제 펼침·상태 글자), 시간표 고르기, 전부 정상 글, 주소 없음.
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { DiagnosePage } from "@/diagnose/DiagnosePage";
import { alertKey, diagnoseHref } from "@/diagnose/link";
import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const AT = Date.UTC(2026, 11, 19, 3, 0, 0);

function diagnosis(checks: object[]) {
  return {
    target: { kind: "vm", id: "vm-1", name: "web" },
    symptom: "vm_wont_start",
    at: AT,
    window: { from: AT - 900_000, to: AT + 900_000 },
    checks,
    timeline: [
      {
        at: AT - 60_000,
        source: "config",
        level: "info",
        title_code: "config_changed",
        params: { name: "web", kind: "vm" },
      },
      {
        at: AT,
        source: "task",
        level: "error",
        title_code: "task_failed",
        params: { op: "vm-start" },
        text: "not enough memory",
        href: "/tasks?task=t1",
      },
      {
        at: AT + 1000,
        source: "log",
        level: "error",
        title_code: "log_error",
        params: { unit: "orbivisord.service", source: "orbivisord" },
        text: "qemu failed: password=••••",
      },
    ],
  };
}

const PROBLEM = [
  {
    id: "task_failure",
    title_code: "task_failure",
    state: "problem",
    detail_code: "task_failed",
    params: { op: "vm-start", code: "node_memory_short" },
    text: "not enough memory",
    href: "/tasks?task=t1",
  },
  {
    id: "qemu_log",
    title_code: "qemu_log",
    state: "unknown",
    detail_code: "vm_logs_not_available",
  },
  {
    id: "node_state",
    title_code: "node_state",
    state: "ok",
    detail_code: "node_online",
    params: { node: "node-a" },
  },
];

function mockDiagnose(body: object) {
  const asked: URLSearchParams[] = [];
  server.use(
    http.get(apiUrl("/diagnose"), ({ request }) => {
      asked.push(new URL(request.url).searchParams);
      return HttpResponse.json(body);
    }),
  );
  return asked;
}

const at = { path: "/diagnose", url: diagnoseHref("vm", "vm-1") };

it("shows checks with the first problem open and filters the timeline", async () => {
  mockLists({});
  const asked = mockDiagnose(diagnosis(PROBLEM));
  const user = userEvent.setup();
  const { container } = renderPage(<DiagnosePage />, at);
  const checks = await screen.findByRole("region", { name: "Checks" });
  expect(asked[0]!.get("kind")).toBe("vm");
  expect(asked[0]!.get("id")).toBe("vm-1");
  expect(screen.getByText(/VM web · Won't start/)).toBeInTheDocument();
  const rows = within(checks).getAllByRole("listitem");
  expect(rows[0]).toHaveTextContent("Problem");
  expect(rows[0]).toHaveTextContent("Task failure reason");
  // 첫 문제는 펼쳐져 있고 나머지는 접혀 있다
  expect(rows[0]!.querySelector("details")).toHaveAttribute("open");
  expect(rows[1]!.querySelector("details")).not.toHaveAttribute("open");
  expect(rows[1]).toHaveTextContent("Unknown");
  expect(rows[2]).toHaveTextContent("OK");
  expect(within(rows[0]!).getByRole("link", { name: "View" })).toHaveAttribute(
    "href",
    "/tasks?task=t1",
  );
  expect(screen.queryByText(/found no problem/)).toBeNull();

  const timeline = screen.getByRole("list", { name: "15 minutes around" });
  const lines = within(timeline).getAllByRole("listitem");
  // 위가 이른 것
  expect(lines.map((l) => l.textContent)).toEqual([
    expect.stringContaining("Config changed: web"),
    expect.stringContaining("Task failed"),
    expect.stringContaining("password=••••"),
  ]);
  await user.click(screen.getByRole("radio", { name: "Logs" }));
  expect(within(timeline).getAllByRole("listitem")).toHaveLength(1);
  await user.click(screen.getByRole("radio", { name: "Changes" }));
  expect(
    within(screen.getByRole("list", { name: "15 minutes around" })).getAllByRole("listitem"),
  ).toHaveLength(1);
  await expectNoAxeViolations(container);
});

it("says so when every check is fine", async () => {
  mockLists({});
  mockDiagnose(diagnosis([PROBLEM[2]!]));
  renderPage(<DiagnosePage />, at);
  expect(await screen.findByText(/automatic checks found no problem/)).toBeInTheDocument();
});

it("asks for nothing without a target", async () => {
  mockLists({});
  const asked = mockDiagnose(diagnosis(PROBLEM));
  renderPage(<DiagnosePage />, { path: "/diagnose", url: "/diagnose" });
  expect(await screen.findByText(/Nothing to diagnose/)).toBeInTheDocument();
  expect(asked).toHaveLength(0);
});

it("builds alert keys like the server", () => {
  const subject = { kind: "node", id: "n1", name: "node-a" };
  expect(alertKey({ rule: "r", subject })).toBe("r/node/n1");
  expect(alertKey({ rule: "r", subject: { ...subject, port: "eth0" } })).toBe("r/node/n1/eth0");
  expect(alertKey({ rule: "r", subject: { ...subject, component: "PSU2" } })).toBe(
    "r/node/n1/hw/PSU2",
  );
  expect(diagnoseHref("alert", "r/node/n1")).toBe("/diagnose?kind=alert&id=r%2Fnode%2Fn1");
});
