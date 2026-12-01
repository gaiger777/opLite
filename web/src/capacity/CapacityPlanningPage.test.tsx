import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { CapacityPlanningPage } from "@/capacity/CapacityPlanningPage";
import { expectNoAxeViolations } from "@/test/axe";
import { FAIL_B, forecast, REPORT } from "@/test/capacity";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NODE_B = { ...NODE, id: "n2", name: "node-b" };

function setup() {
  mockLists({ node: [NODE, NODE_B], "ha-group": [{ id: "g1", name: "web" }] });
  const asked: { forecast: string[]; simulate: unknown[] } = { forecast: [], simulate: [] };
  server.use(
    http.get(apiUrl("/forecast"), ({ request }) => {
      asked.forecast.push(new URL(request.url).search);
      return HttpResponse.json(forecast());
    }),
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
    http.post(apiUrl("/simulate"), async ({ request }) => {
      asked.simulate.push(await request.json());
      return HttpResponse.json(FAIL_B);
    }),
  );
  return asked;
}

it("forecasts the cluster per resource with a chart, a table and partial answers", async () => {
  const asked = setup();
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  expect(await screen.findByRole("heading", { level: 1, name: "Capacity planning" })).toBeVisible();
  const memory = await screen.findByRole("region", { name: "Memory used" });
  expect(memory).toHaveTextContent("Full in about 20 days · Dec 21 (Dec 15 – Jan 9)");
  expect(memory).toHaveTextContent("+100 MiB/day · R² 0.97 · 28 days of data · 0 missing");
  // 차트(시험 가짜는 선 이름): 하루 값, 추세선(구간), 주의, 가득
  expect(memory).toHaveTextContent("Daily value, Trend (80% range), Warning 80%, Full");
  // 자료가 모자란 자원은 날짜 대신 "더 필요"
  expect(screen.getByRole("region", { name: "Memory allocated" })).toHaveTextContent(
    "Needs 7 more days of data",
  );
  const table = screen.getByRole("table", { name: "Forecast by resource" });
  const row = within(table).getByRole("row", { name: /vCPUs allocated/ });
  expect(row).toHaveTextContent("40 / 64 vCPU");
  expect(row).toHaveTextContent("Low confidence");
  expect(row).toHaveTextContent("Jan 10 at the earliest");
  expect(screen.getByRole("status")).toHaveTextContent("Nodes not answering: node-c");
  expect(asked.forecast).toContain("?window=28");
  await expectNoAxeViolations(container);

  // 풀로 범위를 바꾸면 사용·프로비저닝 두 자원
  await user.selectOptions(screen.getByRole("combobox", { name: "Scope" }), "pool:p2");
  expect(await screen.findByRole("region", { name: "Pool used" })).toBeVisible();
  expect(screen.getByRole("region", { name: "Pool provisioned" })).toBeVisible();
  expect(screen.queryByRole("region", { name: "Memory used" })).not.toBeInTheDocument();
  // 창 바꾸기는 다시 묻는다
  await user.selectOptions(screen.getByRole("combobox", { name: "Look back" }), "91");
  await waitFor(() => expect(asked.forecast).toContain("?window=91"));
});

it("tells a mixed-version cluster to upgrade first", async () => {
  mockLists({});
  server.use(
    http.get(apiUrl("/forecast"), () =>
      HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 }),
    ),
  );
  renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  expect(
    await screen.findByText("Upgrade every node to see capacity forecasts and HA readiness."),
  ).toBeVisible();
});

it("shows N+1 per failed node and expands one into where its VMs go", async () => {
  const asked = setup();
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=ha",
  });
  expect(await screen.findByText("N+1 short — 1 VM can't start if node-b fails")).toBeVisible();
  expect(screen.getByText("If node-b fails, 1 HA VM has nowhere to start.")).toBeVisible();
  expect(
    screen.getByText(/Memory left in the worst case \(if node-b fails\): 2 GiB/),
  ).toBeVisible();
  const table = screen.getByRole("table", { name: "Per node — if this node fails" });
  const row = (name: string) => table.querySelector<HTMLElement>(`[data-node="${name}"]`)!;
  const a = row("node-a");
  expect(a).toHaveTextContent("At risk");
  expect(a).toHaveTextContent("node-b");
  const b = row("node-b");
  expect(b).toHaveTextContent("Short");
  await user.click(within(b).getByRole("button", { name: "If node-b fails — details" }));
  const moves = await screen.findByRole("table", { name: "Where VMs go if node-b fails" });
  expect(within(moves).getByRole("row", { name: /web1/ })).toHaveTextContent(
    "node-aBreaks rules: web-spread",
  );
  expect(within(moves).getByRole("row", { name: /db1/ })).toHaveTextContent(
    "Can't startWhy: no node can run this VM",
  );
  expect(screen.getByText("1 non-HA VM stays off: scratch")).toBeVisible();
  expect(screen.getByRole("meter", { name: "node-a memory allocated After" })).toHaveAttribute(
    "aria-valuetext",
    expect.stringContaining("×1.1"),
  );
  expect(asked.simulate).toEqual([
    { steps: [{ fail: { nodes: ["node-b"] } }], readiness: false, use_load: true },
  ]);
  await expectNoAxeViolations(container);
});

it("stacks simulation steps, runs them read-only and shows the CLI file", async () => {
  const asked = setup();
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=simulate",
  });
  await user.click(await screen.findByRole("button", { name: "Add nodes" }));
  await user.click(screen.getByRole("button", { name: "Add VMs" }));
  const count = screen.getByRole("textbox", { name: "VMs" });
  await user.clear(count);
  await user.type(count, "20");
  await user.selectOptions(screen.getByRole("combobox", { name: "HA" }), "web");
  await user.click(screen.getByRole("button", { name: "Node failure" }));
  // 장애 단계는 첫 노드가 골라져 있다 — 둘째 노드로 바꾼다
  await user.click(screen.getByRole("checkbox", { name: "node-a" }));
  await user.click(screen.getByRole("checkbox", { name: "node-b" }));
  // 위로 옮기기: 장애를 VM 더하기 앞으로
  await user.click(screen.getByRole("button", { name: "Move step 3 up" }));
  expect(screen.getByRole("heading", { name: "2. Node failure — node-b" })).toBeVisible();

  await user.click(screen.getByRole("button", { name: "Show as CLI" }));
  expect(screen.getByText(/- fail: \{"nodes":\["node-b"\]\}/)).toBeVisible();

  await user.click(screen.getByRole("button", { name: "Run" }));
  expect(await screen.findByRole("heading", { name: "Result" })).toBeVisible();
  expect(asked.simulate).toEqual([
    {
      steps: [
        { add_nodes: { like: "node-a", count: 1 } },
        { fail: { nodes: ["node-b"] } },
        { add_vms: { count: 20, vcpus: 2, memory_mib: 4096, ha: { group: "web" } } },
      ],
      readiness: true,
      use_load: true,
    },
  ]);
  expect(screen.getByText("N+1 at the end")).toBeVisible();
  await expectNoAxeViolations(container);
});

it("does not run steps that are not filled in", async () => {
  const asked = setup();
  const user = userEvent.setup();
  renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=simulate",
  });
  await user.click(await screen.findByRole("button", { name: "Add VMs" }));
  await user.clear(screen.getByRole("textbox", { name: "Memory (GiB)" }));
  await user.click(screen.getByRole("button", { name: "Run" }));
  expect(screen.getByRole("alert")).toHaveTextContent("Memory must be more than 0 GiB.");
  expect(asked.simulate).toEqual([]);
});
