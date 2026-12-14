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

const withFeature = (n: Node): Node => ({
  ...n,
  status: { ...n.status, features: [...(n.status.features ?? []), DISK_ENCRYPTION] },
});

function provider(name: string, isDefault = false) {
  return {
    id: `019a0f3c-0000-7000-8009-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 1,
    labels: {},
    spec: { kind: { builtin: {} }, kek_id: `kek-${name}`, default: isDefault },
    status: {},
  };
}

/** 빌더의 세상 + 키 공급자. 받은 만들기 요청을 `seen`에 적는다. */
function world({
  nodes = [withFeature(NODE_A), withFeature(NODE_B)],
  providers = [provider("local", true), provider("kms")],
} = {}) {
  const seen: { path: string; body?: unknown }[] = [];
  mockLists({ node: nodes, "storage-pool": [CEPH], network: [network("lan")] });
  server.use(
    http.get(apiUrl("/placement"), () => HttpResponse.json({ leader: "x", nodes: LOADS })),
    http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items: providers })),
    http.post(apiUrl("/vms"), async ({ request }) => {
      seen.push({ path: "/vms", body: await request.json() });
      return HttpResponse.json(vm("sec", "stopped"), { status: 201 });
    }),
  );
  return seen;
}

function open() {
  return renderPage(<BuilderPage />, { path: "/vms/-new", url: "/vms/-new?purpose=blank" });
}

const slot = () => screen.findByRole("button", { name: /^Encryption: / });

afterEach(() => localStorage.clear());

it("turns encryption on with the default provider preselected and sends an encrypted VM", async () => {
  const seen = world();
  open();
  const user = userEvent.setup();
  const button = await slot();
  expect(button).toHaveAccessibleName("Encryption: Off · Disks and vTPM in plain form");
  await user.click(button);
  const dialog = await screen.findByRole("dialog", { name: "Encryption" });
  await user.click(within(dialog).getByLabelText("Encrypt disks and vTPM"));
  expect(within(dialog).getByLabelText("Key provider")).toHaveValue("local");
  await user.selectOptions(within(dialog).getByLabelText("Key provider"), "kms");
  await user.keyboard("{Escape}");
  expect(await slot()).toHaveAccessibleName("Encryption: Encrypted · kms");
  await user.type(screen.getByLabelText("Name"), "sec");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  expect(seen.find((r) => r.path === "/vms")!.body).toMatchObject({
    spec: { encryption: { provider: "kms" } },
  });
});

it("disables the slot with a reason when a node lacks the feature or there is no provider", async () => {
  world({ providers: [] });
  const { unmount } = open();
  const button = await slot();
  await waitFor(() =>
    expect(button).toHaveAccessibleName("Encryption: Off · There is no key provider yet."),
  );
  expect(button).toBeDisabled();
  unmount();
  world({ nodes: [withFeature(NODE_A), NODE_B] });
  open();
  const off = await slot();
  expect(off).toHaveAccessibleName(
    "Encryption: Off · Not every node supports disk encryption yet.",
  );
  expect(off).toBeDisabled();
});

// 계획 104: "강화 VM" 스위치는 암호화 칸을 켜고 잠근다(끄면 풀림). 모든 노드가 `hardened-vm`을 알 때만 보인다.
it("turns encryption on and locks it with the hardened VM switch", async () => {
  const hardened = (n: Node): Node => {
    const w = withFeature(n);
    return {
      ...w,
      status: { ...w.status, features: [...(w.status.features ?? []), "hardened-vm"] },
    };
  };
  const seen = world({ nodes: [hardened(NODE_A), hardened(NODE_B)] });
  open();
  const user = userEvent.setup();
  const toggle = await screen.findByRole("switch", { name: "Hardened VM" });
  await user.click(toggle);
  expect(await slot()).toHaveAccessibleName("Encryption: Encrypted · local");
  await user.click(await slot());
  const dialog = await screen.findByRole("dialog", { name: "Encryption" });
  expect(within(dialog).getByLabelText("Encrypt disks and vTPM")).toBeDisabled();
  expect(
    within(dialog).getByText("The hardened VM needs encryption. Turn off hardened first."),
  ).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.type(screen.getByLabelText("Name"), "sec");
  await user.click(screen.getByRole("button", { name: "Create" }));
  await waitFor(() => expect(seen.some((r) => r.path === "/vms")).toBe(true));
  expect(seen.find((r) => r.path === "/vms")!.body).toMatchObject({
    spec: { hardened: true, firmware: "uefi", tpm: true, secure_boot: true, encryption: {} },
  });
});

it("hides the hardened VM switch until every node knows hardened VMs", async () => {
  world();
  open();
  await slot();
  expect(screen.queryByRole("switch", { name: "Hardened VM" })).not.toBeInTheDocument();
});
