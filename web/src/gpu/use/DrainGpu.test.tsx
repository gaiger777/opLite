import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Vm } from "@/api/types";
import { gpuNode } from "@/gpu/use/fixtures";
import { NodesPage } from "@/nodes/NodesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const GPU_NODE = gpuNode("n1", "node-a", 2);

/** node-a에서 도는 GPU VM(정책 `policy`) */
function gpuVm(name: string, policy?: Vm["spec"]["gpu_policy"]): Vm {
  const base = vm(name, "running");
  return {
    ...base,
    revision: 3,
    spec: {
      ...base.spec,
      node: "n1",
      gpus: [{ pool: "l40s", profile: "L40S-4Q", count: 1 }],
      ...(policy && { gpu_policy: policy }),
    },
    status: { ...base.status, node: "n1" },
  };
}

function setup(vms: Vm[]) {
  mockLists({ node: [GPU_NODE, { ...NODE, id: "n2", name: "node-b" }], vm: vms });
  const puts: { key: string; ifMatch: string | null; body: { spec: Vm["spec"] } }[] = [];
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({
        name: "lab",
        ca_fingerprint: "x",
        leader: "n1",
        node: "n1",
        members: [],
      }),
    ),
    http.post(apiUrl("/simulate"), () =>
      HttpResponse.json({ code: "not_found", message: "no" }, { status: 404 }),
    ),
    http.put(apiUrl("/vms/:key"), async ({ params, request }) => {
      const body = (await request.json()) as { spec: Vm["spec"] };
      puts.push({ key: String(params.key), ifMatch: request.headers.get("If-Match"), body });
      const before = vms.find((v) => v.id === params.key)!;
      return HttpResponse.json({ ...before, revision: before.revision + 1, spec: body.spec });
    }),
  );
  return puts;
}

async function openDrain(as = ADMIN) {
  renderPage(<NodesPage />, { as });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-a" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Drain node…" }));
  return screen.findByRole("alertdialog", { name: "Drain node-a?" });
}

it("lists the GPU VMs with their policy and sets all of them in one go, without axe violations", async () => {
  const train = gpuVm("train", "block");
  const infer = gpuVm("infer");
  const puts = setup([train, infer, vm("web", "running")]);
  const dialog = await openDrain();
  const section = await within(dialog).findByRole("region", { name: "2 GPU VMs on this node" });
  expect(within(section).getByText("train").closest("li")).toHaveTextContent("Block the drain");
  expect(within(section).getByText("infer").closest("li")).toHaveTextContent(
    "Default (block the drain)",
  );
  expect(within(section).getByText("infer").closest("li")).toHaveTextContent("L40S-4Q");
  await expectNoAxeViolations(dialog);
  await userEvent.selectOptions(
    within(section).getByLabelText("Set the policy of all of them to"),
    "stop",
  );
  await userEvent.click(within(section).getByRole("button", { name: "Apply to 2 VMs" }));
  expect(await within(section).findByText("2 VMs now use: Stop the VM")).toBeInTheDocument();
  expect(puts.map((p) => [p.key, p.ifMatch, p.body.spec.gpu_policy])).toEqual([
    [infer.id, "3", "stop"],
    [train.id, "3", "stop"],
  ]);
  // 다른 칸은 그대로 보낸다
  expect(puts[0]!.body.spec.gpus).toEqual(infer.spec.gpus);
});

it("says which VM failed", async () => {
  setup([gpuVm("train")]);
  server.use(
    http.put(apiUrl("/vms/:key"), () =>
      HttpResponse.json({ code: "revision_mismatch", message: "changed" }, { status: 412 }),
    ),
  );
  const dialog = await openDrain();
  const section = await within(dialog).findByRole("region", { name: "1 GPU VM on this node" });
  await userEvent.click(within(section).getByRole("button", { name: "Apply to 1 VM" }));
  await waitFor(() => expect(within(section).getByText(/^train: /)).toBeInTheDocument());
});

it("shows no GPU section without GPU VMs", async () => {
  setup([vm("web", "running")]);
  const dialog = await openDrain();
  await vi.waitFor(() => expect(dialog).toHaveTextContent("1 running VM will be moved"));
  expect(within(dialog).queryByText(/GPU VM/)).toBeNull();
});

it("hides the controls from a user who cannot change the VMs", async () => {
  setup([gpuVm("train")]);
  // 노드는 비울 수 있지만(cluster.admin·node.maintain — 계획 101) VM 폴더의 vm.config가 없다
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["cluster.read", "cluster.admin", "system.read"],
        root_contents: ["system.read", "node.maintain"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  const dialog = await openDrain({ ...ADMIN, role: "operator" });
  const section = await within(dialog).findByRole("region", { name: "1 GPU VM on this node" });
  expect(within(section).queryByRole("button", { name: /^Apply/ })).toBeNull();
  expect(within(section).queryByLabelText("Set the policy of all of them to")).toBeNull();
});
