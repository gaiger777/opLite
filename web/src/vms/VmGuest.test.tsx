import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { GuestInfoResponse } from "@/vms/guest";
import { NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { GUEST_REFRESH_MS } from "@/vms/guest";
import { VmDetailPage } from "@/vms/VmDetailPage";

const web = vm("web", "running", {
  spec: { ...vm("web", "running").spec, guest_agent: { freeze_fs: true } },
});

const ANSWER: GuestInfoResponse = {
  state: "answered",
  info: {
    collected_at: 1_790_000_000,
    agent_version: "8.2.2",
    os: { id: "ubuntu", name: "Ubuntu", version: "24.04", kernel: "6.8.0-45-generic" },
    hostname: "web.lab",
    interfaces: [
      { name: "lo", addresses: [{ ip: "127.0.0.1", prefix: 8 }] },
      {
        name: "eth0",
        mac: "52:54:00:12:34:56",
        addresses: [
          { ip: "10.0.0.5", prefix: 24 },
          { ip: "fd00::5", prefix: 64 },
        ],
      },
    ],
    filesystems: [
      { mountpoint: "/", fstype: "ext4", used_bytes: 4 * 1024 ** 3, total_bytes: 16 * 1024 ** 3 },
    ],
  },
};

/** 게스트 정보 응답. 새로 묻기(`refresh=true`)의 수를 센다. */
function guest(answer: GuestInfoResponse, refreshed: GuestInfoResponse = answer) {
  const calls = { refresh: 0 };
  server.use(
    http.get(apiUrl(`/vms/${web.id}/guest`), ({ request }) => {
      if (new URL(request.url).searchParams.get("refresh") === "true") {
        calls.refresh += 1;
        return HttpResponse.json(refreshed);
      }
      return HttpResponse.json(answer);
    }),
  );
  return calls;
}

it("shows what the guest agent reported at the top of the guest tab", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest(ANSWER);
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const card = (await screen.findByRole("heading", { name: "Guest agent" })).closest(
    "[data-slot=card]",
  )!;
  expect(await within(card as HTMLElement).findByText("web.lab")).toBeInTheDocument();
  expect(card).toHaveTextContent("SettingsOn (freezes file systems, shuts down through the agent)");
  expect(card).toHaveTextContent("Operating systemUbuntu 24.04");
  // 루프백은 빼고 보인다.
  expect(card).toHaveTextContent("IP addresses10.0.0.5/24, fd00::5/64");
});

it("does not ask the guest from the overview", async () => {
  const plain = vm("plain", "running");
  mockLists({ vm: [plain], node: [NODE] });
  let asked = false;
  server.use(
    http.get(apiUrl(`/vms/${plain.id}/guest`), () => {
      asked = true;
      return HttpResponse.json({ state: "no_agent" });
    }),
  );
  // 개요는 에이전트 설정(꺼짐)만 보이고 게스트에 묻지 않는다 — 묻는 것은 게스트 탭을 열 때다.
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/plain" });
  const settings = await screen.findByRole("region", { name: "Settings" });
  expect(
    within(settings).getByText("Guest agent", { selector: "dt" }).closest("div"),
  ).toHaveTextContent("Guest agentOff");
  expect(asked).toBe(false);
});

it("shows the guest tab with interfaces, file systems and when it was collected", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest(ANSWER);
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const nics = await screen.findByRole("table", { name: "Network interfaces" });
  expect(within(nics).getByText("eth0").closest("tr")).toHaveTextContent(
    "eth052:54:00:12:34:5610.0.0.5/24, fd00::5/64",
  );
  const fs = screen.getByRole("table", { name: "File systems" });
  expect(within(fs).getByText("/").closest("tr")).toHaveTextContent("ext44 GiB of 16 GiB (25%)");
  expect(screen.getByText("6.8.0-45-generic")).toBeInTheDocument();
  expect(screen.getByText("8.2.2")).toBeInTheDocument();
  expect(screen.getByText(/^Collected /)).toBeInTheDocument();
});

it.each([
  ["no_agent", /install qemu-guest-agent in the guest/],
  ["not_running", /^The VM is not running\.$/],
  ["unreachable", /Cannot reach the node the VM runs on/],
  ["unsupported", /runs an older Orbivisor that cannot read guest information/],
] as const)("says why there is no guest information (%s)", async (state, message) => {
  mockLists({ vm: [web], node: [NODE] });
  guest({ state });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  // 요약 카드와 탭이 같은 문구를 두 번 보이지 않는다.
  expect(await screen.findAllByText(message)).toHaveLength(1);
  expect(screen.queryByRole("table", { name: "File systems" })).not.toBeInTheDocument();
});

it("says the agent is still being installed instead of asking to install it", async () => {
  const installing = vm("web", "running", {
    spec: {
      ...vm("web", "running").spec,
      guest_agent: { freeze_fs: false, install: true, kind: "orbivisor" },
    },
    status: { ...vm("web", "running").status, guest_tools: { state: "installing", since: 1 } },
  });
  mockLists({ vm: [installing], node: [NODE] });
  guest({ state: "no_agent" });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  expect(await screen.findAllByText(/The guest agent is being installed/)).toHaveLength(1);
  expect(screen.queryByText(/install qemu-guest-agent in the guest/)).not.toBeInTheDocument();
});

it("refreshes at most once every five seconds", async () => {
  mockLists({ vm: [web], node: [NODE] });
  const calls = guest({ state: "unreachable" }, ANSWER);
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const user = userEvent.setup();
  const refresh = await screen.findByRole("button", { name: "Refresh" });
  await user.click(refresh);
  expect(await screen.findByRole("table", { name: "File systems" })).toBeInTheDocument();
  expect(calls.refresh).toBe(1);
  expect(refresh).toBeDisabled();
  await act(() => new Promise((resolve) => setTimeout(resolve, GUEST_REFRESH_MS + 100)));
  expect(refresh).toBeEnabled();
}, 10_000);

it("sets a guest password without keeping it", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest(ANSWER);
  let body: unknown;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/guest/password`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({ user: "root" });
    }),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const user = userEvent.setup();
  await screen.findByRole("table", { name: "File systems" });
  await user.click(screen.getByRole("button", { name: "Set guest password" }));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByLabelText("User")).toHaveValue("root");
  await user.type(within(dialog).getByLabelText("New password"), "s3cret!");
  await user.type(within(dialog).getByLabelText("New password again"), "s3cret?");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(within(dialog).getByText("The passwords do not match.")).toBeInTheDocument();
  expect(body).toBeUndefined();
  await user.clear(within(dialog).getByLabelText("New password again"));
  await user.type(within(dialog).getByLabelText("New password again"), "s3cret!");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Set the password of root on web")).toBeInTheDocument();
  expect(body).toEqual({ user: "root", password: "s3cret!" });
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  // 다시 열면 비어 있다.
  await user.click(screen.getByRole("button", { name: "Set guest password" }));
  expect(await screen.findByLabelText("New password")).toHaveValue("");
});

it("shows the server's reason when the guest password cannot be set", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest({ state: "unreachable" });
  server.use(
    http.post(apiUrl(`/vms/${web.id}/guest/password`), () =>
      HttpResponse.json(
        {
          code: "guest_agent_unavailable",
          message: 'the guest agent of VM "web" did not answer: timed out',
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Set guest password" }));
  const dialog = await screen.findByRole("dialog");
  // Windows가 아니면 root를 채워 둔다. 이름을 바꿀 수 있다.
  await user.clear(within(dialog).getByLabelText("User"));
  await user.type(within(dialog).getByLabelText("User"), "Administrator");
  await user.type(within(dialog).getByLabelText("New password"), "pw");
  await user.type(within(dialog).getByLabelText("New password again"), "pw");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  const alert = await within(dialog).findByRole("alert");
  expect(alert).toHaveTextContent(
    'The guest agent cannot be used: the guest agent of VM "web" did not answer: timed out',
  );
  expect(alert).not.toHaveTextContent("pw ");
});

it("lets only writers set a guest password, and only on a running VM", async () => {
  const stopped = vm("web", "stopped", { spec: { ...web.spec, power: "stopped" } });
  mockLists({ vm: [stopped], node: [NODE] });
  guest({ state: "not_running" });
  const { unmount } = renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web?tab=guest",
  });
  const button = await screen.findByRole("button", { name: "Set guest password" });
  expect(button).toHaveAttribute("aria-disabled", "true");
  expect(button).toHaveAccessibleDescription("The VM must be running to set a guest password.");
  unmount();
  renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web?tab=guest",
    as: { ...ADMIN, role: "viewer" },
  });
  expect(await screen.findByRole("button", { name: "Refresh" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Set guest password" })).not.toBeInTheDocument();
});

it("shows the install state, the Orbivisor agent's metrics and installs again", async () => {
  const installing = vm("web", "running", {
    spec: {
      ...vm("web", "running").spec,
      guest_agent: { freeze_fs: true, install: true, kind: "orbivisor" },
    },
    status: {
      ...vm("web", "running").status,
      guest_tools: { state: "failed", since: 1, error: "no answer in 20 minutes" },
    },
  });
  mockLists({ vm: [installing], node: [NODE] });
  guest({
    state: "answered",
    info: {
      ...ANSWER.info!,
      agent_kind: "orbivisor",
      agent_version: "1.2.0",
      metrics: {
        cpu_percent: 13,
        cpus: 2,
        mem_total: 4 * 1024 ** 3,
        mem_available: 1024 ** 3,
        mem_cached: 512 * 1024 ** 2,
        swap_total: 0,
        swap_free: 0,
        load_x100: [50, 25, 100],
        top: [{ name: "postgres", pid: 42, cpu_percent: 7, rss: 100 * 1024 ** 2 }],
      },
    },
  });
  let reinstalled = 0;
  server.use(
    http.post(apiUrl(`/vms/${installing.id}/guest/tools/reinstall`), () => {
      reinstalled += 1;
      return HttpResponse.json({ state: "pending", since: 2 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest", as: ADMIN });
  const status = await screen.findByText("Agent install");
  expect(status.parentElement).toHaveTextContent("failed");
  expect(status.parentElement).toHaveTextContent("no answer in 20 minutes");
  expect(await screen.findByText("Orbivisor agent 1.2.0")).toBeVisible();
  const metrics = screen.getByRole("heading", { name: "Inside the guest" }).closest("section")!;
  expect(metrics).toHaveTextContent("13 % · 2 CPU");
  expect(metrics).toHaveTextContent("1 GiB available of 4 GiB");
  expect(metrics).toHaveTextContent("0.50 0.25 1.00");
  expect(within(metrics).getByRole("row", { name: /postgres/ })).toHaveTextContent("42");
  await user.click(screen.getByRole("button", { name: "Install again" }));
  await waitFor(() => expect(reinstalled).toBe(1));
});

it("shows what each agent kind can do and marks the one this VM uses", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest({ ...ANSWER, info: { ...ANSWER.info, agent_kind: "orbivisor" } } as GuestInfoResponse);
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  const table = (await screen.findByRole("heading", { name: "What each agent can do" }))
    .nextElementSibling as HTMLElement;
  const current = await within(table).findByRole("columnheader", { current: true });
  expect(current).toHaveTextContent("Orbivisor agent(this VM)");
  const hooks = within(table).getByRole("row", { name: /Freeze hooks/ });
  // 훅은 Orbivisor 에이전트만 된다.
  expect(
    within(hooks)
      .getAllByRole("img")
      .map((i) => i.getAttribute("aria-label")),
  ).toEqual(["No", "No", "Yes"]);
  // 계획 129: 핫플러그 켜기는 Linux의 Orbivisor 에이전트만
  const hotplug = within(table).getByRole("row", { name: /Online hot-added/ });
  expect(hotplug).toHaveTextContent("Linux guests");
  // 계획 128: 바꾼 NIC 주소 적용은 Orbivisor 에이전트(orbivisor-net-apply), qemu-ga는 guest-exec를 연 때만
  const netApply = within(table).getByRole("row", { name: /Apply a changed NIC address/ });
  expect(netApply).toHaveTextContent("Only if the guest policy allows guest-exec");
  expect(
    within(netApply)
      .getAllByRole("img")
      .map((i) => i.getAttribute("aria-label")),
  ).toEqual(["No", "Yes"]);
});

it("marks the no-agent column when the guest has no agent", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest({ state: "no_agent" });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  await waitFor(() =>
    expect(screen.getByRole("columnheader", { current: true })).toHaveTextContent(
      "No agent(this VM)",
    ),
  );
});

it("shows a newer agent version and updates the Orbivisor agent without a restart", async () => {
  const node = {
    ...NODE,
    status: { ...NODE.status, guest_tools: { version: "1.3.0", sha256: "ab" } },
  };
  mockLists({ vm: [web], node: [node] });
  guest({ ...ANSWER, info: { ...ANSWER.info!, agent_kind: "orbivisor", agent_version: "1.2.0" } });
  let updated = 0;
  server.use(
    http.post(apiUrl(`/vms/${web.id}/guest/tools/update`), () => {
      updated += 1;
      return HttpResponse.json(
        { id: "t1", name: "t1", revision: 1, labels: {}, spec: {}, status: {} },
        { status: 202 },
      );
    }),
  );
  const user = userEvent.setup();
  const { unmount } = renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web?tab=guest",
  });
  const row = (await screen.findByText("Orbivisor agent update")).parentElement!;
  expect(row).toHaveTextContent("1.2.0");
  expect(await within(row).findByText("New version 1.3.0")).toBeVisible();
  await user.click(within(row).getByRole("button", { name: "Update agent" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Update the agent of web" });
  expect(dialog).toHaveTextContent("1.2.0 → 1.3.0");
  await user.click(within(dialog).getByRole("button", { name: "Update agent" }));
  await waitFor(() => expect(updated).toBe(1));
  unmount();
  // 읽기 권한은 판만 보고 단추가 없다.
  renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web?tab=guest",
    as: { ...ADMIN, role: "viewer" },
  });
  expect(await screen.findByText("Orbivisor agent update")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Update agent" })).not.toBeInTheDocument();
});

it("shows no agent update for qemu-guest-agent", async () => {
  mockLists({ vm: [web], node: [NODE] });
  guest({ ...ANSWER, info: { ...ANSWER.info!, agent_kind: "qemu_ga" } });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=guest" });
  expect((await screen.findAllByText("web.lab")).length).toBeGreaterThan(0);
  expect(screen.queryByText("Orbivisor agent update")).not.toBeInTheDocument();
});
