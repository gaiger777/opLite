// 컨테이너(계획 175)의 상세·편집 화면: VM의 부품을 고치는 칸을 내지 않는다.
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { memoryReason } from "@/backups/create/SnapshotCard";
import { exportReason } from "@/exports/exports";
import { convertReason } from "@/templates/templates";
import { hardware, NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { availability } from "@/vms/actions";
import { HardwareTab } from "@/vms/detail/HardwareTab";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmEditPage } from "@/vms/VmFormPage";

function container(phase: "running" | "stopped" = "stopped") {
  const ct = vm("ct", phase);
  ct.spec.container = {};
  ct.spec.disks = [{ volume: "ct-root", bus: "virtio-blk" }];
  return ct;
}

it("edits only what a container has", async () => {
  mockLists({ vm: [container()], node: [NODE] });
  const { unmount } = renderPage(<VmEditPage />, {
    path: "/vms/:name/edit",
    url: "/vms/ct/edit?section=security",
  });
  const tabs = await screen.findAllByRole("tab");
  expect(tabs.map((tab) => tab.textContent)).toEqual(["General", "Network", "Snapshots"]);
  // 없는 구획의 주소는 일반을 연다
  expect(screen.getByLabelText("Memory (MiB)")).toBeInTheDocument();
  expect(screen.getByLabelText("High availability (HA)")).toBeInTheDocument();
  for (const id of ["vm-max-vcpus", "vm-max-memory", "vm-cpu-model", "vm-firmware", "vm-machine"]) {
    expect(document.getElementById(id)).toBeNull();
  }
  unmount();

  mockLists({ vm: [vm("web", "stopped")], node: [NODE] });
  renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/web/edit" });
  expect(await screen.findAllByRole("tab")).toHaveLength(10);
});

it("shows no virtual hardware of a container", async () => {
  mockLists({ node: [NODE] });
  renderPage(<HardwareTab vm={container()} />);
  expect(await screen.findByRole("table", { name: "Disks" })).toBeInTheDocument();
  expect(screen.getByRole("table", { name: "Network interfaces" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /disk/i })).toBeNull();
  expect(screen.queryByText("CD/DVD drives")).toBeNull();
  expect(screen.queryByText("Machine")).toBeNull();
  expect(screen.queryByText("TPM 2.0")).toBeNull();
});

it("shows no virtual hardware in the overview of a container", async () => {
  mockLists({ vm: [container()], node: [NODE] });
  const { unmount } = renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/ct" });
  expect(await screen.findByText("ct-root")).toBeInTheDocument();
  expect(screen.getByText("ID")).toBeInTheDocument();
  const virtual = [/UEFI/, /virtio-blk/, /^Guest agent$/, /^First-boot setup$/, /QEMU PID/];
  for (const text of virtual) {
    expect(screen.queryAllByText(text)).toEqual([]);
  }
  unmount();

  const web = vm("web", "stopped");
  web.spec.disks = [{ volume: "web-root", bus: "virtio-blk" }];
  mockLists({ vm: [web], node: [NODE] });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web" });
  expect(await screen.findByText("web-root")).toBeInTheDocument();
  for (const text of virtual) {
    expect(screen.queryAllByText(text)).not.toEqual([]);
  }
});

it("marks a container and says it has no guest agent", async () => {
  mockLists({ vm: [container()], node: [NODE] });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/ct?tab=guest" });
  const main = await screen.findByText(/A container has no guest agent/);
  expect(main).toBeInTheDocument();
  expect(within(document.body).getAllByTitle("Shares the kernel of its node")).not.toHaveLength(0);
});

it("gives the reason for what a container cannot do", () => {
  const ct = container();
  expect(exportReason(ct)).toBe("vms.reason.containerUnsupported");
  expect(convertReason(ct, [], [])).toBe("vms.reason.containerUnsupported");
  expect(memoryReason(container("running"), false)).toBe("vms.reason.containerUnsupported");
});

it("says what applies at once to a running container", async () => {
  const ct = container("running");
  ct.status.hardware = hardware();
  mockLists({ vm: [ct], node: [NODE] });
  renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/ct/edit" });
  expect(await screen.findByText(/The container is running/)).toBeInTheDocument();
  expect(screen.queryByText(/maximum vCPUs/)).toBeNull();
});

it("turns nesting off only while the container is stopped", async () => {
  const ct = container();
  ct.spec.container = { nesting: true };
  mockLists({ vm: [ct], node: [NODE] });
  const page = { path: "/vms/:name/edit", url: "/vms/ct/edit" };
  const { unmount } = renderPage(<VmEditPage />, page);
  const nesting = await screen.findByRole("switch", { name: "Allow containers inside" });
  expect(nesting).toBeChecked();
  await userEvent.click(nesting);
  expect(nesting).not.toBeChecked();
  unmount();

  const running = container("running");
  running.status.hardware = hardware();
  mockLists({ vm: [running], node: [NODE] });
  renderPage(<VmEditPage />, page);
  expect(await screen.findByRole("switch", { name: "Allow containers inside" })).toBeDisabled();
});

it("raises the isolation of a stopped container but never lowers it", async () => {
  const ct = container();
  ct.spec.container = { nesting: true };
  mockLists({ vm: [ct], node: [NODE] });
  const page = { path: "/vms/:name/edit", url: "/vms/ct/edit" };
  const { unmount } = renderPage(<VmEditPage />, page);
  const strong = await screen.findByRole("switch", { name: "Strong isolation" });
  expect(strong).not.toBeChecked();
  await userEvent.click(strong);
  expect(strong).toBeChecked();
  expect(screen.queryByRole("switch", { name: "Allow containers inside" })).toBeNull();
  await userEvent.click(strong);
  expect(strong).not.toBeChecked();
  unmount();

  ct.spec.container = { isolation: "vm" };
  mockLists({ vm: [ct], node: [NODE] });
  renderPage(<VmEditPage />, page);
  const kept = await screen.findByRole("switch", { name: "Strong isolation" });
  expect(kept).toBeChecked();
  expect(kept).toBeDisabled();
  expect(screen.getByText("Strong isolation cannot go back to standard.")).toBeInTheDocument();
});

it("tells a strongly isolated container apart", async () => {
  const ct = container("running");
  ct.spec.container = { isolation: "vm" };
  expect(availability(ct, "migrate", [])).toEqual({ ok: true });
  expect(availability(container("running"), "migrate", [])).toEqual({
    ok: false,
    reason: "vms.reason.container",
  });
  mockLists({ vm: [ct], node: [NODE] });
  const { unmount } = renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/ct" });
  expect(await screen.findByText("Strong isolation")).toBeInTheDocument();
  expect(screen.getByTitle("Runs in a small VM with its own kernel")).toBeInTheDocument();
  expect(screen.queryByTitle("Shares the kernel of its node")).toBeNull();
  unmount();
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/ct?tab=guest" });
  expect(await screen.findByText(/like a sudden power loss/)).toBeInTheDocument();
});
