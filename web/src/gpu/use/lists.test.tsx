import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import type { Vm } from "@/api/types";
import { gpuNode } from "@/gpu/use/fixtures";
import { NodesPage } from "@/nodes/NodesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmListPage } from "@/vms/VmListPage";

const withGpus = (v: Vm, gpus: NonNullable<Vm["spec"]["gpus"]>): Vm => ({
  ...v,
  spec: { ...v.spec, gpus },
});

function cluster() {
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
  );
}

it("adds a GPU column to the VM list only when a VM has GPUs, from the list data", async () => {
  cluster();
  mockLists({
    node: [NODE],
    vm: [
      withGpus(vm("train", "stopped"), [{ pool: "a100", count: 2 }]),
      withGpus(vm("infer", "stopped"), [{ pool: "l40s", profile: "L40S-4Q", count: 1 }]),
      vm("web", "stopped"),
    ],
  });
  const { container } = renderPage(<VmListPage />);
  const table = await screen.findByRole("table", { name: "Virtual machines" });
  await within(table).findByText("train");
  expect(within(table).getByRole("columnheader", { name: /^GPU/ })).toBeInTheDocument();
  const row = (name: string) => within(table).getByText(name).closest("tr")!;
  expect(row("train")).toHaveTextContent("2× a100");
  expect(row("infer")).toHaveTextContent("L40S-4Q");
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("says the GPUs on the phone VM card", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    cluster();
    mockLists({
      node: [NODE],
      vm: [withGpus(vm("train", "stopped"), [{ pool: "a100", count: 2 }]), vm("web", "stopped")],
    });
    renderPage(<VmListPage />);
    const list = await screen.findByRole("list", { name: "Virtual machines" });
    await within(list).findByRole("link", { name: "train" });
    const card = (name: string) =>
      within(list)
        .getAllByRole("listitem")
        .find((c) => within(c).queryByRole("link", { name }))!;
    expect(card("train")).toHaveTextContent("GPU 2× a100");
    expect(card("web")).not.toHaveTextContent("GPU");
  } finally {
    window.matchMedia = original;
  }
});

it("keeps the VM list as before without GPU VMs", async () => {
  cluster();
  mockLists({ node: [NODE], vm: [vm("web", "stopped")] });
  renderPage(<VmListPage />);
  const table = await screen.findByRole("table", { name: "Virtual machines" });
  await within(table).findByText("web");
  expect(within(table).queryByRole("columnheader", { name: /^GPU/ })).toBeNull();
});

it("shows a GPU chip column on the node list only when a node reports GPUs", async () => {
  cluster();
  mockLists({
    node: [gpuNode("n1", "node-a", 2, { mig: true }), { ...NODE, id: "n2", name: "node-b" }],
  });
  const first = renderPage(<NodesPage />);
  const table = await screen.findByRole("table", { name: "Nodes" });
  const a = (await within(table).findByText("node-a")).closest("tr")!;
  expect(within(table).getByRole("columnheader", { name: /^GPU/ })).toBeInTheDocument();
  expect(within(a).getByText("2× A100 80GB · MIG")).toBeInTheDocument();
  await expectNoAxeViolations(first.container, { disable: ["region"] });
  first.unmount();
  mockLists({ node: [NODE] });
  renderPage(<NodesPage />);
  const plain = await screen.findByRole("table", { name: "Nodes" });
  await within(plain).findByText("node-a");
  expect(within(plain).queryByRole("columnheader", { name: /^GPU/ })).toBeNull();
});
