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
