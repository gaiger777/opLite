import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import { DEFAULT_LAYOUT, GPU, parseLayout, withGpuCard } from "@/dashboard/layout";
import { gpuNode, gpuPool, gpuRow } from "@/gpu/use/fixtures";
import { GpuWidget } from "@/gpu/use/GpuWidget";
import { DashboardPage } from "@/pages/DashboardPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

function setup({ pools = [gpuPool("a100"), gpuPool("l40s", { mode: "vgpu" })] } = {}) {
  server.use(
    http.get(apiUrl("/gpus"), () =>
      HttpResponse.json({
        items: [
          gpuRow("n1", "0000:41:00.0", "a100", ["train"], 80),
          gpuRow("n1", "0000:42:00.0", "a100", [], 20),
        ],
      }),
    ),
    http.get(apiUrl("/gpu-pools"), () => HttpResponse.json({ revision: 1, items: pools })),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r1",
            rule_name: "hot",
            condition: "gpu_temperature",
            severity: "warning",
            since: 1,
            state: "firing",
            subject: {},
          },
          {
            rule: "r2",
            rule_name: "cpu",
            condition: "node_metric",
            severity: "warning",
            since: 1,
            state: "firing",
            subject: {},
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
}

it("shows average use, room per pool profile and GPU alerts, without axe violations", async () => {
  setup();
  const { container } = renderPage(<GpuWidget />);
  await screen.findByText("average use · 2 GPUs · 1 VMs");
  expect(container.querySelector("[data-gpu-util]")).toHaveTextContent("50 %");
  expect(screen.getByRole("meter", { name: "a100 whole GPU" })).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  expect(screen.getByRole("meter", { name: "l40s L40S-4Q" })).toHaveAttribute(
    "aria-valuenow",
    "38",
  );
  expect(screen.getByText("1 GPU alert firing")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("says when there are no pools and shows errors", async () => {
  setup({ pools: [] });
  const first = renderPage(<GpuWidget />);
  expect(await screen.findByText("No GPU pools yet.")).toBeInTheDocument();
  first.unmount();
  server.use(
    http.get(apiUrl("/gpus"), () =>
      HttpResponse.json({ code: "forbidden", message: "needs cluster.read" }, { status: 403 }),
    ),
  );
  renderPage(<GpuWidget />);
  expect(await screen.findByText(/needs cluster\.read|permission/i)).toBeInTheDocument();
});

it("puts the card on the home only when a node reports GPUs", async () => {
  const on = withGpuCard(DEFAULT_LAYOUT, true);
  expect(on.order.indexOf(GPU)).toBe(on.order.indexOf("capacity") + 1);
  expect(withGpuCard(on, false)).toEqual(DEFAULT_LAYOUT);
  expect(withGpuCard(DEFAULT_LAYOUT, false)).toBe(DEFAULT_LAYOUT);
  expect(withGpuCard(on, true)).toBe(on);
  // 저장한 배치는 GPU 카드를 지킨다(끈 것도)
  expect(parseLayout(JSON.stringify({ ...on, hidden: [GPU], v: 5 })).hidden).toContain(GPU);

  setup();
  mockLists({ node: [gpuNode("n1", "gpu-a", 2)] });
  renderPage(<DashboardPage />);
  const card = await screen.findByRole("region", { name: "GPUs" });
  expect(await within(card).findByText("average use · 2 GPUs · 1 VMs")).toBeInTheDocument();
});

it("leaves the home of a cluster without GPUs as before (no GPU requests)", async () => {
  // `/gpus`·`/gpu-pools` 처리기가 없다 — 물으면 시험이 실패한다
  mockLists({ node: [NODE] });
  renderPage(<DashboardPage />);
  await screen.findByRole("heading", { level: 1 });
  expect(screen.queryByRole("region", { name: "GPUs" })).toBeNull();
});
