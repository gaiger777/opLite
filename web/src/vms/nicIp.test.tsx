// 계획 128: 켜진 VM의 NIC 주소 바꾸기 — 고치기 화면의 알림·게스트 명령, VM 상세 NIC 표의 전환 표시와 "에이전트로 적용".
import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Network, Node, Vm } from "@/api/types";
import { resetTasks } from "@/tasks/tasks";
import { NODE, sdnNetwork, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { LIVE_NIC_IP, liveTransition, renewGuide } from "@/vms/nicIp";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmEditPage } from "@/vms/VmFormPage";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const LIVE_NODE: Node = { ...NODE, status: { ...NODE.status, features: [LIVE_NIC_IP] } };
const TENANT = sdnNetwork("tenant", [{ cidr: "10.10.0.0/24" }]);
const STATIC: Network = {
  ...sdnNetwork("fixed", [{ cidr: "10.20.0.0/24", dhcp: false, gateway: "10.20.0.254" }]),
};
const STARTED = 1_000;

function running(nic: Vm["spec"]["nics"] extends (infer N)[] | undefined ? N : never): Vm {
  const v = vm("web", "running");
  return {
    ...v,
    spec: { ...v.spec, nics: [nic], guest_agent: { freeze_fs: true } },
    status: { ...v.status, started_at: STARTED },
  };
}

it("counts the minutes left only for a transition of this boot", () => {
  const nic = {
    network: "tenant",
    model: "virtio" as const,
    ips: ["10.10.0.9"],
    ip_transition: { old_ips: ["10.10.0.5"], boot: STARTED, started_at: 0, expires_at: 1_800_000 },
  };
  expect(liveTransition(nic, STARTED, 200_000)).toEqual({ oldIps: ["10.10.0.5"], minutes: 27 });
  expect(liveTransition(nic, STARTED + 1, 200_000)).toBeNull();
  expect(liveTransition(nic, STARTED, 1_800_000)).toBeNull();
  expect(liveTransition({ ...nic, ip_transition: undefined }, STARTED, 0)).toBeNull();
});

it("gives renew commands for DHCP subnets and set commands for static ones", () => {
  const dhcp = renewGuide(TENANT, ["10.10.0.9"]);
  expect(dhcp?.dhcp).toBe(true);
  expect(dhcp?.commands.map((c) => c.command)).toContain("sudo networkctl reconfigure <if>");
  expect(dhcp?.commands.map((c) => c.command)).toContain("sudo nmcli device up <if>");
  expect(dhcp?.commands.map((c) => c.command)).toContain("ipconfig /release  →  ipconfig /renew");
  const fixed = renewGuide(STATIC, ["10.20.0.9", "fd00::9"]);
  expect(fixed?.dhcp).toBe(false);
  expect(fixed?.commands.find((c) => c.label === "Windows")?.command).toBe(
    'netsh interface ipv4 set address name="<name>" static 10.20.0.9 255.255.255.0 10.20.0.254',
  );
  expect(fixed?.commands.find((c) => c.label === "NetworkManager")?.command).toContain(
    "ipv4.addresses 10.20.0.9/24 ipv4.gateway 10.20.0.254",
  );
  // 서브넷 밖이거나 IPv4가 없으면 명령이 없다.
  expect(renewGuide(TENANT, ["10.99.0.1"])).toBeNull();
  expect(renewGuide(TENANT, ["fd00::1"])).toBeNull();
});

it("lets a running VM change an address when every node can, and says what to do in the guest", async () => {
  const web = running({
    network: "tenant",
    model: "virtio",
    mac: "52:54:00:00:00:01",
    ips: ["10.10.0.5"],
  });
  mockLists({ vm: [web], node: [LIVE_NODE], network: [TENANT] });
  let body: { spec: Vm["spec"] } | undefined;
  server.use(
    http.put(apiUrl(`/vms/${web.id}`), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json(web);
    }),
  );
  renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/web/edit?section=nics" });
  const ips = await screen.findByLabelText("IP addresses");
  expect(ips).toBeEnabled();
  expect(ips).toHaveAccessibleDescription(
    "You can change it while the VM runs. The old addresses are also accepted during the change.",
  );
  // 바꾸기 전에는 알림이 없다.
  expect(screen.queryByRole("note")).not.toBeInTheDocument();
  const user = userEvent.setup();
  await user.clear(ips);
  await user.type(ips, "10.10.0.9");
  const note = screen.getByRole("note");
  expect(note).toHaveTextContent("the old one is also accepted for 30 minutes");
  expect(note).toHaveTextContent("Bring the network up again from the console.");
  expect(note).toHaveTextContent("sudo networkctl reconfigure <if>");
  expect(note).toHaveTextContent("ipconfig /release → ipconfig /renew");
  await user.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(body).toBeDefined());
  expect(body!.spec.nics![0]!.ips).toEqual(["10.10.0.9"]);
});

it("keeps the address of a running VM locked while some node cannot change it", async () => {
  const web = running({
    network: "tenant",
    model: "virtio",
    mac: "52:54:00:00:00:01",
    ips: ["10.10.0.5"],
  });
  mockLists({ vm: [web], node: [LIVE_NODE, { ...NODE, id: "n2", name: "n2" }], network: [TENANT] });
  renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/web/edit?section=nics" });
  const ips = await screen.findByLabelText("IP addresses");
  expect(ips).toBeDisabled();
  expect(ips).toHaveAccessibleDescription("Stop the VM to change the addresses of this interface.");
});

it("shows the transition on the VM page and applies the address with the guest agent", async () => {
  const now = Date.now();
  const web = running({
    network: "tenant",
    model: "virtio",
    mac: "52:54:00:00:00:01",
    ips: ["10.10.0.9"],
    ip_transition: {
      old_ips: ["10.10.0.5"],
      boot: STARTED,
      started_at: now,
      expires_at: now + 12 * 60_000,
    },
  });
  mockLists({ vm: [web], node: [LIVE_NODE], network: [TENANT] });
  let answer: Response = HttpResponse.json(
    { code: "guest_apply_refused", message: "command guest-exec has been disabled" },
    { status: 409 },
  );
  server.use(http.post(apiUrl(`/vms/${web.id}/nics/0/guest-apply`), () => answer.clone()));
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web" });
  await userEvent.click(await screen.findByRole("tab", { name: "Hardware" }));
  const table = screen.getByRole("table", { name: "Network interfaces" });
  const row = within(table).getByText("tenant").closest("tr")!;
  const chip = within(row as HTMLElement).getByText("Old address also allowed · 12 min left");
  expect(chip).toHaveAttribute("title", expect.stringContaining("10.10.0.5"));
  const apply = within(row as HTMLElement).getByRole("button", {
    name: "Apply the new address of interface 1 with the guest agent",
  });
  // 거절되면 까닭과 콘솔 안내
  await userEvent.click(apply);
  expect(
    await screen.findByText(
      "Interface 1: The guest agent cannot apply it. Bring the network up again from the console: command guest-exec has been disabled",
    ),
  ).toBeInTheDocument();
  answer = HttpResponse.json({
    via: "orbivisor-agent",
    method: "nmcli",
    persistent: true,
    commands: [],
  });
  await userEvent.click(apply);
  expect(
    await screen.findByText("Interface 1: the address was brought up again in the guest (nmcli)."),
  ).toBeInTheDocument();
});
