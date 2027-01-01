import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ForecastWidget } from "@/capacity/ForecastWidget";
import { DrainPreview, NodeFailurePanel } from "@/capacity/NodePanels";
import { FailureResult, ReadinessBand } from "@/capacity/parts";
import { expectNoAxeViolations } from "@/test/axe";
import { forecast, READINESS, REPORT } from "@/test/capacity";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NODE_B = { ...NODE, id: "n2", name: "node-b" };

it("shows four capacity rows with when they fill up and the plain-words node failure verdict", async () => {
  server.use(
    http.get(apiUrl("/forecast"), () => HttpResponse.json(forecast())),
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
  );
  const { container } = renderPage(<ForecastWidget />);
  const card = await screen.findByRole("region", { name: "Capacity runway" });
  // CPU·메모리·가장 먼저 차는 풀(local)·실행 중 vCPU(예측이 재는 것은 켜진 VM — 홈의 "할당"은 있는 모든 VM이다)
  const meters = await within(card).findAllByRole("meter");
  expect(meters.map((m) => m.getAttribute("aria-label"))).toEqual([
    "Now CPU used",
    "Now Memory used",
    "Now Storage · local (node-b)",
    "Now Running vCPUs",
  ]);
  expect(card).toHaveTextContent("Not growing — no full date");
  expect(card).toHaveTextContent("Full in about 20 days · Dec 21 (Dec 15 – Jan 9)");
  expect(card).toHaveTextContent("Jan 10 at the earliest) · Low confidence");
  // 오른쪽 기둥의 좁은 카드 — 하루 값 차트는 용량 계획 화면에 있다
  expect(within(card).queryByRole("img")).toBeNull();
  // 쉬운 말(대시보드 2차 — "N+1이 뭔지 모르겠다"): 전문 용어 없이 무슨 일이 생기는지, ⓘ가 무엇을 재는지 말한다
  const chip = within(card).getByRole("link", { name: /^If node-b fails, 1 HA VM can't restart/ });
  expect(chip).toHaveAttribute("href", "/capacity-planning?tab=ha");
  expect(card).not.toHaveTextContent("N+1");
  expect(
    within(card).getByRole("button", { name: "Help: Node failure cover" }),
  ).toBeInTheDocument();
  expect(within(card).getByRole("link", { name: "Capacity planning →" })).toHaveAttribute(
    "href",
    "/capacity-planning",
  );
  await expectNoAxeViolations(container);
});

it("says how many more days of data a new cluster needs", async () => {
  renderPage(<ForecastWidget />);
  const card = await screen.findByRole("region", { name: "Capacity runway" });
  expect(await within(card).findAllByText("Needs 7 more days of data")).toHaveLength(3);
  // 리더가 아직 계산하지 않았으면 칩이 없다
  // (상태 띠의 타일과 같은 읽기 — 초록 "버팀"이 아니라 중립 "아직 모름")
  const ha = await waitFor(() => {
    const el = card.querySelector("[data-ha-readiness]");
    expect(el).not.toBeNull();
    return el!;
  });
  expect(ha).toHaveAttribute("data-ha-readiness", "unknown");
  expect(ha).toHaveTextContent("Not known yet");
  expect(ha.querySelector('[data-tone="success"]')).toBeNull();
});

it("asks a mixed-version cluster to upgrade instead of forecasting", async () => {
  server.use(
    http.get(apiUrl("/forecast"), () =>
      HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 }),
    ),
  );
  renderPage(<ForecastWidget />);
  expect(
    await screen.findByText("Upgrade every node to see capacity forecasts and HA readiness."),
  ).toBeVisible();
});

it("tells on the node page what happens if that node fails", async () => {
  mockLists({ node: [NODE, NODE_B] });
  server.use(http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)));
  const { container } = renderPage(<NodeFailurePanel node={NODE_B} />);
  const panel = await screen.findByRole("region", { name: "If this node fails" });
  expect(panel).toHaveTextContent("Short");
  expect(panel).toHaveTextContent("Of 3 HA VMs, 2 start elsewhere and 1 have nowhere to go.");
  expect(panel).toHaveTextContent("db1 — no node can run this VM");
  expect(
    within(panel).getByRole("link", { name: "Details in capacity planning →" }),
  ).toHaveAttribute("href", "/capacity-planning?tab=ha&node=node-b");
  await expectNoAxeViolations(container);
});

it("hides the node panel when the cluster cannot answer", async () => {
  let asked = 0;
  server.use(
    http.get(apiUrl("/ha/readiness"), () => {
      asked += 1;
      return HttpResponse.json({ code: "cluster_upgrading", message: "x" }, { status: 409 });
    }),
  );
  renderPage(<NodeFailurePanel node={NODE} />);
  await waitFor(() => expect(asked).toBe(1));
  await new Promise((r) => setTimeout(r, 20));
  expect(screen.queryByRole("region", { name: "If this node fails" })).not.toBeInTheDocument();
});

it("previews a drain with where VMs go and what stays", async () => {
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/simulate"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [
          {
            drain: {
              node: "node-a",
              moved: [{ vm: "v1", vm_name: "web1", to: "n2", to_name: "node-b" }],
              blocked: [{ vm_name: "db1", reason: "no other node can run it" }],
            },
          },
        ],
      });
    }),
  );
  renderPage(<DrainPreview node={NODE} />);
  expect(await screen.findByText("Moves 1 VM: 1 on node-b")).toBeVisible();
  expect(screen.getByText("VMs moved: web1 → node-b")).toBeVisible();
  expect(screen.getByText("db1")).toBeVisible();
  expect(bodies).toEqual([
    { steps: [{ drain: { node: "node-a" } }], readiness: false, use_load: true },
  ]);
});

it("sums a big drain per node and lists only the first 20 names (review 1 S2)", async () => {
  const moved = Array.from({ length: 25 }, (_, i) => ({
    vm: `v${i}`,
    vm_name: `vm${i}`,
    to: i < 15 ? "n2" : "n3",
    to_name: i < 15 ? "node-b" : "node-c",
  }));
  const blocked = Array.from({ length: 22 }, (_, i) => ({ vm_name: `db${i}`, reason: "pinned" }));
  server.use(
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [{ drain: { node: "node-a", moved, blocked } }],
      }),
    ),
  );
  const { container } = renderPage(<DrainPreview node={NODE} />);
  expect(await screen.findByText("Moves 25 VMs: 15 on node-b, 10 on node-c")).toBeVisible();
  const names = screen.getByText(/^VMs moved:/);
  expect(names).toHaveTextContent("vm19 → node-c, and 5 more");
  expect(names).not.toHaveTextContent("vm20");
  const left = container.querySelectorAll("[data-drain-preview] li");
  expect(left).toHaveLength(21);
  expect(left[20]).toHaveTextContent("and 2 more");
});

it("offers to try a drain preview again after a timeout (review 1 M2)", async () => {
  let fail = true;
  server.use(
    http.post(apiUrl("/simulate"), () =>
      fail
        ? HttpResponse.json(
            { code: "simulation_timeout", message: "took longer than 30 seconds" },
            { status: 503 },
          )
        : HttpResponse.json({
            revision: 1,
            scored: true,
            capacity_after: {},
            steps: [{ drain: { node: "node-a", moved: [] } }],
          }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<DrainPreview node={NODE} />);
  expect(
    await screen.findByText("The simulation took too long. Try fewer steps or VMs."),
  ).toBeVisible();
  fail = false;
  await user.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByText("No running VMs to move.")).toBeVisible();
});

it("counts VMs the caller cannot see without naming them (review 1)", async () => {
  mockLists({ node: [NODE, NODE_B] });
  const readiness = {
    ...READINESS,
    nodes: READINESS.nodes.map((n) => (n.node === "n2" ? { ...n, hidden_vms: 2 } : n)),
  };
  server.use(
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json({ ...REPORT, readiness })),
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({
        revision: 1,
        scored: true,
        capacity_after: {},
        steps: [{ drain: { node: "node-a", moved: [], hidden_vms: 3 } }],
      }),
    ),
  );
  const hiddenText = (n: number) =>
    `${n} VMs you cannot see — their names are hidden because you lack permission (they are still counted)`;
  renderPage(
    <>
      <NodeFailurePanel node={NODE_B} />
      <DrainPreview node={NODE} />
      <ReadinessBand readiness={readiness} />
      <FailureResult
        failure={{
          failed: ["node-b"],
          moves: [],
          stranded: [],
          not_ha: [],
          nodes_after: [],
          hidden_vms: 1,
        }}
      />
    </>,
  );
  const panel = await screen.findByRole("region", { name: "If this node fails" });
  expect(within(panel).getByText(hiddenText(2))).toBeVisible();
  // 판정 띠: 노드마다의 합
  expect(document.querySelector("[data-readiness]")).toHaveTextContent(hiddenText(2));
  // 비우기: 옮기는 것이 모두 볼 수 없으면 "옮길 것 없음" 대신 수만
  const drain = await screen.findByText(hiddenText(3));
  expect(drain.closest("[data-drain-preview]")).not.toHaveTextContent("No running VMs to move.");
  // 장애 결과: "옮길 HA VM 없음" 대신 수만
  expect(
    screen.getByText(
      "1 VM you cannot see — its name is hidden because you lack permission (it is still counted)",
    ),
  ).toBeVisible();
  expect(screen.queryByText("No HA VMs to move from here.")).not.toBeInTheDocument();
});

it("lists the VMs that cannot start before the ones that move", async () => {
  const uid = (n: number) => `01900000-0000-7000-8000-${String(n).padStart(12, "0")}`;
  renderPage(
    <FailureResult
      failure={{
        failed: ["node-b"],
        moves: Array.from({ length: 12 }, (_, i) => ({
          vm: uid(i),
          vm_name: `moves-${i}`,
          from: uid(91),
          from_name: "node-b",
          to: uid(90),
          to_name: "node-a",
        })),
        stranded: [
          {
            vm: uid(50),
            vm_name: "stuck",
            from: uid(91),
            from_name: "node-b",
            reason: "no node has enough free memory",
          },
        ],
        not_ha: [],
        nodes_after: [],
      }}
    />,
  );
  const rows = within(await screen.findByRole("table")).getAllByRole("row");
  expect(rows).toHaveLength(11);
  expect(rows[1]).toHaveTextContent("stuck");
});
