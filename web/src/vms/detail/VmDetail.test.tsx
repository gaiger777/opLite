// 계획 85-2: VM 상세의 새 틀 — 옛 `?tab=` 넘기기, 개요(실행·정지·실패·지표 권한 없음), 원본 서랍, 정지 확인, 하드웨어 탭의 고치기
// 서랍(편집 화면과 같은 요청), 접근성.
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { assistantState, resetAssistantEntry } from "@/layout/assistantEntry";
import { expectNoAxeViolations } from "@/test/axe";
import { backup, hardware, NODE, pool, snapshot, task, vm, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";
import { VmEditPage } from "@/vms/VmFormPage";

// noVNC는 jsdom에서 돌지 않는다 — 잇고 끊는 것만 세는 가짜(vi.mock은 파일 맨 위로 올라간다)
const { rfbs } = vi.hoisted(() => ({
  rfbs: [] as { url: string; viewOnly: boolean; off: boolean }[],
}));
vi.mock("@novnc/novnc", () => ({
  default: class extends EventTarget {
    scaleViewport = false;
    viewOnly = false;
    off = false;
    constructor(
      _target: HTMLElement,
      readonly url: string,
    ) {
      super();
      rfbs.push(this);
    }
    disconnect() {
      this.off = true;
    }
  },
}));
beforeEach(() => {
  rfbs.length = 0;
});

const LIVE_NODE = { ...NODE, status: { ...NODE.status, features: ["vm-metrics-list"] } };

/** 디스크 하나·NIC 하나로 도는 VM(핫플러그 배치로 켬) */
function runningVm() {
  const base = vm("web", "running");
  const spec = {
    ...base.spec,
    // 켤 때 상한(8 vCPU·16 GiB)을 둔 VM — `hardware()`와 같다
    cpu: { sockets: 1, cores: 2, model: "host" as const, max_vcpus: 8 },
    max_memory_mib: 16384,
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
    // 계획 138-2: admin은 로그 탭도 본다(vm.console)
    expect(screen.getAllByRole("tab")).toHaveLength(8);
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
    expect(tile("Memory use")).toHaveTextContent("1 GiBused on the node");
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
    // 디스크: 실제 사용(볼륨 상태) / 할당
    expect(hw).toHaveTextContent(
      "Disksweb-root · 1 GiB used of 16 GiB allocated · local · virtio-blk",
    );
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

  // 계획 129: 실행 중에 더한 vCPU·메모리를 게스트가 켰는지(Orbivisor 에이전트 지표)
  it("says whether the guest took the hot-added vCPUs and memory", async () => {
    const base = runningVm();
    const web = {
      ...base,
      spec: { ...base.spec, guest_agent: { freeze_fs: true } },
      status: {
        ...base.status,
        hardware: hardware({
          disks: base.spec.disks,
          nics: base.spec.nics,
          layout: { vcpus: 4, plugged_mib: 2048 },
        }),
      },
    };
    lists(web);
    const GiB = 1024 ** 3;
    server.use(
      http.get(apiUrl(`/vms/${web.id}/guest`), () =>
        HttpResponse.json({
          state: "answered",
          info: {
            collected_at: 1,
            metrics: {
              cpus: 2,
              mem_total: 3 * GiB,
              mem_available: GiB,
              mem_cached: 0,
              swap_total: 0,
              swap_free: 0,
              hotplug: {
                cpus_online: 2,
                cpus_offline: 2,
                memory_online: 4 * GiB,
                memory_offline: 0,
              },
            },
          },
        }),
      ),
    );
    at("/vms/web?tab=hardware");
    expect(await screen.findByText("Not in the guest yet: 2/4 vCPUs online")).toBeInTheDocument();
    expect(screen.getByText("The guest has it")).toBeInTheDocument();
  });

  it("adds a disk from the hardware tab in four clicks and says it applies right away", async () => {
    const web = runningVm();
    lists(web);
    const bodies = puts(web);
    const user = userEvent.setup();
    const { container } = at("/vms/web");
    // 1 하드웨어 탭 → 2 "+ 디스크" → 3 볼륨 고르기 → 4 저장
    await user.click(await screen.findByRole("tab", { name: "Hardware" }));
    await user.click(screen.getByRole("button", { name: "Add a disk" }));
    const sheet = await screen.findByRole("dialog", { name: "Add a disk — web" });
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
    const sheet = await screen.findByRole("dialog", { name: "Add a disk — web" });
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
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit General, CPU & memory — web" });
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
    const sheet = await screen.findByRole("dialog", { name: "Add a disk — web" });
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

it("says how much of the pool a shared LVM disk reserves instead of an actual use over 100 %", async () => {
  const base = runningVm();
  mockLists({
    vm: [{ ...base, spec: { ...base.spec, disks: [{ volume: "san-root", bus: "virtio-blk" }] } }],
    node: [NODE],
    // 4 GiB 디스크에 스냅샷 둘과 메모리 512 MiB의 몫까지 늘어난 LV(실험실 san-vm)
    volume: [
      {
        ...volume("san-root", "lab", { allocated_bytes: 12868 * 1024 ** 2 }),
        spec: { pool: "lab", size_bytes: 4 * 1024 ** 3, format: "qcow2" },
      },
    ],
    "storage-pool": [pool("lab", { backend: { kind: "lvm-shared", vg: "lab" } })],
  });
  const reserved = "12.6 GiB reserved in the pool, 8.5 GiB of it for snapshots";
  const user = userEvent.setup();
  at("/vms/web");
  const hw = await screen.findByRole("region", { name: "Hardware" });
  await waitFor(() => expect(hw).toHaveTextContent(`san-root · 4 GiB · ${reserved} · lab`));
  await user.click(screen.getByRole("tab", { name: "Hardware" }));
  const disks = await screen.findByRole("table", { name: "Disks" });
  expect(await within(disks).findByText(reserved)).toBeInTheDocument();
  expect(disks).not.toHaveTextContent("%");
});

describe("review 1", () => {
  const NODE_B = { ...NODE, id: "n2", name: "node-b" };
  function lists(...vms: ReturnType<typeof vm>[]) {
    mockLists({
      vm: vms,
      node: [NODE, NODE_B],
      volume: [
        volume("web-root", "local", { attached_to: vms[0]!.id }),
        volume("web-data", "local"),
      ],
      "storage-pool": [pool("local")],
    });
  }
  function puts(web: ReturnType<typeof vm>, replies: (() => Response)[] = []) {
    const sent: {
      ifMatch: string | null;
      body: { labels: unknown; spec: Record<string, unknown> };
    }[] = [];
    server.use(
      http.put(apiUrl(`/vms/${web.id}`), async ({ request }) => {
        sent.push({
          ifMatch: request.headers.get("if-match"),
          body: (await request.json()) as (typeof sent)[number]["body"],
        });
        return replies.shift()?.() ?? HttpResponse.json(web);
      }),
    );
    return sent;
  }
  const setVm = (
    queryClient: ReturnType<typeof at>["queryClient"],
    ...items: ReturnType<typeof vm>[]
  ) => act(() => queryClient.setQueryData(["list", "vm"], { revision: 99, items }));

  it("drops an open sheet and the console preview when another VM is opened (I-1)", async () => {
    const web = runningVm();
    const db = { ...runningVm(), id: "019a0f3c-0000-7000-8000-0000000000db", name: "db" };
    lists(web, db);
    const user = userEvent.setup();
    const { router } = at("/vms/web");
    await user.click(await screen.findByRole("button", { name: "Preview the screen" }));
    await waitFor(() => expect(rfbs).toHaveLength(1));
    expect(rfbs[0]!.url).toContain(web.id);
    expect(rfbs[0]!.viewOnly).toBe(true);
    await user.click(screen.getByRole("tab", { name: "Hardware" }));
    await user.click(screen.getByRole("button", { name: "Add a disk" }));
    await screen.findByRole("dialog", { name: "Add a disk — web" });
    // 뒤로 가기·팔레트로 다른 VM에 간다(같은 경로) — 서랍도 미리 보기도 따라오지 않는다.
    await act(() => router.navigate("/vms/db?tab=hardware"));
    expect(await screen.findByRole("heading", { level: 1, name: "db" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Overview" }));
    expect(screen.getByRole("button", { name: "Preview the screen" })).toBeInTheDocument();
    expect(rfbs).toHaveLength(1);
    expect(rfbs[0]!.off).toBe(true);
  });

  it("stops the preview on request, when the VM stops, when the tab is hidden and after three idle minutes", async () => {
    const web = runningVm();
    lists(web);
    const user = userEvent.setup();
    const { queryClient } = at("/vms/web");
    const start = async () => {
      await user.click(await screen.findByRole("button", { name: "Preview the screen" }));
      await screen.findByRole("img", { name: "Screen preview of web" });
    };
    const off = () =>
      waitFor(() =>
        expect(
          screen.queryByRole("img", { name: "Screen preview of web" }),
        ).not.toBeInTheDocument(),
      );
    await start();
    await user.click(screen.getByRole("button", { name: "Stop preview" }));
    await off();
    // 가려진 브라우저 탭
    await start();
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    fireEvent(document, new Event("visibilitychange"));
    Object.defineProperty(document, "hidden", { configurable: true, value: false });
    await off();
    // VM이 꺼졌다 켜져도 저절로 다시 잇지 않는다
    await start();
    const before = rfbs.length;
    setVm(queryClient, {
      ...web,
      spec: { ...web.spec, power: "stopped" },
      status: { ...web.status, phase: "stopped" },
    });
    await off();
    setVm(queryClient, web);
    expect(await screen.findByRole("button", { name: "Preview the screen" })).toBeInTheDocument();
    expect(rfbs).toHaveLength(before);
    // 3분 동안 켜 두면 끊는다
    await start();
    vi.useFakeTimers();
    try {
      // 타이머는 미리 보기를 켤 때 실제 시계로 걸렸다 — 다시 켜서 가짜 시계로 건다
      fireEvent.click(screen.getByRole("button", { name: "Stop preview" }));
      fireEvent.click(screen.getByRole("button", { name: "Preview the screen" }));
      act(() => void vi.advanceTimersByTime(3 * 60 * 1000 + 1));
      expect(screen.getByRole("button", { name: "Preview the screen" })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("takes a status-only revision bump silently and saves with the new revision (I-2)", async () => {
    const web = runningVm();
    lists(web);
    const sent = puts(web);
    const user = userEvent.setup();
    const { queryClient } = at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog");
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    // 상태만 바뀌어도 revision은 오른다(pid) — 전원 상태가 바뀐 것도 폼의 값이 아니다
    setVm(queryClient, { ...web, revision: 7, status: { ...web.status, pid: 777 } });
    // watch의 새 값이 화면에 닿을 때까지(상태의 pid는 개요에 보이지만 서랍에는 없다 — 한 박자 기다린다)
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(within(sheet).queryByRole("button", { name: "Reload" })).not.toBeInTheDocument();
    expect(memory).toHaveValue(4096);
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.ifMatch).toBe("7");
    expect(sent[0]!.body.spec.memory_mib).toBe(4096);
  });

  it("asks to reload when the configuration changed under an open sheet, keeping my edits (I-2)", async () => {
    const web = runningVm();
    lists(web);
    const sent = puts(web);
    const user = userEvent.setup();
    const { queryClient } = at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog");
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    // 다른 사람이 재시작 정책을 바꿨다
    const theirs = { ...web, revision: 8, spec: { ...web.spec, restart: "on-failure" as const } };
    setVm(queryClient, theirs);
    expect(await within(sheet).findByText(/configuration changed elsewhere/)).toBeInTheDocument();
    expect(within(sheet).getByRole("button", { name: "Save" })).toBeDisabled();
    expect(within(sheet).getByLabelText("Restart policy")).toHaveValue("never");
    await user.click(within(sheet).getByRole("button", { name: "Reload" }));
    // 내 변경은 남고, 남이 바꾼 값은 새 값으로 온다
    expect(within(sheet).getByLabelText("Memory (MiB)")).toHaveValue(4096);
    expect(within(sheet).getByLabelText("Restart policy")).toHaveValue("on-failure");
    expect(within(sheet).queryByText(/configuration changed elsewhere/)).not.toBeInTheDocument();
    expect(within(sheet).getByRole("list")).toHaveTextContent("MemoryApplies right away");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.ifMatch).toBe("8");
    expect(sent[0]!.body.spec).toMatchObject({ memory_mib: 4096, restart: "on-failure" });
  });

  it("says so when a reload replaced one of my changes with the server's value (I-2)", async () => {
    const web = runningVm();
    lists(web);
    const user = userEvent.setup();
    const { queryClient } = at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog");
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    setVm(queryClient, { ...web, revision: 9, spec: { ...web.spec, memory_mib: 8192 } });
    await user.click(await within(sheet).findByRole("button", { name: "Reload" }));
    expect(within(sheet).getByLabelText("Memory (MiB)")).toHaveValue(8192);
    expect(
      within(sheet).getByText(/1 of your changes was also changed on the server/),
    ).toBeInTheDocument();
  });

  it("offers a reload in the sheet after the server refuses the revision (I-2)", async () => {
    const web = runningVm();
    lists(web);
    const sent = puts(web, [
      () =>
        HttpResponse.json(
          { code: "revision_mismatch", message: "expected 1, found 2" },
          { status: 412 },
        ),
    ]);
    const user = userEvent.setup();
    const { queryClient } = at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog");
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent(
      "Someone else changed it first.",
    );
    // 서랍은 열린 채, 나갈 길이 있다
    expect(within(sheet).getByRole("button", { name: "Save" })).toBeDisabled();
    setVm(queryClient, { ...web, revision: 2, status: { ...web.status, pid: 5 } });
    await user.click(within(sheet).getByRole("button", { name: "Reload" }));
    expect(within(sheet).getByLabelText("Memory (MiB)")).toHaveValue(4096);
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent.map((p) => p.ifMatch)).toEqual(["1", "2"]);
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
  });

  it("asks before discarding a sheet whose only change is a row (I-4)", async () => {
    const stopped = vm("web", "stopped", {
      spec: {
        ...vm("web", "stopped").spec,
        disks: [
          { volume: "web-root", bus: "virtio-blk", boot_order: 1 },
          { volume: "web-data", bus: "virtio-blk", boot_order: null },
        ],
      },
    });
    lists(stopped);
    const user = userEvent.setup();
    at("/vms/web?tab=hardware");
    // 미리 더해 둔 빈 줄도 바뀐 것이다
    await user.click(await screen.findByRole("button", { name: "Add a disk" }));
    let sheet = await screen.findByRole("dialog", { name: "Add a disk — web" });
    await user.keyboard("{Escape}");
    let ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    await user.click(within(ask).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
    // 줄을 빼는 단추(입력 사건이 없다)
    await user.click(screen.getByRole("button", { name: "Edit Disks" }));
    sheet = await screen.findByRole("dialog", { name: "Edit Disks — web" });
    await user.click(within(sheet).getByRole("button", { name: "Remove disk 2" }));
    await user.keyboard("{Escape}");
    ask = await screen.findByRole("alertdialog", { name: "Discard what you entered?" });
    await user.click(within(ask).getByRole("button", { name: "Cancel" }));
    expect(sheet).toBeInTheDocument();
    // 바뀐 것이 없으면 묻지 않는다
    await user.click(within(sheet).getByRole("button", { name: "Attach a volume" }));
    await user.click(within(sheet).getByRole("button", { name: "Remove disk 2" }));
    expect(within(sheet).getByRole("list")).toHaveTextContent("Disks");
  });

  it("carries the sheet's changes to the full editor (I-4)", async () => {
    const web = runningVm();
    lists(web);
    const user = userEvent.setup();
    const { router, unmount } = at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit General, CPU & memory" }));
    const sheet = await screen.findByRole("dialog");
    const memory = within(sheet).getByLabelText("Memory (MiB)");
    await user.clear(memory);
    await user.type(memory, "4096");
    await user.click(
      within(sheet).getByRole("link", {
        name: /continue in the full editor \(your changes come along\)/,
      }),
    );
    await waitFor(() => expect(router.state.location.pathname).toBe("/vms/web/edit"));
    expect(router.state.location.search).toBe("?section=general");
    const carried = router.state.location.state as { vm: string; values: { memory: string } };
    expect(carried).toMatchObject({ vm: web.id, values: { memory: "4096" } });
    unmount();
    // 편집 화면이 그 값을 이어 받는다(다른 VM의 것이면 받지 않는다)
    lists(web);
    const edit = renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/none/edit" });
    await screen.findByRole("heading", { name: "There is no VM none" });
    await act(() => edit.router.navigate("/vms/web/edit?section=general", { state: carried }));
    expect(await screen.findByLabelText("Memory (MiB)")).toHaveValue(4096);
    expect(screen.getByRole("region", { name: "Save" })).toHaveTextContent("1 change");
    edit.unmount();
    lists(web);
    const other = renderPage(<VmEditPage />, { path: "/vms/:name/edit", url: "/vms/none/edit" });
    await screen.findByRole("heading", { name: "There is no VM none" });
    await act(() =>
      other.router.navigate("/vms/web/edit", { state: { ...carried, vm: "another" } }),
    );
    expect(await screen.findByLabelText("Memory (MiB)")).toHaveValue(2048);
  });

  it("changes one field of a fully configured VM and sends everything else untouched", async () => {
    const base = vm("web", "stopped");
    const rich = vm("web", "stopped", {
      labels: { env: "prod", "orbivisor.io/owner": "ops" },
      spec: {
        ...base.spec,
        cpu: {
          sockets: 2,
          cores: 2,
          model: "host",
          flags: ["-avx512vbmi"],
          max_vcpus: 8,
          policy: "dedicated",
        },
        memory_mib: 4096,
        max_memory_mib: 16384,
        hugepages: "2M",
        folder: "019a0f3c-0000-7000-8009-00000000f001",
        disks: [
          { volume: "web-root", bus: "virtio-blk", boot_order: 1 },
          { volume: "web-data", bus: "sata", boot_order: null },
        ],
        cdroms: [{ iso: "alpine", boot_order: 2 }, {}],
        nics: [
          {
            network: "lan",
            model: "virtio",
            mac: "52:54:00:00:00:01",
            security_groups: ["web", "ssh"],
            qos: { out_mbps: 100, in_mbps: 200 },
          },
          { network: "user", model: "e1000e", mac: "52:54:00:00:00:02" },
        ],
        cloud_init: {
          user: "orbi",
          password: "********",
          ssh_keys: ["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIK0 me@laptop"],
          // NIC마다 한 칸(폼은 모자란 칸을 DHCP로 채워 보낸다 — 편집 화면도 같다)
          networks: [
            { ipv4: { mode: "static", address: "10.0.0.5/24", gateway: "10.0.0.1" } },
            { ipv4: { mode: "dhcp" } },
          ],
        },
        restart: "on-failure",
        snapshot_schedule: null,
        ha: {
          state: "started",
          group: "rack",
          max_restart: 2,
          max_relocate: 1,
          priority: 70,
          guest_watch: { timeout_secs: 30 },
        },
        guest_agent: { freeze_fs: true, shutdown: "acpi" },
        placement: { pinned: true },
        tpm: true,
      },
    });
    lists(rich);
    const sent = puts(rich);
    const user = userEvent.setup();
    at("/vms/web?tab=hardware");
    await user.click(await screen.findByRole("button", { name: "Edit Boot order" }));
    const sheet = await screen.findByRole("dialog", { name: "Edit Boot order — web" });
    // 부팅 순서 하나만 바꾼다: cdrom0을 맨 앞으로
    await user.click(within(sheet).getByRole("button", { name: "Move cdrom0 up" }));
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    const { spec, labels } = sent[0]!.body;
    expect(labels).toEqual(rich.labels);
    // 바뀐 것은 두 장치의 부팅 순서뿐 — 나머지 spec은 VM의 것 그대로다
    expect({
      ...spec,
      disks: (spec.disks as { boot_order: unknown }[]).map((d) => ({ ...d, boot_order: 0 })),
      cdroms: (spec.cdroms as { boot_order?: unknown }[]).map((c) => ({ ...c, boot_order: 0 })),
    }).toEqual({
      ...rich.spec,
      disks: rich.spec.disks!.map((d) => ({ ...d, boot_order: 0 })),
      cdroms: rich.spec.cdroms!.map((c) => ({ ...c, boot_order: 0 })),
    });
    expect((spec.cdroms as { boot_order?: number }[])[0]!.boot_order).toBe(1);
    expect((spec.disks as { boot_order: number | null }[])[0]!.boot_order).toBe(2);
  });

  it("shows exact times, the newest ready backup and the HA warning on the overview (I-6)", async () => {
    const haVm = {
      ...runningVm(),
      spec: { ...runningVm().spec, ha: true },
    };
    mockLists({
      vm: [haVm],
      node: [NODE, NODE_B],
      volume: [volume("web-root", "local", { attached_to: haVm.id })],
      "storage-pool": [pool("local")],
      backup: [
        // 더 새것이지만 만드는 중·실패 — 마지막 백업이 아니다
        backup("running-now", haVm, 3, {
          status: { phase: "pending", created_at: 1_793_800_000 },
        }),
        backup("broken", haVm, 2, { status: { phase: "failed", created_at: 1_793_790_000 } }),
        backup("nightly", haVm, 1, { status: { phase: "ready", created_at: 1_793_761_200 } }),
      ],
      task: [
        {
          ...task("019a0f3c-8a10-7000-8000-000000000009", "vm-start", haVm.id),
          status: { state: "succeeded", error: null },
        },
      ],
    });
    at("/vms/web");
    const stamp = /^\d{2,4}-\d{2}(-\d{2})? \d{2}:\d{2}:\d{2}$/;
    const recent = await screen.findByRole("region", { name: "Recent tasks" });
    const started = (await within(recent).findByRole("link", { name: "Start web" }))
      .closest("li")!
      .querySelector("time")!;
    expect(started).toHaveTextContent(stamp);
    expect(started.title).not.toBe("");
    const protection = screen.getByRole("region", { name: "Protection" });
    const last = within(protection).getByText("last", { exact: false }).querySelector("time")!;
    expect(last).toHaveAttribute("datetime", new Date(1_793_761_200_000).toISOString());
    expect(last).toHaveTextContent(stamp);
    expect(protection).toHaveTextContent("Backups3");
    expect(protection).not.toHaveTextContent(/ago|just now/);
    expect(recent).not.toHaveTextContent(/ago|just now/);
    // HA인데 노드 로컬 디스크에 복제가 없다
    expect(
      within(protection).getByText(/cannot be restarted on another node: disk web-root/),
    ).toBeInTheDocument();
  });

  it("puts usage first, then recent tasks, then hardware and settings when stacked in one column", async () => {
    lists(runningVm());
    at("/vms/web");
    const order = (el: HTMLElement) =>
      el.closest("[data-slot=detail-slot]")!.className.match(/max-xl:order-\d/)![0];
    expect(order(await screen.findByRole("group", { name: "CPU use" }))).toBe("max-xl:order-1");
    expect(order(screen.getByRole("region", { name: "Recent tasks" }))).toBe("max-xl:order-2");
    expect(order(screen.getByRole("region", { name: "Hardware" }))).toBe("max-xl:order-3");
    expect(order(screen.getByRole("region", { name: "Settings" }))).toBe("max-xl:order-3");
    expect(order(screen.getByRole("region", { name: "Console" }))).toBe("max-xl:order-4");
    expect(order(screen.getByRole("region", { name: "Protection" }))).toBe("max-xl:order-4");
  });

  it("names each hardware sheet after the button that opens it", async () => {
    const web = runningVm();
    lists(web);
    const user = userEvent.setup();
    at("/vms/web?tab=hardware");
    await screen.findByRole("table", { name: "Disks" });
    for (const [button, title] of [
      ["Edit General, CPU & memory", "Edit General, CPU & memory — web"],
      ["Add a disk", "Add a disk — web"],
      ["Edit Disks", "Edit Disks — web"],
      ["Add a network card", "Add a network card — web"],
      ["Edit Boot order", "Edit Boot order — web"],
      ["Edit Security", "Edit Security — web"],
    ] as const) {
      await user.click(screen.getByRole("button", { name: button }));
      const sheet = await screen.findByRole("dialog", { name: title });
      await user.click(within(sheet).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(sheet).not.toBeInTheDocument());
    }
    // 부팅 순서 서랍의 단추는 보이는 글도 "부팅 순서 고치기"다(펌웨어는 일반 서랍에서).
    expect(screen.getByRole("button", { name: "Edit Boot order" })).toHaveTextContent(
      "Edit Boot order",
    );
  });
});

// AI 도우미(계획 84): ⋯ 메뉴의 "AI에게 묻기"가 이 VM을 맥락으로 도우미를 연다. `assistant.use`가 없으면 없다.
it("asks the AI assistant about the VM from the header menu", async () => {
  resetAssistantEntry();
  mockLists({ vm: [vm("web", "stopped")], node: [NODE] });
  const page = at("/vms/web");
  await userEvent.click(await screen.findByRole("button", { name: "Actions for web" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Ask AI" }));
  expect(assistantState()).toEqual({
    open: true,
    ask: { context: { kind: "vm", name: "web" } },
  });
  page.unmount();
  resetAssistantEntry();
  mockLists({ vm: [vm("web", "stopped")], node: [NODE] });
  renderPage(<VmDetailPage />, {
    path: "/vms/:name",
    url: "/vms/web",
    as: { user: "00000000-0000-0000-0000-000000000009", name: "v", role: "viewer" },
  });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for web" }));
  await screen.findByRole("menuitem", { name: "View raw JSON…" });
  expect(screen.queryByRole("menuitem", { name: "Ask AI" })).not.toBeInTheDocument();
});
