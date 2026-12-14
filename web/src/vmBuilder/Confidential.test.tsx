// 계획 106: VM 만들기의 고급 서랍 "보안" 카드의 기밀 VM 고르기 — 모든 노드가 `confidential-vm`을 알 때만, `ready` 노드가 있는
// 기술만 고르고, 고르면 함께 쓸 수 없는 칸을 맞추고 잠그며(끄면 풀림) 암호화를 켜 두고, 강화 VM과 함께면 TPM·Secure Boot를
// 채우지 않는다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { DISK_ENCRYPTION } from "@/encryption/model";
import { CEPH, LOADS, network, NODE_A, NODE_B } from "@/test/builder";
import { vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BuilderPage } from "@/vmBuilder/BuilderPage";
import { CONFIDENTIAL_VM } from "@/vms/confidential";

type Support = NonNullable<Node["status"]["confidential"]>["sev_snp"];
const READY: Support = { state: "ready", slots: 509 };
const NONE: Support = { state: "unsupported" };

function cvmNode(n: Node, snp: Support = READY, features = [CONFIDENTIAL_VM]): Node {
  return {
    ...n,
    status: {
      ...n.status,
      features: [...(n.status.features ?? []), DISK_ENCRYPTION, ...features],
      confidential: { sev_snp: snp, tdx: NONE },
    },
  };
}

const PROVIDER = {
  id: "019a0f3c-0000-7000-8009-000000000001",
  name: "local",
  revision: 1,
  labels: {},
  spec: { kind: { builtin: {} }, kek_id: "kek-local", default: true },
  status: {},
};

function world(nodes: Node[]) {
  const seen: { path: string; body?: unknown }[] = [];
  mockLists({ node: nodes, "storage-pool": [CEPH], network: [network("lan")] });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items: [PROVIDER] })),
    http.post(apiUrl("/vms"), async ({ request }) => {
      seen.push({ path: "/vms", body: await request.json() });
      return HttpResponse.json(vm("cvm", "stopped"), { status: 201 });
    }),
  );
  return seen;
}

function open() {
  return renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
}

async function drawer() {
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Advanced settings" }));
  return { user, drawer: await screen.findByRole("dialog", { name: "Advanced settings" }) };
}

afterEach(() => localStorage.clear());

it("hides the confidential VM choice until every node knows confidential VMs", async () => {
  world([cvmNode(NODE_A), cvmNode(NODE_B, READY, [])]);
  open();
  const { drawer: d } = await drawer();
  expect(within(d).getByRole("switch", { name: "TPM 2.0" })).toBeInTheDocument();
  expect(within(d).queryByLabelText("Confidential VM")).toBeNull();
});

it("offers only technologies with a ready node and says when there is none", async () => {
  world([cvmNode(NODE_A, NONE), cvmNode(NODE_B, { state: "disabled", reason: "no /dev/sev" })]);
  open();
  const { drawer: d } = await drawer();
  const select = within(d).getByLabelText("Confidential VM");
  expect(within(select).getByRole("option", { name: "SEV-SNP — no ready node" })).toBeDisabled();
  expect(within(select).getByRole("option", { name: "TDX — no ready node" })).toBeDisabled();
  expect(within(d).getByText(/No node can run confidential VMs yet/)).toBeInTheDocument();
});

it("fixes and locks the fields a confidential VM cannot use, turns encryption on and unlocks when off", async () => {
  const seen = world([cvmNode(NODE_A), cvmNode(NODE_B, NONE)]);
  open();
  await userEvent.setup().type(await screen.findByLabelText("Name"), "cvm");
  const { user, drawer: d } = await drawer();
  await user.click(within(d).getByRole("switch", { name: "TPM 2.0" }));
  await user.type(within(d).getByLabelText("Maximum vCPUs"), "8");
  const select = within(d).getByLabelText("Confidential VM");
  expect(within(select).getByRole("option", { name: "TDX — no ready node" })).toBeDisabled();
  await user.selectOptions(select, "sev-snp");
  expect(
    within(d).getByText("Changed for the confidential VM: TPM, vCPU hotplug limit."),
  ).toBeInTheDocument();
  expect(within(d).getByText(/It never moves live/)).toBeInTheDocument();
  const tpm = within(d).getByRole("switch", { name: "TPM 2.0" });
  expect(tpm).not.toBeChecked();
  expect(tpm).toBeDisabled();
  expect(within(d).getByRole("switch", { name: "Secure Boot" })).toBeDisabled();
  expect(within(d).getByLabelText("Maximum vCPUs")).toBeDisabled();
  expect(within(d).getByLabelText("Maximum vCPUs")).toHaveValue(null);
  expect(within(d).getByLabelText("Firmware")).toBeDisabled();
  await user.keyboard("{Escape}");
  // 그림의 보안 칸과 암호화 칸
  expect(
    screen.getByRole("button", { name: /^Firmware and security: UEFI · Confidential SEV-SNP/ }),
  ).toBeVisible();
  expect(
    await screen.findByRole("button", { name: "Encryption: Encrypted · local" }),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  const body = seen.find((r) => r.path === "/vms")!.body as { spec: Record<string, unknown> };
  expect(body.spec).toMatchObject({
    confidential: "sev-snp",
    machine: "q35",
    firmware: "uefi",
    encryption: {},
  });
  expect(body.spec).not.toHaveProperty("tpm");
  expect(body.spec.cpu).not.toHaveProperty("max_vcpus");
});

it("unlocks the fields when the confidential VM is turned off", async () => {
  world([cvmNode(NODE_A), cvmNode(NODE_B)]);
  open();
  const { user, drawer: d } = await drawer();
  await user.selectOptions(within(d).getByLabelText("Confidential VM"), "sev-snp");
  expect(within(d).getByRole("switch", { name: "TPM 2.0" })).toBeDisabled();
  await user.selectOptions(within(d).getByLabelText("Confidential VM"), "");
  expect(within(d).getByRole("switch", { name: "TPM 2.0" })).toBeEnabled();
  expect(within(d).getByLabelText("Maximum vCPUs")).toBeEnabled();
  expect(within(d).queryByText(/It never moves live/)).toBeNull();
});

it("keeps TPM and Secure Boot off for a hardened confidential VM", async () => {
  const seen = world([
    cvmNode(NODE_A, READY, [CONFIDENTIAL_VM, "hardened-vm"]),
    cvmNode(NODE_B, READY, [CONFIDENTIAL_VM, "hardened-vm"]),
  ]);
  open();
  const user = userEvent.setup();
  await user.type(await screen.findByLabelText("Name"), "hcvm");
  await user.click(await screen.findByRole("switch", { name: "Hardened VM" }));
  const { drawer: d } = await drawer();
  expect(within(d).getByRole("switch", { name: "TPM 2.0" })).toBeChecked();
  await user.selectOptions(within(d).getByLabelText("Confidential VM"), "sev-snp");
  expect(within(d).getByRole("switch", { name: "TPM 2.0" })).not.toBeChecked();
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  const body = seen.find((r) => r.path === "/vms")!.body as { spec: Record<string, unknown> };
  expect(body.spec).toMatchObject({ hardened: true, confidential: "sev-snp", encryption: {} });
  expect(body.spec).not.toHaveProperty("tpm");
  expect(body.spec).not.toHaveProperty("secure_boot");
});
