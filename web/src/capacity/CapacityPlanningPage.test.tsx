import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { SimFailure } from "@/capacity/api";
import { CapacityPlanningPage } from "@/capacity/CapacityPlanningPage";
import { gpuNode, gpuPool } from "@/gpu/use/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { FAIL_B, forecast, REPORT } from "@/test/capacity";
import { NODE } from "@/test/fixtures";
import { limits } from "@/test/overcommit";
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

  // 풀로 범위를 바꾸면 사용·디스크 할당 두 자원
  await user.selectOptions(screen.getByRole("combobox", { name: "Scope" }), "pool:p2@node-b");
  expect(await screen.findByRole("region", { name: "Pool used" })).toBeVisible();
  expect(screen.getByRole("region", { name: "Disk allocated" })).toBeVisible();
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
  expect(await screen.findByText("If node-b fails, 1 HA VM can't restart")).toBeVisible();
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
  await user.click(await screen.findByText("Advanced: chain several steps"));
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
  await user.click(await screen.findByText("Advanced: chain several steps"));
  await user.click(await screen.findByRole("button", { name: "Add VMs" }));
  await user.clear(screen.getByRole("textbox", { name: "Memory (GiB)" }));
  await user.click(screen.getByRole("button", { name: "Run" }));
  expect(screen.getByRole("alert")).toHaveTextContent("Memory must be more than 0 GiB.");
  expect(asked.simulate).toEqual([]);
});

it("keeps the forecast and the picker focus while another window loads (review 1 M1)", async () => {
  setup();
  let release: () => void = () => {};
  const held = new Promise<void>((r) => (release = r));
  server.use(
    http.get(apiUrl("/forecast"), async ({ request }) => {
      if (new URL(request.url).searchParams.get("window") === "91") await held;
      return HttpResponse.json(forecast());
    }),
  );
  const user = userEvent.setup();
  renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  expect(await screen.findByRole("region", { name: "Memory used" })).toBeVisible();
  const picker = screen.getByRole("combobox", { name: "Look back" });
  await user.selectOptions(picker, "91");
  // 앞 창의 차트는 그대로, 머리에 한 줄만 바뀐다 — 고르기는 초점을 잃지 않는다
  expect(await screen.findByText("Refreshing…")).toHaveAttribute("role", "status");
  expect(screen.getByRole("region", { name: "Memory used" })).toBeVisible();
  expect(screen.getByRole("combobox", { name: "Look back" })).toBe(picker);
  expect(picker).toHaveFocus();
  release();
  await waitFor(() => expect(screen.queryByText("Refreshing…")).not.toBeInTheDocument());
  expect(screen.getByText(/^Computed /)).toBeVisible();
});

it("retries a busy simulation and offers to try a timed-out one again (review 1 M2)", async () => {
  const asked = setup();
  let replies = [429, 503];
  server.use(
    http.post(apiUrl("/simulate"), async ({ request }) => {
      asked.simulate.push(await request.json());
      const status = replies.shift();
      if (status === 429) {
        return HttpResponse.json(
          { code: "simulation_busy", message: "2 simulations are already running" },
          { status },
        );
      }
      if (status === 503) {
        return HttpResponse.json(
          { code: "simulation_timeout", message: "the simulation took longer than 30 seconds" },
          { status },
        );
      }
      return HttpResponse.json(FAIL_B);
    }),
  );
  const user = userEvent.setup();
  renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=ha&node=node-b",
  });
  // 429는 잠시 뒤 다시 묻고, 503은 묻지 않고 쉬운 문구 + "다시 시도"
  expect(
    await screen.findByText("The simulation took too long. Try fewer steps or VMs.", undefined, {
      timeout: 4000,
    }),
  ).toBeVisible();
  expect(asked.simulate).toHaveLength(2);
  replies = [];
  await user.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByRole("table", { name: "Where VMs go if node-b fails" })).toBeVisible();
  expect(asked.simulate).toHaveLength(3);
});

it("asks again for the expanded node when the leader has a new verdict (review 1 S8)", async () => {
  const asked = setup();
  let report = REPORT;
  server.use(http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(report)));
  const { queryClient } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=ha&node=node-b",
  });
  expect(await screen.findByRole("table", { name: "Where VMs go if node-b fails" })).toBeVisible();
  expect(asked.simulate).toHaveLength(1);
  // 같은 판정을 다시 받으면 묻지 않고, 새 판정(`computed_at`)이면 다시 묻는다 — 그동안 앞 답을 그대로 보인다
  await queryClient.refetchQueries({ queryKey: ["ha", "readiness"] });
  expect(asked.simulate).toHaveLength(1);
  report = { ...REPORT, computed_at: REPORT.computed_at! + 10 };
  await queryClient.refetchQueries({ queryKey: ["ha", "readiness"] });
  await waitFor(() => expect(asked.simulate).toHaveLength(2));
  expect(screen.getByRole("table", { name: "Where VMs go if node-b fails" })).toBeVisible();
});

it("keeps focus on the moved or nearby step and announces the result (review 1 S3, S4)", async () => {
  setup();
  const user = userEvent.setup();
  renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=simulate",
  });
  await user.click(await screen.findByText("Advanced: chain several steps"));
  await user.click(await screen.findByRole("button", { name: "Add nodes" }));
  await user.click(screen.getByRole("button", { name: "Add VMs" }));
  await user.click(screen.getByRole("button", { name: "Node failure" }));
  // 셋째(장애)를 위로 → 둘째가 된 그 단계의 "위로"에 초점
  await user.click(screen.getByRole("button", { name: "Move step 3 up" }));
  expect(screen.getByRole("button", { name: "Move step 2 up" })).toHaveFocus();
  expect(screen.getByRole("heading", { name: /^2\. Node failure/ })).toBeVisible();
  // 맨 위로 닿으면 "위로"가 꺼지니 같은 단계의 "아래로"에
  await user.click(screen.getByRole("button", { name: "Move step 2 up" }));
  expect(screen.getByRole("button", { name: "Move step 1 down" })).toHaveFocus();
  expect(screen.getByRole("heading", { name: /^1\. Node failure/ })).toBeVisible();
  // 입력은 단계를 따라간다(고정 id): 장애 단계의 레이블 칸
  expect(screen.getByRole("textbox", { name: "Or by label (zone failure)" })).toBeVisible();
  // 빼면 그 자리의 다음 단계 빼기 단추에, 다 빼면 더하기 단추에
  await user.click(screen.getByRole("button", { name: "Remove step 1" }));
  expect(screen.getByRole("button", { name: "Remove step 1" })).toHaveFocus();
  await user.click(screen.getByRole("button", { name: "Remove step 2" }));
  expect(screen.getByRole("button", { name: "Remove step 1" })).toHaveFocus();
  await user.click(screen.getByRole("button", { name: "Remove step 1" }));
  expect(screen.getByRole("button", { name: "Node failure" })).toHaveFocus();

  await user.click(screen.getByRole("button", { name: "Node failure" }));
  await user.click(screen.getByRole("button", { name: "Run" }));
  await waitFor(() =>
    expect(
      within(document.querySelector<HTMLElement>("[data-sim-advanced]")!).getByRole("status"),
    ).toHaveTextContent("Results are in (1 step)."),
  );
  expect(screen.getByRole("region", { name: "Result" })).toHaveAttribute("aria-busy", "false");
});

// 계획 86-5: 예측의 할당 vCPU 기준은 설정 비율이 기본이고, 다른 비율을 "만약"으로 물어볼 수 있다(설정은 그대로)
it("says where the forecast ratio comes from and asks a what-if ratio", async () => {
  const asked = { forecast: [] as string[] };
  mockLists({ node: [NODE, NODE_B] });
  server.use(
    http.get(apiUrl("/forecast"), ({ request }) => {
      const q = new URL(request.url).searchParams;
      asked.forecast.push(new URL(request.url).search);
      const what = q.get("vcpu_ratio");
      return HttpResponse.json({
        ...forecast(),
        ratio_source: what ? "query" : "settings",
        vcpu_ratio: what ? Number(what) : 4,
        memory_ratio: 1,
      });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  const line = await screen.findByText(/Allocated vCPU basis: setting ×4\.0/);
  expect(line.closest("[data-ratio-source]")).toHaveTextContent("memory ×1.0");
  await expectNoAxeViolations(container);
  await user.selectOptions(screen.getByRole("combobox", { name: "vCPU ratio" }), "8");
  expect(await screen.findByText(/what if ×8\.0 \(the setting stays\)/)).toBeVisible();
  expect(asked.forecast.at(-1)).toBe("?window=28&vcpu_ratio=8");
  await user.selectOptions(screen.getByRole("combobox", { name: "vCPU ratio" }), "");
  expect(await screen.findByText(/setting ×4\.0/)).toBeVisible();
});

it("leaves out the ratio line for an old server", async () => {
  setup();
  renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  await screen.findByRole("region", { name: "Memory used" });
  expect(screen.queryByRole("combobox", { name: "vCPU ratio" })).not.toBeInTheDocument();
});

// 계획 86-5: 시뮬레이션·HA 대비의 받는 노드에 설정 비율의 한도, 비상 천장에도 들지 않은 VM은 쉬운 까닭
it("shows the limits after a failure and the failover ceiling reason", async () => {
  mockLists({ node: [NODE, NODE_B], "ha-group": [] });
  const fail = (FAIL_B.steps[0] as { fail: SimFailure }).fail;
  server.use(
    http.get(apiUrl("/ha/readiness"), () => HttpResponse.json(REPORT)),
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({
        ...FAIL_B,
        steps: [
          {
            fail: {
              ...fail,
              stranded: [
                {
                  ...fail.stranded[0]!,
                  reason:
                    'HA cannot find a node for this VM: no node has memory room even for a failover restart; most room: node "node-a"',
                },
              ],
              nodes_after: [
                {
                  ...fail.nodes_after[0]!,
                  limits: limits({ vcpus_committed: 40, over_cpu: true, vcpus_defined: undefined }),
                },
              ],
            },
          },
        ],
      }),
    ),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=ha",
  });
  const table = await screen.findByRole("table", { name: "Per node — if this node fails" });
  const b = table.querySelector<HTMLElement>('[data-node="node-b"]')!;
  await user.click(within(b).getByRole("button", { name: "If node-b fails — details" }));
  const moves = await screen.findByRole("table", { name: "Where VMs go if node-b fails" });
  expect(within(moves).getByRole("row", { name: /db1/ })).toHaveTextContent(
    "no room even within the failover ceiling (CPU ×16, memory the larger of the setting and ×1.0)",
  );
  const limitsLine = container.querySelector<HTMLElement>("[data-limits]")!;
  expect(limitsLine).toHaveTextContent(
    "Limit (set ratio): vCPU 40 / 32 · memory 4 GiB / 16 GiBover the limit after the failover",
  );
  await expectNoAxeViolations(container);
});

it("lists the free GPU room per pool and profile on a cluster with GPUs", async () => {
  mockLists({ node: [gpuNode("n1", "gpu-1", 2)] });
  server.use(
    http.get(apiUrl("/forecast"), () => HttpResponse.json(forecast())),
    http.get(apiUrl("/gpu-pools"), () =>
      HttpResponse.json({ items: [gpuPool("a100"), gpuPool("l40s", { mode: "vgpu" })] }),
    ),
  );
  renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  const table = await screen.findByRole("table", { name: "GPU room" });
  expect(within(table).getByRole("row", { name: /a100/ })).toHaveTextContent("a100Whole GPU1 of 2");
  expect(within(table).getByRole("row", { name: /l40s/ })).toHaveTextContent("l40sL40S-4Q5 of 8");
});

it("asks for no GPU pools on a cluster without GPUs", async () => {
  const asked: string[] = [];
  mockLists({ node: [NODE] });
  server.use(
    http.get(apiUrl("/forecast"), () => HttpResponse.json(forecast())),
    http.get(apiUrl("/gpu-pools"), () => {
      asked.push("gpu-pools");
      return HttpResponse.json({ items: [] });
    }),
  );
  renderPage(<CapacityPlanningPage />, { path: "/capacity-planning" });
  expect(await screen.findByRole("table", { name: "Forecast by resource" })).toBeVisible();
  expect(screen.queryByRole("table", { name: "GPU room" })).not.toBeInTheDocument();
  expect(asked).toEqual([]);
});

// 계획 116: 상황 카드 — 한 번 눌러 지금 값으로 돌리고, 문장으로 읽고, 바꿔 보기로 다시
it("runs a situation card with cluster values and reads the result as sentences", async () => {
  const asked = setup();
  const user = userEvent.setup();
  const { container } = renderPage(<CapacityPlanningPage />, {
    path: "/capacity-planning",
    url: "/capacity-planning?tab=simulate",
  });
  expect(await screen.findByText(/Click a situation below/)).toBeVisible();
  await user.click(await screen.findByRole("button", { name: /What if a node fails\?/ }));
  const result = await screen.findByRole("region", { name: "What happens" });
  expect(result).toHaveTextContent("If node node-b fails, 1 of 2 HA VMs start on other nodes");
  expect(asked.simulate).toEqual([
    { steps: [{ fail: { nodes: ["node-a"] } }], readiness: true, use_load: true },
  ]);
  // 번호 붙은 짧은 폼: 그 상황의 칸만
  const form = screen.getByRole("form", { name: "What if a node fails?" });
  expect(within(form).getByRole("combobox", { name: "Which node fails?" })).toHaveValue("node-a");
  // 바꿔 보기: 다른 노드로
  await user.click(within(result).getByRole("button", { name: "node-b instead" }));
  await waitFor(() => expect(asked.simulate).toHaveLength(2));
  expect(asked.simulate[1]).toMatchObject({ steps: [{ fail: { nodes: ["node-b"] } }] });
  await expectNoAxeViolations(container);
});
