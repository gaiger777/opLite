import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { CEPH, LOADS, network, NODE_A, NODE_B } from "@/test/builder";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BuilderPage } from "@/vmBuilder/BuilderPage";

const NO_NODE = "no node can run this VM (needs an online node that is not a witness ...)";

it("shows per-VM server problems as short translated text, with the detail on hover", async () => {
  mockLists({ node: [NODE_A, NODE_B], "storage-pool": [CEPH], network: [network("lan")] });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.post(apiUrl("/vm-batch-checks"), () =>
      HttpResponse.json({
        ok: false,
        problems: [],
        rows: [
          { name: "web-1", ok: true, problems: [], ips: [[]], node: "a", volumes: [] },
          {
            name: "web-2",
            ok: false,
            problems: [{ at: "placement", code: "no_node", level: "error", message: NO_NODE }],
            ips: [[]],
            volumes: [],
          },
        ],
      }),
    ),
  );
  renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  fireEvent.change(screen.getByLabelText("Count"), { target: { value: "2" } });
  await user.click(screen.getByRole("button", { name: "Create 2 VMs…" }));
  const dialog = await screen.findByRole("dialog", { name: "Create 2 VMs at once" });
  const cell = await within(dialog).findByText("No node can run it");
  expect(within(dialog).queryByText(NO_NODE)).toBeNull();
  expect(cell.closest("td")).toHaveAttribute(
    "title",
    expect.stringMatching(/^No node can run this VM\. A node must be online/),
  );
});

it("puts the values the server sends into the translated detail", async () => {
  mockLists({ node: [NODE_A, NODE_B], "storage-pool": [CEPH], network: [network("lan")] });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.post(apiUrl("/vm-batch-checks"), () =>
      HttpResponse.json({
        ok: false,
        problems: [
          {
            at: "quota",
            code: "quota_exceeded",
            level: "error",
            message: "folder /a would use 6144 of 4096 memory MiB",
            params: { dimension: "memory_mib", limit: "4096", used: "6144" },
          },
        ],
        rows: [
          {
            name: "web-1",
            ok: true,
            problems: [
              {
                at: "placement",
                code: "overcommit",
                level: "warn",
                message: "no node has room for VM ...",
                params: {
                  need_vcpus: "4",
                  need_mib: "2048",
                  node: "b",
                  left_vcpus: "2",
                  vcpus: "8",
                  left_mib: "1024",
                  total_mib: "8192",
                },
              },
            ],
            ips: [[]],
            volumes: [],
          },
          {
            name: "web-2",
            ok: false,
            problems: [
              {
                at: "placement",
                code: "no_capacity",
                level: "error",
                message: "node b has no room for 2 dedicated CPUs",
              },
            ],
            ips: [[]],
            volumes: [],
          },
        ],
      }),
    ),
  );
  renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  fireEvent.change(screen.getByLabelText("Count"), { target: { value: "2" } });
  await user.click(screen.getByRole("button", { name: "Create 2 VMs…" }));
  const dialog = await screen.findByRole("dialog", { name: "Create 2 VMs at once" });
  expect(
    await within(dialog).findByText("The folder quota would be exceeded: Memory 6 GiB of 4 GiB"),
  ).toBeInTheDocument();
  const over = within(dialog).getByText("Over the overcommit limit");
  expect(over.closest("td")).toHaveAttribute(
    "title",
    "The overcommit limits leave no node to start this VM (it needs 4 vCPUs and 2 GiB). Most room: node b with 2 of 8 vCPUs and 1 GiB of 8 GiB left. It is created, but starting it is refused.",
  );
  // 값이 없으면 코드의 문구(서버 글이 아니라)
  const full = within(dialog).getByText("Node out of resources");
  expect(full.closest("td")).toHaveAttribute(
    "title",
    "No node has enough resources (CPU, memory, dedicated CPUs, hugepages) for this VM.",
  );
});

it("words the first failure reason of a partly failed batch by its code", async () => {
  const failed = {
    id: "t1",
    name: "t1",
    revision: 2,
    labels: {},
    spec: {
      node: "a",
      op: { kind: "vm-batch-create" as const, batch: "b1", names: ["web-1", "web-2"] },
      target: "t1",
    },
    status: {
      state: "failed" as const,
      error: `1 of 2 VMs were not created (web-2): ${NO_NODE}`,
      failure: {
        code: "vm_batch_partial",
        params: {
          created: "1",
          failed: "web-2",
          total: "2",
          reason: NO_NODE,
          reason_code: "no_node",
        },
      },
    },
  };
  mockLists({
    node: [NODE_A, NODE_B],
    "storage-pool": [CEPH],
    network: [network("lan")],
    task: [failed],
  });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.post(apiUrl("/vm-batch-checks"), () =>
      HttpResponse.json({
        ok: true,
        problems: [],
        rows: ["web-1", "web-2"].map((name) => ({
          name,
          ok: true,
          problems: [],
          ips: [[]],
          node: "a",
          volumes: [],
        })),
      }),
    ),
    http.post(apiUrl("/vm-batches"), () => HttpResponse.json(failed, { status: 202 })),
  );
  renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "web");
  fireEvent.change(screen.getByLabelText("Count"), { target: { value: "2" } });
  await user.click(screen.getByRole("button", { name: "Create 2 VMs…" }));
  const dialog = await screen.findByRole("dialog", { name: "Create 2 VMs at once" });
  const create = within(dialog).getByRole("button", { name: "Create 2 VMs" });
  await expect.poll(() => create.hasAttribute("disabled")).toBe(false);
  await user.click(create);
  expect(
    await within(dialog).findByText("Some VMs were not created: web-2 — No node can run it"),
  ).toBeInTheDocument();
  expect(within(dialog).queryByText(new RegExp(NO_NODE.slice(0, 20)))).toBeNull();
});
