// 계획 137: VM 목록 행 ⋯ 메뉴의 빠른 동작 — 마이그레이션·스냅샷·vCPU·메모리 변경·최적 배치에서 제외·편집
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Vm } from "@/api/types";
import { resetTasks } from "@/tasks/tasks";
import { hardware, NODE, task, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmMenu } from "@/vms/VmMenu";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const liveVm = (name = "web"): Vm => {
  const web = vm(name, "running");
  return { ...web, revision: 7, status: { ...web.status, hardware: hardware() } };
};

/** `PUT /vms/:key`의 본문과 If-Match를 모은다. `task`를 주면 핫플러그 Task 헤더로 답한다. */
function capturePut(taskId?: string) {
  const seen: { body: { spec: Vm["spec"] }; ifMatch: string | null }[] = [];
  server.use(
    http.put(apiUrl("/vms/:key"), async ({ request }) => {
      const body = (await request.json()) as { spec: Vm["spec"] };
      seen.push({ body, ifMatch: request.headers.get("If-Match") });
      return HttpResponse.json({}, taskId ? { headers: { "orbivisor-task": taskId } } : undefined);
    }),
  );
  return seen;
}

async function openMenu(name: string) {
  await userEvent.click(await screen.findByRole("button", { name: `Actions for ${name}` }));
  return screen.findByRole("menu");
}

it("offers the frequent actions in the row menu of a running VM", async () => {
  const web = liveVm();
  mockLists({ vm: [web], node: [NODE] });
  renderPage(<VmMenu vm={web} />);
  const menu = await openMenu("web");
  for (const name of ["Migrate", "Take snapshot", "Change vCPU and memory", "Edit", "Clone"]) {
    expect(within(menu).getByRole("menuitem", { name })).toBeInTheDocument();
  }
  expect(
    within(menu).getByRole("menuitemcheckbox", { name: "Exclude from optimal placement" }),
  ).not.toBeChecked();
});

it("hides config items without vm.config and the snapshot item without vm.snapshot", async () => {
  const web = liveVm();
  mockLists({ vm: [web], node: [NODE] });
  // 이 VM에는 전원·콘솔만(폴더 grant) — 편집 화면과 같은 권한 확인
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["cluster.read", "system.read", "vm.power", "vm.console"],
        root_contents: ["cluster.read", "vm.power", "vm.console"],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<VmMenu vm={web} />, { as: { ...ADMIN, role: "operator" } });
  const menu = await openMenu("web");
  await waitFor(() => expect(within(menu).queryByRole("menuitem", { name: "Edit" })).toBeNull());
  expect(within(menu).getByRole("menuitem", { name: "Stop" })).toBeInTheDocument();
  for (const name of ["Change vCPU and memory", "Take snapshot", "Migrate", "Clone"]) {
    expect(within(menu).queryByRole("menuitem", { name })).toBeNull();
  }
  expect(within(menu).queryByRole("menuitemcheckbox")).toBeNull();
});

it("adds vCPUs to a running VM within its maximum and tracks the hotplug task", async () => {
  const user = userEvent.setup();
  const web = liveVm();
  mockLists({ vm: [web], node: [NODE] });
  const puts = capturePut("t-hot");
  let taskRead = false;
  server.use(
    http.get(apiUrl("/tasks/:key"), () => {
      taskRead = true;
      return HttpResponse.json(task("t-hot", "vm-hotplug", web.id));
    }),
  );
  renderPage(<VmMenu vm={web} />);
  await openMenu("web");
  await user.click(screen.getByRole("menuitem", { name: "Change vCPU and memory" }));
  const dialog = await screen.findByRole("dialog", { name: "Change vCPU and memory of web" });
  expect(dialog).toHaveTextContent("Applies to the running VM right away, without a restart.");
  expect(dialog).toHaveTextContent("Now 2 · while running 2–8");
  expect(dialog).toHaveTextContent("Now 2048 MiB · while running 2048 MiB–16384 MiB");
  const apply = within(dialog).getByRole("button", { name: "Apply" });
  // 바꾸지 않으면 보내지 않는다
  expect(apply).toBeDisabled();
  const vcpus = within(dialog).getByLabelText("vCPUs");
  await user.clear(vcpus);
  await user.type(vcpus, "9");
  expect(dialog).toHaveTextContent("While running it can change between 2 and 8.");
  expect(apply).toBeDisabled();
  await user.clear(vcpus);
  await user.type(vcpus, "4");
  await user.click(apply);
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.ifMatch).toBe("7");
  expect(puts[0]!.body.spec.cpu.cores).toBe(4);
  expect(puts[0]!.body.spec.memory_mib).toBe(2048);
  await waitFor(() => expect(taskRead).toBe(true));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("says exactly why a running VM cannot change and leaves that field alone", async () => {
  const user = userEvent.setup();
  const web = vm("web", "running");
  const vmNoMax = {
    ...web,
    status: {
      ...web.status,
      hardware: hardware({ cpu: { sockets: 1, cores: 2, model: "host" } }),
    },
  };
  mockLists({ vm: [vmNoMax], node: [NODE] });
  const puts = capturePut("t-hot");
  server.use(
    http.get(apiUrl("/tasks/:key"), () => HttpResponse.json(task("t-hot", "vm-hotplug", web.id))),
  );
  renderPage(<VmMenu vm={vmNoMax} />);
  await openMenu("web");
  await user.click(screen.getByRole("menuitem", { name: "Change vCPU and memory" }));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByLabelText("vCPUs")).toBeDisabled();
  expect(dialog).toHaveTextContent("The VM was started without a maximum vCPU count.");
  const memory = within(dialog).getByLabelText("Memory (MiB)");
  await user.clear(memory);
  await user.type(memory, "4096");
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body.spec.cpu.cores).toBe(2);
  expect(puts[0]!.body.spec.memory_mib).toBe(4096);
});

it("changes only the spec of a stopped VM and shows the server's refusal", async () => {
  const user = userEvent.setup();
  const db = vm("db", "stopped");
  mockLists({ vm: [db], node: [NODE] });
  let calls = 0;
  server.use(
    http.put(apiUrl("/vms/:key"), () => {
      calls += 1;
      return calls === 1
        ? HttpResponse.json(
            { code: "revision_mismatch", message: "the VM changed" },
            { status: 409 },
          )
        : HttpResponse.json({});
    }),
  );
  const success = vi.spyOn(toast, "success");
  renderPage(<VmMenu vm={db} />);
  await openMenu("db");
  await user.click(screen.getByRole("menuitem", { name: "Change vCPU and memory" }));
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveTextContent("The VM is off. The change applies the next time it starts.");
  const vcpus = within(dialog).getByLabelText("vCPUs");
  await user.clear(vcpus);
  await user.type(vcpus, "6");
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await waitFor(() =>
    expect(success).toHaveBeenCalledWith(
      "Changed vCPU and memory of db. It applies the next time the VM starts.",
    ),
  );
  success.mockRestore();
});

it("blocks the item while a hardware change is in progress", async () => {
  const web = liveVm();
  mockLists({ vm: [web], node: [NODE], task: [task("t1", "vm-hotplug", web.id)] });
  renderPage(<VmMenu vm={web} />);
  const menu = await openMenu("web");
  const item = within(menu).getByRole("menuitem", { name: "Change vCPU and memory" });
  await waitFor(() => expect(item).toHaveAttribute("aria-disabled", "true"));
  expect(item).toHaveAccessibleDescription("A hardware change is still in progress.");
});

it("excludes a VM from optimal placement from its menu", async () => {
  const user = userEvent.setup();
  const web = liveVm();
  mockLists({ vm: [web], node: [NODE] });
  const puts = capturePut();
  renderPage(<VmMenu vm={web} />);
  await openMenu("web");
  await user.click(
    screen.getByRole("menuitemcheckbox", { name: "Exclude from optimal placement" }),
  );
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body.spec.placement).toEqual({ pinned: true });
  expect(puts[0]!.ifMatch).toBe("7");
});
