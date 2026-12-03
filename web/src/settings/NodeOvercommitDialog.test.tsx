import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { expectNoAxeViolations } from "@/test/axe";
import { history, NODE_FIELDS } from "@/test/fixtures";
import { limits, OC_NODE_A, OC_NODE_B, PREVIEW } from "@/test/overcommit";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const at = { path: "/nodes/:name", url: "/nodes/node-b" };

function settings(overcommit?: object) {
  return {
    id: "00000000-0000-0000-0000-000000000000",
    name: "cluster",
    revision: 5,
    labels: {},
    spec: { ...(overcommit && { overcommit }) },
    status: {},
  };
}

function setup(overcommit?: object) {
  const sent: { patches: unknown[]; ifMatch: (string | null)[]; previews: unknown[] } = {
    patches: [],
    ifMatch: [],
    previews: [],
  };
  mockLists({ node: [OC_NODE_A, OC_NODE_B], vm: [] });
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings(overcommit))),
    http.post(apiUrl("/overcommit/preview"), async ({ request }) => {
      sent.previews.push(await request.json());
      return HttpResponse.json({
        ...PREVIEW,
        over: [],
        nodes: [
          {
            id: "n2",
            node: "node-b",
            online: true,
            before: limits({ cpu_pct: 800, vcpus_allocatable: 64, source: "node" }),
            after: limits({ cpu_pct: 600, vcpus_allocatable: 48, source: "node" }),
          },
        ],
      });
    }),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      sent.ifMatch.push(request.headers.get("If-Match"));
      sent.patches.push(await request.json());
      return HttpResponse.json(settings(overcommit));
    }),
  );
  return sent;
}

async function openDialog() {
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Node ratios" }));
  return screen.findByRole("dialog", { name: "Node ratios — node-b" });
}

it("sends only this node's override and previews it", async () => {
  const sent = setup({ cpu_pct: 400, memory_pct: 100, nodes: { n2: { cpu_pct: 800 } } });
  renderPage(<NodeDetailPage />, at);
  const dialog = await openDialog();
  expect(dialog).toHaveTextContent("instead of the cluster's (CPU ×4.0, memory ×1.0)");
  const cpu = within(dialog).getByRole("spinbutton", { name: "CPU ratio" });
  expect(cpu).toHaveValue(8);
  const memory = within(dialog).getByRole("spinbutton", { name: "Memory ratio" });
  expect(memory).toHaveValue(null);
  expect(memory).toHaveAttribute("placeholder", "Cluster value ×1.0");
  await userEvent.clear(cpu);
  await userEvent.type(cpu, "6");
  expect(
    await within(dialog).findByText(
      "Allocatable on this node: vCPUs 64 → 48 · memory 16 GiB → 16 GiB",
    ),
  ).toBeInTheDocument();
  expect(sent.previews).toEqual([{ nodes: { n2: { cpu_pct: 600 } } }]);
  await expectNoAxeViolations(dialog);
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved the node ratios of node-b.")).toBeInTheDocument();
  expect(sent.ifMatch).toEqual(["5"]);
  // 이 노드의 덮어쓰기만(빈 칸은 null — 클러스터 값), 클러스터 값·다른 노드는 보내지 않는다
  expect(sent.patches).toEqual([
    { overcommit: { nodes: { n2: { cpu_pct: 600, memory_pct: null } } } },
  ]);
});

it("resets the node to the cluster values with nulls", async () => {
  const sent = setup({ cpu_pct: 400, memory_pct: 100, nodes: { n2: { cpu_pct: 800 } } });
  renderPage(<NodeDetailPage />, at);
  const dialog = await openDialog();
  await userEvent.click(within(dialog).getByRole("button", { name: "Use cluster values" }));
  expect(within(dialog).getByRole("spinbutton", { name: "CPU ratio" })).toHaveValue(null);
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await vi.waitFor(() =>
    expect(sent.patches).toEqual([
      { overcommit: { nodes: { n2: { cpu_pct: null, memory_pct: null } } } },
    ]),
  );
});

it("asks for the memory risk before a node goes above ×1.0", async () => {
  const sent = setup({ cpu_pct: 400, memory_pct: 100 });
  renderPage(<NodeDetailPage />, at);
  const dialog = await openDialog();
  await userEvent.type(within(dialog).getByRole("spinbutton", { name: "Memory ratio" }), "1.2");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "Memory above ×1.0 needs the risk acknowledged before saving.",
  );
  expect(sent.patches).toEqual([]);
  await userEvent.click(
    within(dialog).getByRole("checkbox", {
      name: "I understand the risk and apply it (up to ×1.2)",
    }),
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await vi.waitFor(() =>
    expect(sent.patches).toEqual([
      {
        overcommit: { nodes: { n2: { cpu_pct: null, memory_pct: 120 } } },
        acknowledge_memory_risk: true,
      },
    ]),
  );
});

// 리뷰 M4: 확인한 뒤 메모리 배율을 바꾸면 확인 체크가 풀린다.
it("asks for the memory risk again after the node's memory ratio changes", async () => {
  const sent = setup({ cpu_pct: 400, memory_pct: 100 });
  renderPage(<NodeDetailPage />, at);
  const dialog = await openDialog();
  const memory = within(dialog).getByRole("spinbutton", { name: "Memory ratio" });
  await userEvent.type(memory, "1.2");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await userEvent.click(
    within(dialog).getByRole("checkbox", {
      name: "I understand the risk and apply it (up to ×1.2)",
    }),
  );
  await userEvent.clear(memory);
  await userEvent.type(memory, "1.4");
  expect(
    within(dialog).getByRole("checkbox", {
      name: "I understand the risk and apply it (up to ×1.4)",
    }),
  ).not.toBeChecked();
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(sent.patches).toEqual([]);
});

it("cannot set node ratios while the cluster limit is off", async () => {
  setup();
  renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  const item = await screen.findByRole("menuitem", { name: /Node ratios/ });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveTextContent("Turn on the overcommit limit in Settings › General first.");
});
