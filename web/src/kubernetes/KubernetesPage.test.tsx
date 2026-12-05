import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Vm, Volume } from "@/api/types";
import { KubernetesPage } from "@/kubernetes/KubernetesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, folderId, lbView, NODE, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const CL = "k8s.orbivisor.io/cluster";
const K8S_NODE = { ...NODE, status: { ...NODE.status, features: ["k8s-integration"] } };
const OLD_NODE = { ...NODE, status: { ...NODE.status, features: [] } };

function node(name: string, role: string, phase: Vm["status"]["phase"], disks: string[] = []) {
  const base = vm(name, phase);
  return {
    ...base,
    labels: {
      [CL]: "prod",
      "k8s.orbivisor.io/role": role,
      "k8s.orbivisor.io/machine": `capi/${name}`,
    },
    spec: {
      ...base.spec,
      folder: folderId("k8s"),
      disks: disks.map((volume) => ({ volume, bus: "scsi" as const })),
    },
  } satisfies Vm;
}

function pv(name: string, gib: number): Volume {
  const base = volume(name, "ceph");
  return {
    ...base,
    labels: {
      [CL]: "prod",
      "csi.orbivisor.io/pv": name,
      "csi.orbivisor.io/pvc": `apps/${name}-data`,
    },
    spec: { ...base.spec, size_bytes: gib * 1024 ** 3 },
  };
}

const VMS = [
  node("prod-cp-1", "control-plane", "running"),
  node("prod-md-1", "worker", "running", ["pvc-a"]),
  node("prod-md-2", "worker", "stopped"),
  vm("plain", "running"),
];
const PVS = [pv("pvc-a", 10), pv("pvc-b", 20)];
const LB = lbView(
  "k8s-prod-apps-web",
  { network: "t1", vip: "10.10.0.50", listeners: [{ protocol: "tcp", port: 80, members: [] }] },
  { labels: { [CL]: "prod", "k8s.orbivisor.io/service": "apps/web" } },
);

function serveLbs(items: unknown[]) {
  server.use(http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items })));
}

it("lists k8s clusters with roles, running, PV count and size, LBs and folder", async () => {
  mockLists({ vm: VMS, volume: PVS, node: [K8S_NODE], folder: [folder("k8s")] });
  serveLbs([LB]);
  const { container } = renderPage(<KubernetesPage />, { path: "/kubernetes" });
  const open = await screen.findByRole("button", { name: "Open k8s cluster prod" });
  const row = open.closest("tr")!;
  const cells = within(row)
    .getAllByRole("cell")
    .map((c) => c.textContent);
  // 끝 칸은 좁은 화면의 펼침 단추 자리
  expect(cells.slice(0, 7)).toEqual(["prod", "1", "2", "2 / 3", "2 · 30 GiB", "1", "/k8s"]);
  expect(screen.getByRole("heading", { level: 1, name: "Kubernetes" })).toBeInTheDocument();
  // VM 하나(레이블 없음)는 줄이 아니다
  expect(screen.getAllByRole("row")).toHaveLength(2);
  expect(screen.queryByText(/do not know the Kubernetes integration/)).toBeNull();
  await expectNoAxeViolations(container);
});

it("opens the wide drawer with VM, PV and LB tables and the delete guidance", async () => {
  mockLists({ vm: VMS, volume: PVS, node: [K8S_NODE], folder: [folder("k8s")] });
  serveLbs([LB]);
  const user = userEvent.setup();
  const { router } = renderPage(<KubernetesPage />, { path: "/kubernetes" });
  await user.click(await screen.findByRole("button", { name: "Open k8s cluster prod" }));
  const sheet = await screen.findByRole("dialog", { name: "k8s cluster prod" });
  expect(router.state.location.search).toBe("?cluster=prod");

  const vms = within(sheet).getByRole("table", { name: "Node VMs" });
  const vmRows = within(vms).getAllByRole("row").slice(1);
  expect(vmRows.map((r) => within(r).getAllByRole("cell")[0]!.textContent)).toEqual([
    "prod-cp-1",
    "prod-md-1",
    "prod-md-2",
  ]);
  expect(within(vmRows[0]!).getByText("Control plane")).toBeInTheDocument();
  expect(within(vmRows[1]!).getByText("Worker")).toBeInTheDocument();
  expect(within(vmRows[0]!).getByRole("link", { name: "prod-cp-1" })).toHaveAttribute(
    "href",
    "/vms/prod-cp-1",
  );

  const pvs = within(sheet).getByRole("table", { name: "Persistent volumes (PVs)" });
  const pvA = within(pvs).getByRole("link", { name: "pvc-a" }).closest("tr")!;
  expect(within(pvA).getByText("apps/pvc-a-data")).toBeInTheDocument();
  expect(within(pvA).getByText("10 GiB")).toBeInTheDocument();
  expect(within(pvA).getByRole("link", { name: "prod-md-1" })).toBeInTheDocument();

  const lbs = within(sheet).getByRole("table", { name: "Service load balancers" });
  const lbRow = within(lbs).getByRole("link", { name: "k8s-prod-apps-web" });
  expect(lbRow).toHaveAttribute("href", `/load-balancers?open=${LB.id}`);
  expect(within(lbs).getByText("apps/web")).toBeInTheDocument();
  expect(within(lbs).getByText("10.10.0.50")).toBeInTheDocument();

  expect(
    within(sheet).getByRole("heading", { name: "To delete this cluster" }),
  ).toBeInTheDocument();
  expect(within(sheet).getByText("kubectl delete cluster prod -n capi")).toBeInTheDocument();
  expect(
    within(sheet).getByRole("button", { name: "Copy the delete command" }),
  ).toBeInTheDocument();
  await expectNoAxeViolations(sheet);

  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(router.state.location.search).toBe("");
});

it("opens a cluster from the address and says when there is no such cluster", async () => {
  mockLists({ vm: VMS, volume: PVS, node: [K8S_NODE] });
  const { router } = renderPage(<KubernetesPage />, {
    path: "/kubernetes",
    url: "/kubernetes?cluster=prod",
  });
  expect(await screen.findByRole("dialog", { name: "k8s cluster prod" })).toBeInTheDocument();
  await router.navigate("/kubernetes?cluster=gone");
  expect(await screen.findByText("There is no k8s cluster gone.")).toBeInTheDocument();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("shows an empty state when no VM has the cluster label", async () => {
  mockLists({ vm: [vm("plain", "running")], node: [K8S_NODE] });
  const { container } = renderPage(<KubernetesPage />, { path: "/kubernetes" });
  expect(await screen.findByText("No k8s clusters")).toBeInTheDocument();
  expect(screen.getByText(/node VMs get the label k8s.orbivisor.io\/cluster/)).toBeInTheDocument();
  expect(screen.queryByRole("table")).toBeNull();
  await expectNoAxeViolations(container);
});

it("explains an old server that does not know the Kubernetes integration", async () => {
  mockLists({ vm: [], node: [K8S_NODE, { ...OLD_NODE, id: "n2", name: "node-b" }] });
  renderPage(<KubernetesPage />, { path: "/kubernetes" });
  expect(
    await screen.findByText("This cluster does not know the Kubernetes integration yet"),
  ).toBeInTheDocument();
  expect(screen.getByText(/Upgrade every node/)).toBeInTheDocument();
});

it("warns above the table when some nodes are older but clusters exist", async () => {
  mockLists({ vm: VMS, node: [OLD_NODE] });
  renderPage(<KubernetesPage />, { path: "/kubernetes" });
  await screen.findByRole("button", { name: "Open k8s cluster prod" });
  expect(screen.getByRole("status")).toHaveTextContent(
    "Some nodes do not know the Kubernetes integration (k8s-integration)",
  );
});

it("shows phone cards on a narrow screen", async () => {
  const matchMedia = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...matchMedia(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    mockLists({ vm: VMS, volume: PVS, node: [K8S_NODE] });
    renderPage(<KubernetesPage />, { path: "/kubernetes" });
    const open = await screen.findByRole("button", { name: "Open k8s cluster prod" });
    expect(open.closest("tr")).toBeNull();
    expect(open.closest("li")).not.toBeNull();
  } finally {
    window.matchMedia = matchMedia;
  }
});

it("waits for the load balancers before saying a cluster from the address is gone (review 1)", async () => {
  mockLists({ vm: [], node: [K8S_NODE] });
  let release = () => {};
  const gate = new Promise<void>((resolve) => (release = resolve));
  server.use(
    http.get(apiUrl("/load-balancers"), async () => {
      await gate;
      return HttpResponse.json({ revision: 1, items: [LB] });
    }),
  );
  renderPage(<KubernetesPage />, { path: "/kubernetes", url: "/kubernetes?cluster=prod" });
  // VM·볼륨은 읽었지만 LB가 아직 — 빈 상태도 "없음" 알림도 아니다
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(screen.queryByText("No k8s clusters")).toBeNull();
  release();
  const sheet = await screen.findByRole("dialog", { name: "k8s cluster prod" });
  expect(
    within(sheet).getByText(
      "No node VMs — these may be PVs and LBs left after the cluster was deleted.",
    ),
  ).toBeInTheDocument();
  expect(screen.queryByText("There is no k8s cluster prod.")).toBeNull();
});
