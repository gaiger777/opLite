// 계획 94-8a 노드 그룹 화면: 목록(멤버·조건·아끼기·VM 수·GPU 합), 빈 상태·오류, 권한 없는 쓰기 단추 숨김, 만들기 보내기 꼴,
// 지우기 409 `node_group_in_use`.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { GPU_NODE, GPU_NODE_B, nodeGroup } from "@/gpu/testFixtures";
import { NodeGroupsPage } from "@/nodeGroups/NodeGroupsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const VIEWER = { ...ADMIN, name: "view", role: "viewer" as const };
const GPUS = nodeGroup(
  "gpu-nodes",
  { auto_gpu: {}, reserve: { for: "gpu", mode: "soft", weight: 80 }, description: "GPU hosts" },
  ["node-a", "node-b"],
);
const RACK = nodeGroup("rack-a", { selector: "rack=a", nodes: ["node-a"] }, ["node-a"]);

function mockGroups(items = [GPUS, RACK]) {
  mockLists({
    node: [GPU_NODE, GPU_NODE_B],
    vm: [vm("train", "running"), vm("idle", "stopped")],
  });
  server.use(
    http.get(apiUrl("/node-groups"), () => HttpResponse.json({ revision: 1, items })),
    http.get(apiUrl("/gpu-pools"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
}

function cells(table: HTMLElement, name: string) {
  const headers = within(table).getAllByRole("columnheader");
  const row = within(table).getByText(name).closest("tr")!;
  return (header: string) =>
    within(row).getAllByRole("cell")[headers.findIndex((h) => h.textContent === header)];
}

it("lists groups with members, membership, reserve, VMs and GPUs", async () => {
  mockGroups();
  const { container } = renderPage(<NodeGroupsPage />, { path: "/node-groups" });
  const table = await screen.findByRole("table", { name: "Node groups" });
  await within(table).findByText("gpu-nodes");
  const gpu = cells(table, "gpu-nodes");
  expect(gpu("Members")).toHaveTextContent("node-a, node-b");
  expect(gpu("Membership")).toHaveTextContent("Nodes with a GPU");
  expect(gpu("Reserved for")).toHaveTextContent("GPU VMs (soft, penalty 80)");
  // 켜진 VM 하나가 node-a(n1)에, GPU는 A100 두 장 + L40S 한 장
  await waitFor(() => expect(gpu("VMs")).toHaveTextContent("1"));
  expect(gpu("GPUs")).toHaveTextContent("3");
  const rack = cells(table, "rack-a");
  expect(rack("Membership")).toHaveTextContent("rack=a1 node by hand");
  expect(rack("GPUs")).toHaveTextContent("2");
  await expectNoAxeViolations(container);
});

it("shows an empty state", async () => {
  mockGroups([]);
  renderPage(<NodeGroupsPage />, { path: "/node-groups" });
  expect(await screen.findByText("No node groups")).toBeInTheDocument();
});

it("shows the server error", async () => {
  mockGroups();
  server.use(
    http.get(apiUrl("/node-groups"), () =>
      HttpResponse.json({ code: "forbidden", message: "permission denied" }, { status: 403 }),
    ),
  );
  renderPage(<NodeGroupsPage />, { path: "/node-groups" });
  expect(await screen.findByText(/permission/i)).toBeInTheDocument();
});

it("hides write buttons without cluster.admin", async () => {
  mockGroups();
  renderPage(<NodeGroupsPage />, { path: "/node-groups", as: VIEWER });
  await screen.findByText("gpu-nodes");
  expect(screen.queryByRole("button", { name: "Create node group" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Actions for/ })).not.toBeInTheDocument();
});

it("creates a group from picked nodes, a label and a hard reserve", async () => {
  const user = userEvent.setup();
  mockGroups();
  let body: unknown;
  server.use(
    http.post(apiUrl("/node-groups"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  renderPage(<NodeGroupsPage />, { path: "/node-groups" });
  await user.click(await screen.findByRole("button", { name: "Create node group" }));
  const dialog = await screen.findByRole("dialog", { name: "Create node group" });
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(
    await within(dialog).findByText("Pick nodes, enter a label or turn on GPU nodes."),
  ).toBeInTheDocument();
  await user.type(within(dialog).getByLabelText("Name"), "ml");
  await user.click(within(dialog).getByRole("checkbox", { name: "node-b" }));
  await user.type(within(dialog).getByLabelText("Node label"), "team");
  await user.selectOptions(within(dialog).getByLabelText("Reserve nodes for"), "VMs with a label");
  await user.type(within(dialog).getByLabelText("VM label"), "team=ml");
  await user.selectOptions(within(dialog).getByLabelText("Strictness"), "Hard");
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  expect(await within(dialog).findByText("Write key=value.")).toBeInTheDocument();
  await user.type(within(dialog).getByLabelText("Node label"), "=ml");
  await user.click(within(dialog).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(body).toEqual({
    name: "ml",
    spec: {
      nodes: ["node-b"],
      selector: "team=ml",
      reserve: { for: { labels: "team=ml" }, mode: "hard", weight: 80 },
    },
  });
});

it("names what still uses a group when it cannot be deleted", async () => {
  const user = userEvent.setup();
  mockGroups();
  server.use(
    http.delete(apiUrl("/node-groups/group-gpu-nodes"), () =>
      HttpResponse.json(
        {
          code: "node_group_in_use",
          message: "x",
          details: { users: ["vm/train", "gpu_pool/a100"] },
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<NodeGroupsPage />, { path: "/node-groups" });
  await screen.findByText("gpu-nodes");
  await user.click(screen.getByRole("button", { name: "Actions for gpu-nodes" }));
  await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Delete node group gpu-nodes?" });
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(
    await within(dialog).findByText(
      "The group is still used by VM train, GPU pool a100. Remove those references first.",
    ),
  ).toBeInTheDocument();
});
