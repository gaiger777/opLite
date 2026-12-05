// 계획 88-10: 쿠버네티스가 관리하는 VM·볼륨·LB의 상세 칩과 지우기 경고, 레이블 단 VM이 있을 때만 보이는 메뉴.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { useList } from "@/api/live";
import type { Vm, Volume } from "@/api/types";
import { useMenuGate } from "@/layout/menuGate";
import { GROUPS, visibleItems } from "@/layout/nav";
import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import { VolumesPage } from "@/storage/VolumesPage";
import { lbView, NODE, vm, volume } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";
import { VmBulkDialog } from "@/vms/VmBulkDialog";
import { VmDetailPage } from "@/vms/VmDetailPage";

const CL = { "k8s.orbivisor.io/cluster": "prod" };
const CHIP = "Managed by Kubernetes — prod";
const HINT = "Kubernetes may undo changes made here";

const NODE_VM: Vm = { ...vm("prod-md-1", "stopped"), labels: { ...CL } };
const PV: Volume = {
  ...volume("pvc-a", "ceph"),
  labels: { ...CL, "csi.orbivisor.io/pv": "pvc-a" },
};

it("marks a Kubernetes VM in its header and warns in the delete confirmation", async () => {
  mockLists({ vm: [NODE_VM], node: [NODE] });
  const user = userEvent.setup();
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/prod-md-1" });
  const chip = await screen.findByRole("link", { name: CHIP });
  expect(chip).toHaveAttribute("href", "/kubernetes?cluster=prod");
  expect(chip).toHaveAttribute("title", HINT);
  await user.click(screen.getByRole("button", { name: "Actions for prod-md-1" }));
  await user.click(screen.getByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByRole("note")).toHaveTextContent(
    "This VM is a node of Kubernetes cluster prod. Kubernetes may recreate it",
  );
});

it("has no chip or warning for a VM without the label", async () => {
  const plain = vm("plain", "stopped");
  mockLists({ vm: [plain], node: [NODE] });
  const user = userEvent.setup();
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/plain" });
  await user.click(await screen.findByRole("button", { name: "Actions for plain" }));
  await user.click(screen.getByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).queryByRole("note")).toBeNull();
  expect(screen.queryByText(/Managed by Kubernetes/)).toBeNull();
});

it("marks a Kubernetes volume and warns before deleting it", async () => {
  mockLists({ volume: [PV, volume("other", "local")] });
  const user = userEvent.setup();
  renderPage(<VolumesPage />);
  expect(await screen.findByRole("link", { name: CHIP })).toBeInTheDocument();
  expect(screen.getAllByRole("link", { name: CHIP })).toHaveLength(1);
  await user.click((await rowMenuItem("pvc-a", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByRole("note")).toHaveTextContent(
    "Kubernetes cluster prod uses this volume.",
  );
});

it("marks a Kubernetes service load balancer in its drawer and warns before deleting it", async () => {
  const lb = lbView(
    "k8s-prod-apps-web",
    { network: "t1", vip: "10.10.0.50", listeners: [{ protocol: "tcp", port: 80, members: [] }] },
    { labels: { ...CL } },
  );
  mockLists({ node: [NODE] });
  server.use(
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items: [lb] })),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(
    await screen.findByRole("button", { name: "Open load balancer k8s-prod-apps-web" }),
  );
  const sheet = await screen.findByRole("dialog", { name: "Load balancer k8s-prod-apps-web" });
  expect(within(sheet).getByRole("link", { name: CHIP })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click((await rowMenuItem("k8s-prod-apps-web", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByRole("note")).toHaveTextContent(
    "This is a service load balancer of Kubernetes cluster prod.",
  );
});

it("counts the Kubernetes VMs in a bulk delete", async () => {
  mockLists({ vm: [NODE_VM, vm("plain", "stopped")], node: [NODE] });
  renderPage(
    <VmBulkDialog
      action="delete"
      ids={[NODE_VM.id, vm("plain", "stopped").id]}
      onClose={() => {}}
      onStarted={() => {}}
    />,
  );
  const dialog = await screen.findByRole("dialog");
  expect(await within(dialog).findByRole("note")).toHaveTextContent(
    "1 of the selected VMs are managed by Kubernetes",
  );
});

function MenuItems() {
  const gate = useMenuGate();
  const loaded = useList("vm").data?.length;
  const vms = GROUPS.find((g) => g.id === "vms")!;
  return (
    <>
      <p data-testid="loaded">{loaded}</p>
      <p data-testid="items">
        {visibleItems(vms, gate)
          .map((i) => i.id)
          .join(" ")}
      </p>
    </>
  );
}

it("shows the menu entry only when some VM has the cluster label", async () => {
  mockLists({ vm: [vm("plain", "running")], node: [NODE] });
  const { unmount } = renderPage(<MenuItems />);
  // VM 목록을 읽은 뒤에도 없다
  await waitFor(() => expect(screen.getByTestId("loaded")).toHaveTextContent("1"));
  expect(screen.getByTestId("items")).toHaveTextContent("vms templates");
  expect(screen.getByTestId("items")).not.toHaveTextContent("kubernetes");
  unmount();

  mockLists({ vm: [vm("plain", "running"), NODE_VM], node: [NODE] });
  renderPage(<MenuItems />);
  await waitFor(() => expect(screen.getByTestId("items")).toHaveTextContent("kubernetes"));
});
