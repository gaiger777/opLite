// 계획 85-2: VM 상세의 새 틀 — 옛 `?tab=` 넘기기, 개요(실행·정지·실패·지표 권한 없음), 원본 서랍, 정지 확인, 하드웨어 탭의 고치기
// 서랍(편집 화면과 같은 요청), 접근성.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { expectNoAxeViolations } from "@/test/axe";
import { backup, hardware, NODE, snapshot, task, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmEditPage } from "@/vms/VmFormPage";

const LIVE_NODE = { ...NODE, status: { ...NODE.status, features: ["vm-metrics-list"] } };

/** 디스크 하나·NIC 하나로 도는 VM(핫플러그 배치로 켬) */
function runningVm() {
  const base = vm("web", "running");
  const spec = {
    ...base.spec,
    disks: [{ volume: "web-root", bus: "virtio-blk" as const, boot_order: 1 }],
    nics: [{ network: "lan", model: "virtio" as const, mac: "52:54:00:00:00:01" }],
  };
  return vm("web", "running", {
    spec,
    status: {
      ...base.status,
      pid: 4242,
      hardware: hardware({ disks: spec.disks, nics: spec.nics }),
    },
  });
}

function usage(v: ReturnType<typeof vm>) {
  return {
    vms: [
      {
        vm: v.id,
        name: v.name,
        node: "n1",
        phase: v.status.phase,
        alloc: { vcpus: 2, memory_mib: v.spec.memory_mib, disk_bytes: 0 },
        usage: "ok",
        samples: [
          { t: 1_000, cpu: 20, mem_rss_mib: 512, disk_read_bps: 0, disk_write_bps: 0 },
          {
            t: 6_000,
            cpu: 37,
            mem_rss_mib: 1024,
            disk_read_bps: 2048,
            disk_write_bps: 0,
            net_rx_bps: 3072,
            net_tx_bps: 1024,
          },
        ],
      },
    ],
    total: 1,
    unreachable: [],
    unsupported: [],
  };
}

const at = (url: string) => renderPage(<VmDetailPage />, { path: "/vms/:name", url });
const tile = (name: string) => screen.getByRole("group", { name });

describe("old tab addresses", () => {
  it.each([
    ["?tab=summary", "Overview", ""],
    ["?tab=metrics&range=day", "Monitor", "?range=day&tab=monitor"],
    ["?tab=snapshots", "Snapshots & backups", "?tab=recovery"],
    ["?tab=backups", "Snapshots & backups", "?tab=recovery"],
    ["?tab=tasks", "History", "?tab=history"],
    ["?tab=hardware", "Hardware", "?tab=hardware"],
    ["?tab=guest", "Guest", "?tab=guest"],
    ["?tab=permissions", "Permissions", "?tab=permissions"],
  ])("opens %s on the %s tab", async (search, tab, now) => {
    mockLists({ vm: [vm("web", "stopped")], node: [NODE] });
    server.use(
      http.get(apiUrl("/vms/:key/metrics/history"), () =>
        HttpResponse.json({ start: 0, step_ms: 1000, columns: {} }),
      ),
      http.get(apiUrl("/permissions"), () => HttpResponse.json({ revision: 1, items: [] })),
    );
    const { router } = at(`/vms/web${search}`);
    expect(await screen.findByRole("tab", { name: tab })).toHaveAttribute("aria-selected", "true");
    expect(router.state.location.search).toBe(now);
    expect(screen.getAllByRole("tab")).toHaveLength(7);
  });

  it("opens the raw JSON drawer for ?tab=json and closes back to the overview", async () => {
    const web = vm("web", "stopped");
    mockLists({ vm: [web], node: [NODE] });
    const { router } = at("/vms/web?tab=json");
    const drawer = await screen.findByRole("dialog", { name: "Raw JSON of web" });
    expect(within(drawer).getByLabelText("Raw JSON of web")).toHaveTextContent(`"id": "${web.id}"`);
    expect(router.state.location.search).toBe("?raw=1");
    expect(screen.queryByRole("tab", { name: "JSON" })).not.toBeInTheDocument();
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(router.state.location.search).toBe(""));
    // ⋯ 메뉴에서도 연다.
    await userEvent.click(screen.getByRole("button", { name: "Actions for web" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "View raw JSON…" }));
    expect(await screen.findByRole("dialog", { name: "Raw JSON of web" })).toBeInTheDocument();
  });

  it("sends ?tab=console to the console screen", async () => {
    mockLists({ vm: [runningVm()], node: [NODE] });
    const { router } = at("/vms/web?tab=console");
    await waitFor(() => expect(router.state.location.pathname).toBe("/vms/web/console"));
  });
});

describe("overview", () => {
  it("shows live use, hardware, settings, recent tasks and protection of a running VM", async () => {
    const web = runningVm();
    mockLists({
      vm: [web],
      node: [LIVE_NODE],
      volume: [volume("web-root", "local", { attached_to: web.id })],
      backup: [backup("nightly", web, 1)],
      snapshot: [snapshot("before", web, 1)],
      task: [
        {
          ...task("019a0f3c-8a10-7000-8000-000000000009", "vm-start", web.id),
          status: { state: "succeeded", error: null },
        },
      ],
    });
    server.use(http.get(apiUrl("/metrics/vms"), () => HttpResponse.json(usage(web))));
    const { container } = at("/vms/web");
    // 사용 타일 넷: 지금 값 + 추세
    await waitFor(() => expect(tile("CPU use")).toHaveTextContent("37 %"));
    expect(tile("Memory use")).toHaveTextContent("1 GiB/ 2 GiB");
    expect(tile("Disk I/O")).toHaveTextContent("2 KiB/s");
    expect(tile("Network")).toHaveTextContent("3 KiB/s");
    expect(
      within(tile("CPU use")).getByRole("img", {
        name: /^CPU use of web, last 5 minutes, now 37 %/,
      }),
    ).toBeInTheDocument();
    // 타일의 이름은 모니터 탭으로 간다.
    expect(within(tile("CPU use")).getByRole("link", { name: "CPU use" })).toHaveAttribute(
      "href",
      "/vms/web?tab=monitor",
    );
    // 하드웨어 요약
    const hw = screen.getByRole("region", { name: "Hardware" });
    expect(hw).toHaveTextContent("Disksweb-root · 16 GiB · local · virtio-blk");
    expect(hw).toHaveTextContent("Network interfaceslan · 52:54:00:00:00:01");
    expect(hw).toHaveTextContent("Firmware & bootUEFI · boots disk0");
    // 설정 표와 접어 둔 고급 값
    const settings = screen.getByRole("region", { name: "Settings" });
    expect(settings).toHaveTextContent("Restart policyNever");
    const advanced = within(settings)
      .getByText(/^Advanced/)
      .closest("details")!;
    expect(advanced).not.toHaveAttribute("open");
    expect(advanced).toHaveTextContent("Process ID (QEMU PID)4242");
    expect(advanced).toHaveTextContent("Virtual motherboard (advanced)virt");
    // 옆 칸: 콘솔, 최근 작업, 보호
    const aside = screen.getByRole("group", { name: "Console, recent tasks and protection" });
    expect(within(aside).getByRole("button", { name: "Preview the screen" })).toBeInTheDocument();
    expect(within(aside).getByRole("link", { name: "Open in a new tab" })).toHaveAttribute(
      "href",
      "/vms/web/console",
    );
    const recent = within(aside).getByRole("region", { name: "Recent tasks" });
    expect(within(recent).getByRole("link", { name: "Start web" })).toBeInTheDocument();
    expect(recent).toHaveTextContent("Succeeded");
    expect(within(recent).getByRole("link", { name: "View all" })).toHaveAttribute(
      "href",
      "/vms/web?tab=history",
    );
    const protection = within(aside).getByRole("region", { name: "Protection" });
    expect(protection).toHaveTextContent("Backups1");
    expect(protection).toHaveTextContent("Snapshots1 · no schedule");
    expect(protection).toHaveTextContent("High availabilityOff");
    expect(within(protection).getByRole("button", { name: "Back up now" })).toBeInTheDocument();
    // 요약 카드 줄은 어느 탭에도 없다.
    expect(container.querySelector("dl.grid.grid-cols-2.lg\\:grid-cols-4")).toBeNull();
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("says a stopped VM is off instead of showing use, and makes Start the primary action", async () => {
    mockLists({ vm: [vm("web", "stopped")], node: [LIVE_NODE] });
    let asked = false;
    server.use(
      http.get(apiUrl("/metrics/vms"), () => {
        asked = true;
        return HttpResponse.json({ vms: [], total: 0, unreachable: [], unsupported: [] });
      }),
    );
    at("/vms/web");
    await waitFor(() => expect(tile("CPU use")).toHaveTextContent("—Powered off"));
    expect(tile("Network")).toHaveTextContent("—Powered off");
    expect(screen.getByText("The VM is off, so there is no screen.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Preview the screen" })).not.toBeInTheDocument();
    const power = screen.getByRole("group", { name: "Power" });
    expect(within(power).getByRole("button", { name: "Start" })).toHaveAttribute(
      "data-variant",
      "default",
    );
    expect(screen.getByRole("link", { name: "Open console" })).toHaveAttribute(
      "data-variant",
      "outline",
    );
    // 꺼진 VM의 사용량은 묻지 않는다.
    expect(asked).toBe(false);
  });

  it("puts the last error of a failed VM first", async () => {
    const failed = vm("web", "failed", {
      status: { ...vm("web", "failed").status, last_error: "qemu exited with status 1" },
    });
    mockLists({ vm: [failed], node: [NODE] });
    at("/vms/web");
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Last error: qemu exited with status 1",
    );
    expect(tile("CPU use")).toHaveTextContent("—Powered off");
    expect(screen.getByRole("region", { name: "Settings" })).toBeInTheDocument();
  });

  it("still shows the overview to a user who may not read metrics", async () => {
    const web = runningVm();
    mockLists({ vm: [web], node: [LIVE_NODE] });
    server.use(
      http.get(apiUrl("/metrics/vms"), () =>
        HttpResponse.json({ code: "forbidden", message: "forbidden" }, { status: 403 }),
      ),
    );
    const { container } = at("/vms/web");
    // 값 대신 까닭, 타일 자리는 그대로
    await waitFor(() => expect(tile("CPU use")).toHaveTextContent(/^CPU use—.+/));
    expect(within(tile("CPU use")).queryByRole("img")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Hardware" })).toHaveTextContent("web-root");
    expect(screen.getByRole("region", { name: "Protection" })).toBeInTheDocument();
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("asks before stopping or rebooting, and starts right away", async () => {
    const web = runningVm();
    mockLists({ vm: [web], node: [NODE] });
    const actions: string[] = [];
    server.use(
      http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
        actions.push(String(params.action));
        return HttpResponse.json(task("t1", "vm-stop", web.id), { status: 202 });
      }),
    );
    const user = userEvent.setup();
    at("/vms/web");
    const power = await screen.findByRole("group", { name: "Power" });
    await user.click(within(power).getByRole("button", { name: "Stop" }));
    const confirm = await screen.findByRole("alertdialog");
    expect(actions).toEqual([]);
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(actions).toEqual([]);
    await user.click(within(power).getByRole("button", { name: "More power actions" }));
    await user.click(screen.getByRole("menuitem", { name: "Reboot" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Reboot" }),
    );
    await waitFor(() => expect(actions).toEqual(["reboot"]));
  });
});

describe("hardware tab", () => {
  function lists(web: ReturnType<typeof vm>) {
    mockLists({
      vm: [web],
      node: [NODE],
      volume: [volume("web-root", "local", { attached_to: web.id }), volume("web-data", "local")],
    });
  }
  /** `PUT /vms/{key}`의 본문을 모은다. */
  function puts(web: ReturnType<typeof vm>) {
    const bodies: unknown[] = [];
    server.use(
      http.put(apiUrl(`/vms/${web.id}`), async ({ request }) => {
        bodies.push({ ifMatch: request.headers.get("if-match"), body: await request.json() });
        return HttpResponse.json(web, { headers: { "orbivisor-task": "t-hot" } });
      }),
      http.get(apiUrl("/tasks/t-hot"), () =>
        HttpResponse.json(task("t-hot", "vm-hotplug", web.id)),
      ),
    );
    return bodies;
  }

  it("adds a disk from the hardware tab in four clicks and says it applies right away", async () => {
    const web = runningVm();
    lists(web);
    const bodies = puts(web);
    const user = userEvent.setup();
    const { container } = at("/vms/web");
    // 1 하드웨어 탭 → 2 "+ 디스크" → 3 볼륨 고르기 → 4 저장
    await user.click(await screen.findByRole("tab", { name: "Hardware" }));
    await user.click(screen.getByRole("button", { name: "Add a disk" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit Disks of web" });
    // 빈 줄이 더해진 채 열린다.
    const added = await within(sheet).findByRole("group", { name: "Disk 2" });
    await within(added).findByRole("option", { name: "web-data" });
    await expectNoAxeViolations(container.ownerDocument.body, { disable: ["region"] });
    await user.selectOptions(within(added).getByLabelText("Volume"), "web-data");
    expect(within(sheet).getByText("1 change")).toBeInTheDocument();
    expect(within(sheet).getByRole("list")).toHaveTextContent("DisksApplies right away");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(bodies).toHaveLength(1));
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
    expect(await screen.findByText("Change hardware of web")).toBeInTheDocument();
    expect((bodies[0] as { body: { spec: { disks: unknown } } }).body.spec.disks).toEqual([
      { volume: "web-root", bus: "virtio-blk", boot_order: 1 },
      { volume: "web-data", bus: "virtio-blk", boot_order: null },
    ]);
    // 서랍을 닫으면 연 단추로 포커스가 돌아온다.
    await waitFor(() => expect(screen.getByRole("button", { name: "Add a disk" })).toHaveFocus());
  });

  it("sends the same request as the edit form for the same change", async () => {
    const web = runningVm();
    // 편집 화면: 디스크 구획에서 볼륨 붙이기 → 저장
    lists(web);
    const fromForm = puts(web);
    const user = userEvent.setup();
    const form = renderPage(<VmEditPage />, {
      path: "/vms/:name/edit",
      url: "/vms/web/edit?section=disks",
    });
    await user.click(await screen.findByRole("button", { name: "Attach a volume" }));
    const row = screen.getByRole("group", { name: "Disk 2" });
    await within(row).findByRole("option", { name: "web-data" });
    await user.selectOptions(within(row).getByLabelText("Volume"), "web-data");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(fromForm).toHaveLength(1));
    form.unmount();

    // 하드웨어 탭의 서랍: 같은 변경
    lists(web);
    const fromSheet = puts(web);
    at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Add a disk" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit Disks of web" });
    const added = await within(sheet).findByRole("group", { name: "Disk 2" });
    await within(added).findByRole("option", { name: "web-data" });
    await user.selectOptions(within(added).getByLabelText("Volume"), "web-data");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(fromSheet).toHaveLength(1));

    // 본문도, 읽은 revision(If-Match)도 같다.
    expect(fromSheet[0]).toEqual(fromForm[0]);
    expect((fromSheet[0] as { ifMatch: string }).ifMatch).toBe(String(web.revision));
  });

  it("edits one section in a sheet, marks what waits for a restart and blocks an empty save", async () => {
    const web = runningVm();
    lists(web);
    const bodies = puts(web);
    const user = userEvent.setup();
    at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit CPU & memory" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit General of web" });
    // 바뀐 것이 없으면 저장하지 못한다.
    expect(within(sheet).getByText("Nothing changed.")).toBeInTheDocument();
    expect(within(sheet).getByRole("button", { name: "Save" })).toBeDisabled();
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    expect(within(sheet).getByRole("list")).toHaveTextContent("MemoryApplies right away");
    // 켤 때 정한 상한(16 GiB)을 넘으면 재시작 뒤
    await user.clear(memory);
    await user.type(memory, "32768");
    await user.clear(within(sheet).getByLabelText("Maximum memory (MiB)"));
    expect(within(sheet).getByRole("list")).toHaveTextContent("MemoryApplies after restart");
    await user.clear(memory);
    await user.type(memory, "4096");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(bodies).toHaveLength(1));
    expect((bodies[0] as { body: { spec: { memory_mib: number } } }).body.spec.memory_mib).toBe(
      4096,
    );
    // 다른 구획도 함께 바꾸려면 편집 화면으로
    expect(screen.getByRole("link", { name: "Edit everything" })).toHaveAttribute(
      "href",
      "/vms/web/edit",
    );
  });

  it("shows the server's reason in the sheet and keeps it open", async () => {
    const web = runningVm();
    lists(web);
    server.use(
      http.put(apiUrl(`/vms/${web.id}`), () =>
        HttpResponse.json(
          { code: "hotplug_unavailable", message: "no free hotplug port for disk web-data" },
          { status: 409 },
        ),
      ),
    );
    const user = userEvent.setup();
    at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Add a disk" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit Disks of web" });
    const added = await within(sheet).findByRole("group", { name: "Disk 2" });
    // 볼륨을 고르지 않고 저장하면 입력 오류다(보내지 않는다).
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(within(added).getByLabelText("Volume")).toHaveAccessibleDescription(
        "Choose a volume.",
      ),
    );
    await within(added).findByRole("option", { name: "web-data" });
    await user.selectOptions(within(added).getByLabelText("Volume"), "web-data");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent(
      /no free hotplug port for disk web-data/,
    );
    expect(sheet).toBeInTheDocument();
  });

  it("hides editing from users who cannot change the VM", async () => {
    const web = runningVm();
    lists(web);
    renderPage(<VmDetailPage />, {
      path: "/vms/:name",
      url: "/vms/web?tab=hardware",
      as: { ...ADMIN, role: "viewer" },
    });
    expect(await screen.findByRole("table", { name: "Disks" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add a disk" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Edit / })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Edit everything" })).not.toBeInTheDocument();
  });
});
