import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { List } from "@/api/live";
import { putResource } from "@/api/optimistic";
import type { Task, Vm } from "@/api/types";
import i18n from "@/i18n";
import { folder, snapshot, task, NODE, pool, vm, volume } from "@/test/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { resetTasks } from "@/tasks/tasks";
import { apiUrl, server } from "@/test/server";
import { guestKey } from "@/vms/guest";
import { VmListPage } from "@/vms/VmListPage";

const web = vm("web", "running");
const db = vm("db", "stopped", { spec: { ...vm("db", "stopped").spec, memory_mib: 4096 } });

// 찾기 칸은 줄이 8개를 넘을 때만 보인다(계획 85 틀 T1) — 찾기를 쓰는 시험은 이 VM들로 목록을 채운다(이름에 w·e·d 없음).
const pad = Array.from({ length: 8 }, (_, i) => vm(`u${i}`, "stopped"));

// 알림과 지켜보는 Task는 모듈 전역이므로 테스트마다 비운다.
afterEach(() => {
  toast.dismiss();
  resetTasks();
  window.localStorage.clear();
});

/** 일괄 막대의 동작을 눌러 확인 대화상자를 연다. */
async function openBulk(action: string) {
  const bar = screen.getByRole("region", { name: "Bulk actions" });
  await userEvent.click(within(bar).getByRole("button", { name: new RegExp(`^${action} \\(`) }));
  return screen.findByRole("dialog", { name: new RegExp(`^${action} \\d+ VMs?$`) });
}

/** 확인 대화상자에서 동작을 누른다. */
async function confirmBulk(dialog: HTMLElement, action: string) {
  await userEvent.click(within(dialog).getByRole("button", { name: action }));
}

function rowOf(name: string) {
  return screen.getByRole("link", { name }).closest("tr")!;
}

/** 도구 줄의 "실시간 사용량" 스위치를 켠다(기본 꺼짐) */
async function liveUsageOn() {
  await userEvent.click(await screen.findByRole("switch", { name: "Live usage" }));
}

it("lists, searches and sorts VMs", async () => {
  mockLists({ vm: [web, db, ...pad], node: [NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  const row = rowOf("db");
  expect(row).toHaveTextContent("Stopped");
  expect(row).toHaveTextContent("4 GiB");
  expect(rowOf("web")).toHaveTextContent("node-a");

  await userEvent.click(screen.getByRole("button", { name: /Name/ }));
  const names = screen.getAllByRole("link").map((a) => a.textContent);
  expect(names.filter((n) => n === "db" || n === "web")).toEqual(["db", "web"]);

  await userEvent.type(screen.getByLabelText("Search by name or IP"), "we");
  expect(screen.queryByRole("link", { name: "db" })).not.toBeInTheDocument();
});

it("starts a VM from its menu and selected VMs together", async () => {
  mockLists({ vm: [web, db, vm("app", "stopped")], node: [NODE] });
  const started: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
      started.push(`${String(params.action)}:${String(params.key)}`);
      return HttpResponse.json(task(`t-${started.length}`, "vm-start", String(params.key)), {
        status: 202,
      });
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Start" }));
  expect(await screen.findByText("Start db")).toBeInTheDocument();
  expect(started).toEqual([`start:${db.id}`]);

  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Start");
  // 실행 중인 web은 까닭과 함께 보이고 건너뛴다.
  expect(within(dialog).getByText("Possible: 2 · Not possible: 1")).toBeInTheDocument();
  expect(within(dialog).getByText("The VM is running.")).toBeInTheDocument();
  await confirmBulk(dialog, "Start");
  await waitFor(() => expect(started).toHaveLength(3));
  expect(started.slice(1).sort()).toEqual(
    [`start:${db.id}`, `start:${vm("app", "stopped").id}`].sort(),
  );
});

it("force stops a VM while a snapshot is being taken but not while one is reverted", async () => {
  const running = (id: string, kind: Task["spec"]["op"]["kind"]) => ({
    ...task(id, kind, web.id),
    status: { state: "running" as const, error: null },
  });
  mockLists({ vm: [web], node: [NODE], task: [running("t-create", "snapshot-create")] });
  const sent: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ request }) => {
      sent.push(new URL(request.url).search);
      return HttpResponse.json(task("t-stop", "vm-stop", web.id), { status: 202 });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  // Task 목록을 읽은 뒤에 메뉴를 연다.
  await waitFor(() => expect(queryClient.getQueryData(["list", "task"])).toBeDefined());
  await userEvent.click(screen.getByRole("button", { name: "Actions for web" }));
  // 서버는 만들기 중 강제 정지를 받는다(만들기가 실패로 끝난다).
  await userEvent.click(await screen.findByRole("menuitem", { name: "Force stop" }));
  await userEvent.click(
    within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Force stop" }),
  );
  await waitFor(() => expect(sent).toEqual(["?mode=force"]));

  // 되돌리기 중에는 막고 까닭을 보인다.
  queryClient.setQueryData<List<Task>>(["list", "task"], {
    revision: 2,
    items: [running("t-revert", "snapshot-revert")],
  });
  await userEvent.click(screen.getByRole("button", { name: "Actions for web" }));
  const item = await screen.findByRole("menuitem", { name: "Force stop" });
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveAccessibleDescription("Not available while a snapshot is being reverted.");
  expect(screen.getByRole("menuitem", { name: "Stop" })).not.toHaveAttribute("aria-disabled");
});

it("blocks starting a VM whose start is still pending, alone or with others", async () => {
  const app = vm("app", "stopped");
  const starting = task("t-start", "vm-start", db.id);
  mockLists({ vm: [web, db, app], node: [NODE], task: [starting] });
  const started: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
      started.push(String(params.key));
      return HttpResponse.json(task(`t-p${started.length}`, "vm-start", String(params.key)), {
        status: 202,
      });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  // Task 목록을 읽은 뒤에 메뉴를 연다.
  await waitFor(() => expect(queryClient.getQueryData(["list", "task"])).toBeDefined());
  await userEvent.click(screen.getByRole("button", { name: "Actions for db" }));
  const start = await screen.findByRole("menuitem", { name: "Start" });
  expect(start).toHaveAttribute("aria-disabled", "true");
  expect(start).toHaveAccessibleDescription("A power action is still in progress.");
  // 골라도 시작하지 않는다.
  await userEvent.click(start);
  await userEvent.keyboard("{Escape}");

  // 여럿을 시작할 때도 db는 건너뛴다.
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Start");
  expect(within(dialog).getByText("A power action is still in progress.")).toBeInTheDocument();
  await confirmBulk(dialog, "Start");
  await waitFor(() => expect(started).toEqual([app.id]));
});

it("deletes only after the name is typed", async () => {
  mockLists({ vm: [db], node: [NODE] });
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/vms/${db.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<VmListPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  const confirm = within(dialog).getByRole("button", { name: "Delete" });
  expect(confirm).toBeDisabled();
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  // 스냅샷이 없으면 고를 것이 없다.
  expect(within(dialog).queryByRole("checkbox")).not.toBeInTheDocument();
  await userEvent.click(confirm);
  expect(await screen.findByText("Deleted db.")).toBeInTheDocument();
  expect(deleted).toBe(true);
});

it("deletes the snapshots one by one before the VM", async () => {
  const first = snapshot("before", db, 1);
  const second = snapshot("after", db, 2, { spec: { parent: first.id } });
  mockLists({ vm: [db], node: [NODE], snapshot: [first, second, snapshot("x", web, 3)] });
  const removed: string[] = [];
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/vms/${db.id}/snapshots/:name`), ({ params }) => {
      removed.push(String(params.name));
      return HttpResponse.json(task(`t-${String(params.name)}`, "snapshot-delete", db.id), {
        status: 202,
      });
    }),
    http.delete(apiUrl(`/vms/${db.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  const succeed = (...ids: string[]) =>
    queryClient.setQueryData<List<Task>>(["list", "task"], {
      revision: 2,
      items: ids.map((id) => ({
        ...task(`t-${id}`, "snapshot-delete", db.id),
        status: { state: "succeeded", error: null },
      })),
    });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  const confirm = within(dialog).getByRole("button", { name: "Delete" });
  // 스냅샷이 남으면 서버가 지우지 않으므로 고르기 전에는 막고 까닭을 보인다.
  expect(confirm).toBeDisabled();
  expect(dialog).toHaveTextContent("A VM with snapshots cannot be deleted.");
  await userEvent.click(
    within(dialog).getByRole("checkbox", { name: "Also delete all 2 of its snapshots" }),
  );
  expect(dialog).not.toHaveTextContent("A VM with snapshots cannot be deleted.");
  await userEvent.click(confirm);

  // 앞 스냅샷의 Task가 끝나야 다음을 지우고, 모두 끝나야 VM을 지운다.
  await waitFor(() => expect(removed).toEqual([first.id]));
  expect(await screen.findByText("Delete snapshot before of db")).toBeInTheDocument();
  // 다음 DELETE를 함께 보내지 않았다.
  expect(removed).toEqual([first.id]);
  expect(dialog).toHaveTextContent("This cannot be cancelled once started.");
  // 지운 스냅샷이 목록에서 빠져도 누를 때의 수를 그대로 보인다.
  queryClient.setQueryData(["list", "snapshot"], { revision: 3, items: [second] });
  await new Promise((r) => setTimeout(r, 20));
  expect(dialog).toHaveTextContent("Also delete all 2 of its snapshots");
  succeed(first.id);
  await waitFor(() => expect(removed).toEqual([first.id, second.id]));
  expect(deleted).toBe(false);
  succeed(first.id, second.id);
  expect(await screen.findByText("Deleted db.")).toBeInTheDocument();
  expect(deleted).toBe(true);
  await waitFor(() => expect(screen.getByRole("button", { name: "Actions for db" })).toHaveFocus());
});

it("waits for a snapshot being taken before deleting", async () => {
  const taking = snapshot("taking", db, 1, { status: { phase: "pending", created_at: null } });
  mockLists({ vm: [db], node: [NODE], snapshot: [taking] });
  const sent: string[] = [];
  server.use(
    http.delete(apiUrl(`/vms/${db.id}/*`), ({ request }) => {
      sent.push(request.url);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<VmListPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  await userEvent.click(within(dialog).getByRole("checkbox", { name: "Also delete its snapshot" }));
  expect(dialog).toHaveTextContent("A snapshot of this VM is still being taken.");
  expect(within(dialog).getByRole("button", { name: "Delete" })).toBeDisabled();
  expect(sent).toEqual([]);
});

it("keeps the VM when a snapshot cannot be deleted", async () => {
  const only = snapshot("before", db, 1);
  mockLists({ vm: [db], node: [NODE], snapshot: [only] });
  let deleted = false;
  server.use(
    http.delete(apiUrl(`/vms/${db.id}/snapshots/${only.id}`), () =>
      HttpResponse.json(task("t-s", "snapshot-delete", db.id), { status: 202 }),
    ),
    http.delete(apiUrl(`/vms/${db.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  await userEvent.click(within(dialog).getByRole("checkbox", { name: "Also delete its snapshot" }));
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(queryClient.getQueryCache().hasListeners()).toBe(true));
  queryClient.setQueryData<List<Task>>(["list", "task"], {
    revision: 2,
    items: [
      { ...task("t-s", "snapshot-delete", db.id), status: { state: "failed", error: "disk busy" } },
    ],
  });
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("disk busy");
  expect(deleted).toBe(false);
  expect(dialog).toBeVisible();
});

it("deletes nothing when the VM has started since the dialog opened", async () => {
  const only = snapshot("before", db, 1);
  mockLists({ vm: [db], node: [NODE], snapshot: [only] });
  const sent: string[] = [];
  server.use(
    http.delete(apiUrl(`/vms/${db.id}/*`), ({ request }) => {
      sent.push(request.url);
      return new HttpResponse(null, { status: 204 });
    }),
    http.delete(apiUrl(`/vms/${db.id}`), ({ request }) => {
      sent.push(request.url);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  await userEvent.click(within(dialog).getByRole("checkbox", { name: "Also delete its snapshot" }));
  // 대화상자가 열린 동안 다른 곳에서 VM을 시작했다.
  queryClient.setQueryData(["list", "vm"], { revision: 3, items: [vm("db", "running")] });
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("Stop the VM first.");
  expect(sent).toEqual([]);
  expect(dialog).toBeVisible();
});

it("waits for the snapshots before offering a delete", async () => {
  mockLists({ vm: [db], node: [NODE] });
  server.use(
    http.get(apiUrl("/snapshots"), () =>
      HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
    ),
  );
  renderPage(<VmListPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for db" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.type(within(dialog).getByLabelText("Type db to confirm"), "db");
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
  expect(within(dialog).getByRole("button", { name: "Delete" })).toBeDisabled();
});

it("hides changes from viewers", async () => {
  mockLists({ vm: [web], node: [NODE] });
  renderPage(<VmListPage />, { as: { user: "u", name: "v", role: "viewer" } });
  await screen.findByRole("link", { name: "web" });
  expect(screen.queryByRole("link", { name: "Create VM" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Actions for web" })).not.toBeInTheDocument();
  expect(screen.queryByRole("checkbox", { name: "Select web" })).not.toBeInTheDocument();
});

it("says why the list could not be read", async () => {
  mockLists({ node: [NODE] });
  server.use(
    http.get(apiUrl("/vms"), () =>
      HttpResponse.json({ code: "forbidden", message: "permission denied" }, { status: 403 }),
    ),
  );
  renderPage(<VmListPage />);
  expect(await screen.findByText("You do not have permission to do this.")).toBeInTheDocument();
});

it("marks the sort order on header cells and ignores a bad saved sort", async () => {
  window.localStorage.setItem("opl.vms.sort", JSON.stringify([{ id: "secret", desc: 1 }]));
  mockLists({ vm: [web, db], node: [NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  const header = screen.getByRole("columnheader", { name: /Name/ });
  expect(header).toHaveAttribute("aria-sort", "none");
  await userEvent.click(within(header).getByRole("button"));
  expect(header).toHaveAttribute("aria-sort", "ascending");
  await userEvent.click(within(header).getByRole("button"));
  expect(header).toHaveAttribute("aria-sort", "descending");
  expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.cols.vms`)!)).toEqual({
    hidden: [],
    sort: "-name",
  });
  expect(screen.getByRole("columnheader", { name: "Actions" })).not.toHaveAttribute("aria-sort");
});

it("moves the old saved sort over", async () => {
  window.localStorage.setItem("opl.vms.sort", JSON.stringify([{ id: "memory", desc: true }]));
  mockLists({ vm: [web, db], node: [NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  expect(screen.getByRole("columnheader", { name: /Memory/ })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
});

it("shows a fault tolerant VM once, with the node of its copy or why it is not protected", async () => {
  const ft = (name: string, status: Partial<NonNullable<Vm["status"]["ft"]>>) => {
    const base = vm(name, "running");
    return vm(name, "running", {
      spec: { ...base.spec, ft: {} },
      status: {
        ...base.status,
        ft: {
          epoch: 1,
          primary: NODE.id,
          secondary: "n-b",
          state: { kind: "protected" },
          ...status,
        },
      },
    });
  };
  const paused = ft("paused", { state: { kind: "paused" } });
  mockLists({
    vm: [web, ft("pair", {}), paused],
    node: [NODE, { ...NODE, id: "n-b", name: "node-b" }],
  });
  renderPage(<VmListPage />);
  expect(await screen.findAllByRole("link", { name: "pair" })).toHaveLength(1);
  await waitFor(() => expect(rowOf("pair")).toHaveTextContent("node-aPrimaryProtected"));
  expect(rowOf("paused")).toHaveTextContent("PrimaryPaused");
  expect(rowOf("web")).not.toHaveTextContent("Primary");
  // Secondary도 자기 노드의 자원을 쓰므로 바로 아래에 한 줄 더(고를 수 없다). 풀린 VM에는 없다.
  const copy = rowOf("pair").nextElementSibling as HTMLElement;
  expect(copy).toHaveTextContent(/pair.*In sync.*node-bSecondaryProtected/);
  expect(within(copy).queryByRole("checkbox")).not.toBeInTheDocument();
  expect(screen.getAllByText("Secondary")).toHaveLength(1);
});

it("shows a dash for a VM without a node", async () => {
  const loose = vm("loose", "stopped", { spec: { ...vm("loose", "stopped").spec, node: null } });
  mockLists({ vm: [loose], node: [NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "loose" });
  expect(within(rowOf("loose")).getAllByRole("cell")[3]).toHaveTextContent(/^—$/);
});

it("acts only on selected VMs that the search still shows", async () => {
  const app = vm("app", "stopped");
  mockLists({ vm: [web, db, app, ...pad], node: [NODE] });
  const started: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
      started.push(String(params.key));
      return HttpResponse.json(task(`t-f${started.length}`, "vm-start", String(params.key)), {
        status: 202,
      });
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  await userEvent.type(screen.getByLabelText("Search by name or IP"), "d");
  // 가려진 행은 고르기에서 빠진다.
  expect(screen.getByText("1 selected")).toBeInTheDocument();
  const dialog = await openBulk("Start");
  await confirmBulk(dialog, "Start");
  await waitFor(() => expect(started).toEqual([db.id]));
  await userEvent.click(within(dialog).getByRole("button", { name: "Done" }));
  await userEvent.clear(screen.getByLabelText("Search by name or IP"));
  expect(screen.getByRole("checkbox", { name: "Select app" })).not.toBeChecked();
});

it("names the VM that failed and sums up a bulk action", async () => {
  const app = vm("app", "stopped");
  // db의 Task는 이미 끝났다(목록에 있으면 기다림이 곧 끝난다).
  const done = {
    ...task("t-bulk", "vm-start", db.id),
    status: { state: "succeeded", error: null },
  };
  mockLists({ vm: [web, db, app], node: [NODE], task: [done as Task] });
  const started: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
      if (params.key === app.id) {
        return HttpResponse.json({ code: "conflict", message: "busy" }, { status: 409 });
      }
      started.push(String(params.key));
      return HttpResponse.json(task("t-bulk", "vm-start", String(params.key)), { status: 202 });
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Start");
  await confirmBulk(dialog, "Start");
  // VM마다 결과를 보이고, 알림 하나로 묶는다. 실행 중인 web은 건너뛴다.
  expect(await within(dialog).findByText("Failed: busy")).toBeInTheDocument();
  expect(await within(dialog).findByText("Succeeded")).toBeInTheDocument();
  expect(
    await screen.findByText("Start: 1 of 2 succeeded, 1 failed. 1 VM skipped."),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "View tasks" })).toBeInTheDocument();
  expect(started).toEqual([db.id]);
});

it("shows why a VM pinned to a node in maintenance did not start", async () => {
  mockLists({ vm: [web, db, ...pad], node: [NODE] });
  const message =
    'node "node-a" is in maintenance and no other node can run this VM; end maintenance first';
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), () =>
      HttpResponse.json({ code: "node_unavailable", message }, { status: 409 }),
    ),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  await userEvent.type(screen.getByLabelText("Search by name or IP"), "d");
  const dialog = await openBulk("Start");
  await confirmBulk(dialog, "Start");
  expect(
    await within(dialog).findByText(`Failed: The node is unavailable: ${message}`),
  ).toBeInTheDocument();
});

/** 펜싱이 켜졌고 계획 135를 아는 노드 */
const HA_NODE = {
  ...NODE,
  status: {
    ...NODE.status,
    ha: { fencing: "watchdog" as const, recover_after_secs: 65 },
    features: ["ha-live-enable"],
  },
};

it("marks HA VMs", async () => {
  const ha = vm("app", "running", { spec: { ...vm("app", "running").spec, ha: true } });
  mockLists({
    vm: [web, ha],
    node: [{ ...NODE, status: { ...NODE.status, ha: HA_NODE.status.ha } }],
  });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  // HA 열: 켠 VM은 "On", 아닌 VM은 "—"(읽어 주기는 "Off")
  expect(within(rowOf("app")).getByText("On")).toBeInTheDocument();
  expect(within(rowOf("web")).queryByText("On")).not.toBeInTheDocument();
  expect(within(rowOf("web")).getByText("Off")).toHaveClass("sr-only");
  // 옛 노드가 남은 클러스터에서는 목록에서 켜고 끄지 않는다(서버의 409).
  expect(within(rowOf("web")).queryByRole("switch")).not.toBeInTheDocument();
});

it("shows HA protection and why HA can't be turned on (plan 135)", async () => {
  const pending = vm("app", "running", {
    spec: { ...vm("app", "running").spec, ha: true },
    status: { ...vm("app", "running").status, ha: { relocations: [], protect_pending: "0000-1" } },
  });
  const tpl = vm("tpl", "stopped", { spec: { ...vm("tpl", "stopped").spec, template: true } });
  mockLists({ vm: [web, pending, tpl], node: [HA_NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  expect(within(rowOf("app")).getByText("Protection pending")).toBeInTheDocument();
  expect(within(rowOf("app")).getByRole("switch", { name: "Turn off HA for app" })).toBeChecked();
  // 템플릿은 켤 수 없다: 스위치를 막고 까닭을 읽어 준다.
  const tplSwitch = within(rowOf("tpl")).getByRole("switch", { name: "Turn on HA for tpl" });
  expect(tplSwitch).toBeDisabled();
  expect(tplSwitch).toHaveAccessibleDescription("Templates can't use HA.");
  // 까닭은 "Unavailable"에 올리거나 초점을 두면 바로 보인다(브라우저 title을 기다리지 않는다).
  const unavailable = within(rowOf("tpl")).getByText("Unavailable");
  expect(unavailable).toHaveAttribute("tabindex", "0");
  await userEvent.hover(unavailable);
  expect(await screen.findByRole("tooltip")).toHaveTextContent("Templates can't use HA.");
});

it("shows the no-replica warning only for VMs with HA on", async () => {
  const on = (name: string, ha: boolean) => {
    const base = vm(name, "running");
    return {
      ...base,
      spec: { ...base.spec, ha, disks: [{ volume: "root", bus: "virtio-blk" as const }] },
    };
  };
  mockLists({
    vm: [on("app", true), on("lab", false)],
    node: [HA_NODE],
    volume: [volume("root", "local")],
    "storage-pool": [pool("local")],
  });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  expect(await within(rowOf("app")).findByText(/has no replica/)).toBeInTheDocument();
  const lab = within(rowOf("lab"));
  expect(lab.queryByText(/has no replica/)).not.toBeInTheDocument();
  // 켜기 전에 알 수 있게 스위치 칸의 title에 남는다.
  expect(lab.getByTitle(/has no replica/)).toBeInTheDocument();
});

it("turns HA on from the list and asks before turning it off", async () => {
  const app = vm("app", "running", { spec: { ...vm("app", "running").spec, ha: true } });
  mockLists({ vm: [web, app], node: [HA_NODE] });
  const bodies: { key: string; enabled: boolean }[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/ha"), async ({ request, params }) => {
      const body = (await request.json()) as { enabled: boolean };
      bodies.push({ key: String(params.key), enabled: body.enabled });
      return HttpResponse.json(web);
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  await userEvent.click(within(rowOf("web")).getByRole("switch", { name: "Turn on HA for web" }));
  await waitFor(() => expect(bodies).toEqual([{ key: web.id, enabled: true }]));
  // 끄기는 확인한 뒤에
  await userEvent.click(within(rowOf("app")).getByRole("switch", { name: "Turn off HA for app" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Turn off HA for app?" });
  expect(bodies).toHaveLength(1);
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn off HA" }));
  await waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1]).toEqual({ key: app.id, enabled: false });
});

it("hides the HA switch without vm.config", async () => {
  mockLists({ vm: [web], node: [HA_NODE] });
  renderPage(<VmListPage />, { as: { ...ADMIN, role: "viewer" } });
  await screen.findByRole("link", { name: "web" });
  expect(within(rowOf("web")).queryByRole("switch")).not.toBeInTheDocument();
});

it("turns HA on for several VMs and says why some are skipped", async () => {
  const app = vm("app", "running", { spec: { ...vm("app", "running").spec, ha: true } });
  mockLists({ vm: [web, app], node: [HA_NODE] });
  const keys: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/ha"), ({ params }) => {
      keys.push(String(params.key));
      return HttpResponse.json(web);
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Turn on HA");
  expect(within(dialog).getByText("Already on.")).toBeInTheDocument();
  await confirmBulk(dialog, "Turn on HA");
  await waitFor(() => expect(keys).toEqual([web.id]));
});

it("has no accessibility violations", async () => {
  mockLists({ vm: [web, db], node: [NODE] });
  const { container } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  // 화면 하나만 그리므로 랜드마크(사이드바·main)는 셸 시험이 본다.
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("deletes several VMs only after their count is typed", async () => {
  const app = vm("app", "stopped");
  mockLists({ vm: [web, db, app], node: [NODE] });
  const deleted: string[] = [];
  server.use(
    http.delete(apiUrl("/vms/:key"), ({ params }) => {
      deleted.push(String(params.key));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Delete");
  // 실행 중인 web은 영향 목록에 까닭과 함께 있고 지우지 않는다.
  expect(within(dialog).getByRole("table", { name: "Affected VMs" })).toHaveTextContent("web");
  const confirm = within(dialog).getByRole("button", { name: "Delete" });
  expect(confirm).toBeDisabled();
  // 입력할 수는 고른 3이 아니라 실제로 지울 2다.
  expect(dialog).toHaveTextContent("2 of the 3 selected VMs will be affected.");
  await userEvent.type(within(dialog).getByLabelText("Type 2 to confirm"), "3");
  expect(confirm).toBeDisabled();
  await userEvent.clear(within(dialog).getByLabelText("Type 2 to confirm"));
  await userEvent.type(within(dialog).getByLabelText("Type 2 to confirm"), "2");
  await userEvent.click(confirm);
  await waitFor(() => expect(deleted.sort()).toEqual([db.id, app.id].sort()));
  expect(
    await screen.findByText("Delete: 2 of 2 succeeded, 0 failed. 1 VM skipped."),
  ).toBeVisible();
  // 고르기를 풀었다.
  await userEvent.click(within(dialog).getByRole("button", { name: "Done" }));
  expect(screen.getByRole("checkbox", { name: "Select web" })).not.toBeChecked();
});

it("shows the live state of the chosen VMs while the bulk dialog is open", async () => {
  const app = vm("app", "stopped");
  mockLists({ vm: [db, app], node: [NODE] });
  const { queryClient } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Delete");
  await userEvent.type(within(dialog).getByLabelText("Type 2 to confirm"), "2");
  const confirm = within(dialog).getByRole("button", { name: "Delete" });
  expect(confirm).toBeEnabled();

  // 대화상자가 열린 동안 누가 app을 켰다.
  act(() => putResource(queryClient, "vm", { ...vm("app", "running"), id: app.id, revision: 9 }));
  const row = within(within(dialog).getByRole("table", { name: "Affected VMs" }))
    .getByRole("cell", { name: "app" })
    .closest("tr")!;
  await waitFor(() => expect(within(row).getByTestId("vm-phase")).toHaveTextContent("Running"));
  expect(row).toHaveTextContent("The VM is running.");
  // 할 수가 1로 줄어 다시 입력해야 한다.
  expect(within(dialog).getByLabelText("Type 1 to confirm")).toHaveValue("2");
  expect(confirm).toBeDisabled();
});

it("sends at most four requests at once", async () => {
  const many = ["a1", "a2", "a3", "a4", "a5", "a6"].map((n) => vm(n, "stopped"));
  mockLists({ vm: many, node: [NODE] });
  let running = 0;
  let most = 0;
  let count = 0;
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), async ({ params }) => {
      running += 1;
      most = Math.max(most, running);
      await new Promise((resolve) => setTimeout(resolve, 20));
      running -= 1;
      count += 1;
      return HttpResponse.json(task(`t-c${count}`, "vm-start", String(params.key)), {
        status: 202,
      });
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "a1" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  const dialog = await openBulk("Start");
  await confirmBulk(dialog, "Start");
  await waitFor(() => expect(count).toBe(6));
  expect(most).toBe(4);
  expect(within(dialog).getAllByText("Requested…")).toHaveLength(6);
});

it("migrates to the chosen node and snapshots with a bulk name", async () => {
  const other = { ...NODE, id: "n2", name: "node-b" };
  const app = vm("app", "running");
  mockLists({ vm: [web, app], node: [NODE, other] });
  const migrated: unknown[] = [];
  const snapped: { name: string; memory: boolean }[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/migrate"), async ({ request, params }) => {
      migrated.push({ key: params.key, ...((await request.json()) as object) });
      return HttpResponse.json(task(`t-m${migrated.length}`, "vm-migrate", String(params.key)), {
        status: 202,
      });
    }),
    http.post(apiUrl("/vms/:key/snapshots"), async ({ request, params }) => {
      snapped.push((await request.json()) as { name: string; memory: boolean });
      return HttpResponse.json(
        task(`t-s${snapped.length}`, "snapshot-create", String(params.key)),
        {
          status: 202,
        },
      );
    }),
  );
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "app" });
  await userEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  let dialog = await openBulk("Migrate");
  // 처음 고른 node-a에는 이미 있다.
  expect(within(dialog).getAllByText("Already on this node.")).toHaveLength(2);
  await userEvent.selectOptions(within(dialog).getByLabelText("Target node"), "n2");
  // 픽스처 노드는 아키텍처를 모르므로 virt VM의 대상이 아니다.
  expect(within(dialog).getAllByText(/Cannot run on this node/)).toHaveLength(2);
  // 취소하면 고른 채로 남는다.
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  dialog = await openBulk("Snapshot");
  expect(
    within(dialog).getByText(/^Snapshot name: bulk-\d{8}-\d{4} \(disks only\)$/),
  ).toBeVisible();
  await confirmBulk(dialog, "Snapshot");
  await waitFor(() => expect(snapped).toHaveLength(2));
  expect(snapped[0]!.name).toMatch(/^bulk-\d{8}-\d{4}$/);
  expect(snapped[0]!.memory).toBe(false);
  expect(migrated).toEqual([]);
});

it("previews a VM in a drawer", async () => {
  mockLists({ vm: [web, db], node: [NODE] });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "web" });
  await userEvent.click(within(rowOf("web")).getAllByRole("cell")[2]!);
  const peek = await screen.findByRole("dialog", { name: "web" });
  expect(peek).toHaveTextContent("node-a");
  expect(within(peek).getByRole("link", { name: "Open" })).toHaveAttribute("href", "/vms/web");
  expect(within(peek).getByRole("link", { name: "Console" })).toBeInTheDocument();
  // 정지는 확인을 받는다.
  await userEvent.click(within(peek).getByRole("button", { name: "Stop" }));
  expect(await screen.findByRole("alertdialog", { name: "Stop web?" })).toBeInTheDocument();
});

it("opens the details beside the list on a wide screen and follows j/k (plan 110-5)", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(min-width: 1280px)",
  })) as typeof window.matchMedia;
  try {
    mockLists({ vm: [web, db], node: [NODE] });
    const user = userEvent.setup();
    const { router } = renderPage(<VmListPage />, { path: "/vms", url: "/vms?sel=web" });
    // 주소로 연 판: 목록은 그대로 있고 그 옆에 web의 상세
    const panel = await waitFor(() => {
      const el = document.querySelector<HTMLElement>("[data-dock-panel]");
      expect(el).not.toBeNull();
      return el!;
    });
    expect(within(panel).getByRole("heading", { name: "web" })).toBeInTheDocument();
    expect(panel).toHaveTextContent("node-a");
    expect(screen.getByRole("link", { name: "db" })).toBeInTheDocument();
    expect(rowOf("web")).toHaveAttribute("aria-current", "true");
    // 판이 열리면 낮은 순위 열(vCPU — 3순위)을 감춰 줄 끝 동작이 밀려나지 않게
    expect(screen.getByRole("columnheader", { name: /vCPU/ })).toHaveClass("hidden");
    // 줄을 누르면 판이 그 VM으로, 주소도 따라간다
    await user.click(within(rowOf("db")).getAllByRole("cell")[2]!);
    await waitFor(() => expect(router.state.location.search).toBe("?sel=db"));
    expect(within(panel).getByRole("heading", { name: "db" })).toBeInTheDocument();
    // k로 위 줄 — 판이 따라간다
    await user.keyboard("k");
    await waitFor(() => expect(router.state.location.search).toBe("?sel=web"));
    // Esc로 닫는다(목록은 남는다)
    await user.keyboard("{Escape}");
    await waitFor(() => expect(document.querySelector("[data-dock-panel]")).toBeNull());
    expect(router.state.location.search).toBe("");
    expect(screen.getByRole("columnheader", { name: /vCPU/ })).not.toHaveClass("hidden");
    expect(screen.getByRole("link", { name: "web" })).toBeInTheDocument();
  } finally {
    window.matchMedia = original;
  }
});

it("shows the first steps in the page guide only while there are no VMs", async () => {
  mockLists({ node: [NODE] });
  renderPage(<VmListPage />);
  const guide = await screen.findByRole("region", { name: "About this page" });
  expect(await within(guide).findByRole("link", { name: "Create a storage pool" })).toHaveAttribute(
    "href",
    "/storage-pools?create=1",
  );
  // 홈의 첫 걸음 카드를 VM 목록에 두 벌 두지 않는다
  expect(screen.queryByRole("region", { name: "First steps" })).not.toBeInTheDocument();
});

it("puts a power button on each phone card", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    mockLists({ vm: [web, db], node: [NODE] });
    renderPage(<VmListPage />);
    const list = await screen.findByRole("list", { name: "Virtual machines" });
    await within(list).findByRole("link", { name: "db" });
    const cards = within(list).getAllByRole("listitem");
    const card = (name: string) => cards.find((c) => within(c).queryByRole("link", { name }))!;
    expect(within(card("web")).getByRole("button", { name: "Stop web" })).toBeInTheDocument();
    expect(within(card("db")).getByRole("button", { name: "Start db" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "First steps" })).not.toBeInTheDocument();
  } finally {
    window.matchMedia = original;
  }
});

it("offers to create the first VM when there is none", async () => {
  mockLists({ vm: [], node: [NODE] });
  renderPage(<VmListPage />);
  expect(await screen.findByText("No virtual machines.")).toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에만 있다(빈 상태 판에는 없다)
  const empty = screen
    .getByText("No virtual machines.")
    .closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(within(empty).queryByRole("link")).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Create VM" })).toHaveAttribute("href", "/vms/-new");
  expect(screen.getByRole("link", { name: "Quick start from a template" })).toHaveAttribute(
    "href",
    "/templates",
  );
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});

it("splits a long list into pages of 50 and shows each VM's address (plan 77-6)", async () => {
  const many = Array.from({ length: 131 }, (_, i) =>
    vm(`vm-${String(i).padStart(3, "0")}`, i % 2 ? "stopped" : "running"),
  );
  const fixed = {
    ...many[0]!,
    spec: {
      ...many[0]!.spec,
      cloud_init: {
        networks: [{ ipv4: { mode: "static", address: "10.0.0.5/24" } }],
      },
    },
  } as (typeof many)[number];
  mockLists({ vm: [fixed, ...many.slice(1)], node: [NODE] });
  const { container } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "vm-000" });
  const table = screen.getByRole("table", { name: "Virtual machines" });
  // 머리 두 줄(묶음 띠 + 열 머리)과 50행
  expect(within(table).getAllByRole("row")).toHaveLength(52);
  expect(screen.getByRole("navigation", { name: "Pages" })).toHaveTextContent("1–50 of 131");
  expect(within(rowOf("vm-000")).getByText("10.0.0.5")).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: /IP address/ })).toBeInTheDocument();
  // 머리줄의 "만들기 ▾"와 겹치지 않게 이 화면의 단추는 "VM 만들기"
  expect(screen.getByRole("link", { name: "Create VM" })).toHaveAttribute("href", "/vms/-new");
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(await screen.findByRole("link", { name: "vm-050" })).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "vm-000" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);

  // 검색·정렬이 바뀌면 1쪽부터(3쪽에 머물러 맞는 행이 앞쪽에 숨지 않게)
  const pages = screen.getByRole("navigation", { name: "Pages" });
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(pages).toHaveTextContent("101–131 of 131");
  await userEvent.type(screen.getByLabelText("Search by name or IP"), "vm-");
  expect(pages).toHaveTextContent("1–50 of 131");
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(pages).toHaveTextContent("51–100 of 131");
  await userEvent.click(screen.getByRole("button", { name: /Name/ }));
  expect(pages).toHaveTextContent("1–50 of 131");
  // VM 131개 × 할당·사용 열(계획 80) — 바쁜 CI 러너에서 5초 기본 한도를 넘김(탐침 a5928c65)
}, 20_000);

it("shows only the guest address cached for the VM's current node and state (plan 77-6)", async () => {
  const off = vm("off", "stopped");
  mockLists({ vm: [web, off], node: [NODE] });
  const { queryClient } = renderPage(<VmListPage />);
  const answered = (ip: string) => ({
    state: "answered" as const,
    info: { collected_at: 1, interfaces: [{ name: "eth0", addresses: [{ ip, prefix: 24 }] }] },
  });
  // web의 지금 키와, 예전에 다른 노드에 있던 때의 키
  queryClient.setQueryData(guestKey(web), answered("10.0.0.7"));
  queryClient.setQueryData(["guest", web.id, "n-old", "running"], answered("10.9.9.9"));
  // 꺼진 VM에 남은 예전 실행 때의 키
  queryClient.setQueryData(["guest", off.id, "n1", "running"], answered("10.0.0.8"));
  await screen.findByRole("link", { name: "web" });
  expect(within(rowOf("web")).getByText("10.0.0.7")).toBeInTheDocument();
  expect(rowOf("web")).not.toHaveTextContent("10.9.9.9");
  expect(rowOf("off")).not.toHaveTextContent("10.0.0.8");
});

// 계획 80-6: VM 사용 목록을 아는 노드(접속한 노드 n1)
const LIVE_NODE = { ...NODE, status: { ...NODE.status, features: ["vm-metrics-list"] } };

function usageOf(v: ReturnType<typeof vm>, cpu: number) {
  return {
    vm: v.id,
    name: v.name,
    node: "n1",
    phase: v.status.phase,
    alloc: { vcpus: 2, memory_mib: v.spec.memory_mib, disk_bytes: 0 },
    usage: "ok",
    samples: [
      { t: 1_000, cpu: cpu / 2, mem_rss_mib: 512, disk_read_bps: 0, disk_write_bps: 0 },
      {
        t: 6_000,
        cpu,
        mem_rss_mib: 1024,
        disk_read_bps: 2048,
        disk_write_bps: 0,
        net_rx_bps: 3072,
        net_tx_bps: 1024,
      },
    ],
  };
}

it("shows saved-view tabs with counts and filter chips (plan 80-6)", async () => {
  const node2 = { ...NODE, id: "n2", name: "node-b" };
  const other = vm("other", "running", {
    spec: { ...vm("other", "running").spec, node: "n2" },
    status: { ...vm("other", "running").status, node: "n2" },
  });
  mockLists({ vm: [web, db, other], node: [NODE, node2] });
  const user = userEvent.setup();
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  const tabs = screen.getByRole("list", { name: "Views" });
  expect(within(tabs).getByRole("button", { name: "All 3" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(within(tabs).getByRole("button", { name: "Running 2" })).toBeInTheDocument();
  // 0개인 기본 보기(실패·고정·CPU 변경 대기)는 숨고, "이 노드"는 없다(리뷰 1 작음 6)
  expect(within(tabs).queryByRole("button", { name: /^Failed/ })).not.toBeInTheDocument();
  expect(within(tabs).queryByRole("button", { name: /node/i })).not.toBeInTheDocument();
  await user.click(within(tabs).getByRole("button", { name: "Stopped 1" }));
  expect(within(tabs).getByRole("button", { name: "Stopped 1" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(screen.queryByRole("link", { name: "web" })).not.toBeInTheDocument();
  await user.click(within(tabs).getByRole("button", { name: "All 3" }));

  // 노드 칩: 고르면 "노드: node-b"와 지우기
  await user.click(screen.getByRole("button", { name: "Filter by Node" }));
  await user.click(
    within(screen.getByRole("list", { name: "Node" })).getByRole("button", { name: "node-b" }),
  );
  expect(screen.getByRole("button", { name: "Node: node-b" })).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "web" })).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "other" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Clear filter Node" }));
  expect(await screen.findByRole("link", { name: "web" })).toBeInTheDocument();

  // 보기 저장: 지금 거름에 이름을 붙이면 탭이 된다.
  await user.click(within(tabs).getByRole("button", { name: "Running 2" }));
  await user.click(screen.getByRole("button", { name: "Save view" }));
  await user.type(screen.getByRole("textbox", { name: "View name" }), "On");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(within(tabs).getByRole("button", { name: "On 2" })).toBeInTheDocument();
});

it("splits allocated and live used columns and asks only for the running VMs shown (plan 80-6)", async () => {
  const big = vm("big", "running", {
    spec: { ...vm("big", "running").spec, disks: [{ volume: "big-root", bus: "virtio-blk" }] },
  });
  mockLists({ vm: [web, db, big], node: [LIVE_NODE], volume: [volume("big-root", "local")] });
  const asked: string[] = [];
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      const query = new URL(request.url).searchParams;
      asked.push(query.get("vms") ?? `sort=${query.get("sort")}`);
      return HttpResponse.json({
        vms: [usageOf(web, 40), usageOf(big, 90)],
        total: 2,
        unreachable: [],
        unsupported: [],
      });
    }),
  );
  const { container } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "big" });
  // 사용 열은 스위치를 켜야 있다(켜기 전에는 묻지도 않는다)
  expect(screen.queryByRole("columnheader", { name: "Used · live" })).not.toBeInTheDocument();
  expect(asked).toEqual([]);
  await liveUsageOn();
  expect(await screen.findByRole("columnheader", { name: "Used · live" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Allocated · fixed" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Used · live" })).toBeInTheDocument();
  expect(rowOf("big")).toHaveTextContent("16 GiB");
  expect(
    await within(rowOf("big")).findByRole("img", {
      name: "CPU use of big, last 5 minutes, now 90 %",
    }),
  ).toBeInTheDocument();
  // 네트워크 사용 열: 받기↓·보내기↑(홈 VM 위젯과 같은 글). 정적인 네트워크 열은 사용 열을 켜면 접힌다(DOM에는 있다).
  expect(screen.getAllByRole("columnheader", { name: /^Network/ })).toHaveLength(2);
  expect(
    within(rowOf("big")).getByRole("img", {
      name: "Network of big, last 5 minutes, now Received 3 KiB/s · sent 1 KiB/s",
    }),
  ).toBeInTheDocument();
  expect(rowOf("big")).toHaveTextContent("↓ Received 3 KiB/s↑ Sent 1 KiB/s");
  // 꺼진 VM은 묻지 않고 "—"
  expect(within(rowOf("db")).queryByRole("img")).toBeNull();
  expect(asked[0]!.split(",").sort()).toEqual([web.id, big.id].sort());
  await expectNoAxeViolations(container);
});

it("asks for a VM's live use as soon as it starts on the shown page (review C3)", async () => {
  mockLists({ vm: [web, db], node: [LIVE_NODE] });
  const asked: string[] = [];
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      const query = new URL(request.url).searchParams;
      asked.push(query.get("vms") ?? "");
      return HttpResponse.json({ vms: [], total: 0, unreachable: [], unsupported: [] });
    }),
  );
  const { queryClient } = renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "db" });
  await liveUsageOn();
  await waitFor(() => expect(asked).toContain(web.id));
  expect(asked.join(",")).not.toContain(db.id);
  // watch가 db를 켰다고 알린다(쪽의 행은 그대로) → 다음 질의에 db가 든다.
  act(() => putResource(queryClient, "vm", { ...vm("db", "running"), id: db.id, revision: 9 }));
  await waitFor(() => expect(asked.some((q) => q.split(",").includes(db.id))).toBe(true));
});

it("sorts by live use in the server's order when opened from the dashboard (plan 80-6)", async () => {
  const a = vm("a", "running");
  const b = vm("b", "running");
  const c = vm("c", "running");
  mockLists({ vm: [a, b, c], node: [LIVE_NODE] });
  const ranks: string[] = [];
  server.use(
    http.get(apiUrl("/metrics/vms"), ({ request }) => {
      const query = new URL(request.url).searchParams;
      if (query.get("sort")) ranks.push(query.get("sort")!);
      // 순위: c, a (b는 순위 밖)
      return HttpResponse.json({
        vms: query.get("sort") ? [usageOf(c, 80), usageOf(a, 30)] : [],
        total: 2,
        unreachable: [],
        unsupported: [],
      });
    }),
  );
  renderPage(<VmListPage />, { path: "/vms", url: "/vms?sort=-use_cpu" });
  await screen.findByRole("link", { name: "b" });
  await waitFor(() => expect(ranks).toEqual(["cpu"]));
  await waitFor(() =>
    expect(
      screen
        .getAllByRole("link")
        .map((l) => l.textContent)
        .filter((n) => ["a", "b", "c"].includes(n ?? "")),
    ).toEqual(["c", "a", "b"]),
  );
  expect(screen.getByRole("columnheader", { name: /CPU use/ })).toHaveAttribute(
    "aria-sort",
    "descending",
  );
});

it("shows allocation and live charts on phone cards (plan 80-6)", async () => {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(max-width: 767px)",
  })) as typeof window.matchMedia;
  try {
    mockLists({ vm: [web, db], node: [LIVE_NODE] });
    server.use(
      http.get(apiUrl("/metrics/vms"), () =>
        HttpResponse.json({ vms: [usageOf(web, 40)], total: 1, unreachable: [], unsupported: [] }),
      ),
    );
    renderPage(<VmListPage />);
    const list = await screen.findByRole("list", { name: "Virtual machines" });
    await liveUsageOn();
    const card = (await within(list).findByRole("link", { name: "web" })).closest("li")!;
    expect(card).toHaveTextContent("Allocated 2 vCPU · 2 GiB · 0 B");
    expect(
      await within(card).findByRole("img", { name: /^Memory use of web, .* now node 1 GiB$/ }),
    ).toBeInTheDocument();
    expect(within(card).getByRole("img", { name: /^Network of web, / })).toBeInTheDocument();
  } finally {
    window.matchMedia = original;
  }
});

it("shows a filter without choices as a chip that clears it (review C)", async () => {
  mockLists({ vm: [web, db], node: [NODE] });
  const user = userEvent.setup();
  const { router } = renderPage(<VmListPage />, { path: "/vms", url: "/vms?template=1" });
  const clear = await screen.findByRole("button", { name: "Clear filter Templates only" });
  await user.click(clear);
  expect(router.state.location.search).not.toContain("template=1");
});

it("loads the folder wording when it opens the move dialog (not only in the first bundle)", async () => {
  // `test/setup.ts`는 인벤토리 문구를 미리 넣는다 — 이 시험만 그것을 빼 두어 대화상자가 스스로 받는지 본다.
  const saved = Object.fromEntries(
    (["en", "ko"] as const).map((lng) => [
      lng,
      (i18n.store.data[lng]!.translation as Record<string, unknown>).inventory,
    ]),
  );
  for (const lng of ["en", "ko"] as const) {
    delete (i18n.store.data[lng]!.translation as Record<string, unknown>).inventory;
  }
  expect(i18n.exists("inventory.move.description")).toBe(false);
  try {
    const team = folder("team-a");
    mockLists({ vm: [web], node: [NODE], folder: [team] });
    const user = userEvent.setup();
    renderPage(<VmListPage />);
    await user.click(await screen.findByRole("checkbox", { name: "Select web" }));
    await user.click(
      within(screen.getByRole("region", { name: "Bulk actions" })).getByRole("button", {
        name: /Move to folder/,
      }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Move 1 item to a folder" });
    expect(dialog).toHaveTextContent("Moving changes who can use it");
    expect(dialog).not.toHaveTextContent("inventory.move");
  } finally {
    for (const lng of ["en", "ko"] as const) {
      (i18n.store.data[lng]!.translation as Record<string, unknown>).inventory = saved[lng];
    }
  }
});

describe("row actions and columns (plan 85-2)", () => {
  it("gives running rows a Console primary action and none to stopped ones", async () => {
    mockLists({ vm: [web, db], node: [NODE] });
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "web" });
    const link = within(rowOf("web")).getByRole("link", { name: "Console web" });
    expect(link).toHaveAttribute("href", "/vms/web/console");
    // 콘솔은 어디서나 새 탭으로 연다(상세 머리·개요와 같다).
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveTextContent("Console");
    // 멈춘 VM에는 자리만 있다(읽어 주지도, 탭으로 닿지도 않는다).
    expect(within(rowOf("db")).queryByRole("link", { name: "Console db" })).not.toBeInTheDocument();
    // 나머지 동작은 ⋯에 그대로 있다.
    expect(within(rowOf("db")).getByRole("button", { name: "Actions for db" })).toBeInTheDocument();
  });

  it("does not offer the console to users who cannot open it", async () => {
    mockLists({ vm: [web], node: [NODE] });
    renderPage(<VmListPage />, { as: { ...ADMIN, role: "viewer" } });
    await screen.findByRole("link", { name: "web" });
    expect(screen.queryByRole("link", { name: "Console web" })).not.toBeInTheDocument();
  });

  it("asks before stopping or rebooting from the row menu and opens the console in a new tab", async () => {
    mockLists({ vm: [web, db], node: [NODE] });
    const actions: string[] = [];
    server.use(
      http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
        actions.push(String(params.action));
        return HttpResponse.json(task("t1", "vm-stop", web.id), { status: 202 });
      }),
    );
    const opened = vi.spyOn(window, "open").mockReturnValue(null);
    const user = userEvent.setup();
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "web" });
    for (const action of ["Stop", "Reboot"]) {
      await user.click(screen.getByRole("button", { name: "Actions for web" }));
      await user.click(screen.getByRole("menuitem", { name: action }));
      const confirm = await screen.findByRole("alertdialog");
      expect(actions).toEqual([]);
      await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(confirm).not.toBeInTheDocument());
    }
    await user.click(screen.getByRole("button", { name: "Actions for web" }));
    await user.click(screen.getByRole("menuitem", { name: "Stop" }));
    await user.click(
      within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Stop" }),
    );
    await waitFor(() => expect(actions).toEqual(["stop"]));
    await user.click(screen.getByRole("button", { name: "Actions for web" }));
    await user.click(screen.getByRole("menuitem", { name: "Console" }));
    expect(opened).toHaveBeenCalledWith("/vms/web/console", "_blank", "noopener");
    opened.mockRestore();
  });
});

// VM 목록 2차(2026-12-03 사용자): 주소는 늘 열(모르면 까닭), 새 VM부터, 실시간 사용량 스위치, 줄 펼침 없음
describe("VM list v2", () => {
  const nic = (network = "blue") => [{ network, model: "virtio" as const, mac: null }];
  const agent = { freeze_fs: true };
  /** `name` VM: 돎 여부, NIC, 게스트 에이전트 채널, 만든 시각(일) */
  const make = (
    name: string,
    phase: "running" | "stopped",
    { nics = nic(), withAgent = false, day = 1 } = {},
  ) => {
    const base = vm(name, phase);
    const ms = Date.UTC(2026, 10, day, 9, 0, 0);
    const hex = ms.toString(16).padStart(12, "0");
    return {
      ...base,
      id: `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${name.padStart(12, "0").slice(-12)}`,
      spec: { ...base.spec, nics, ...(withAgent && { guest_agent: agent }) },
    };
  };

  it("says why an address is unknown instead of a dash, explains how to get one, and finds VMs by IP", async () => {
    const vms = [
      make("nonic", "running", { nics: [], day: 1 }),
      make("off", "stopped", { day: 2 }),
      make("noagent", "running", { day: 3 }),
      make("silent", "running", { withAgent: true, day: 4 }),
      make("loopback", "running", { withAgent: true, day: 5 }),
      make("addressed", "running", { withAgent: true, day: 6 }),
      ...pad,
    ];
    mockLists({ vm: vms, node: [NODE] });
    const guestAsked: string[] = [];
    server.use(
      http.get(apiUrl("/vms/:key/guest"), ({ params }) => {
        const name = vms.find((v) => v.id === params.key)!.name;
        guestAsked.push(name);
        const iface = (ips: string[]) => ({
          name: "eth0",
          addresses: ips.map((ip) => ({ ip, prefix: 24 })),
        });
        if (name === "silent") return HttpResponse.json({ state: "no_agent" });
        return HttpResponse.json({
          state: "answered",
          info: {
            collected_at: 1,
            os: { name: "Alpine Linux", version: "3.24" },
            interfaces:
              name === "addressed"
                ? [iface(["127.0.0.1"]), iface(["10.1.0.5", "10.1.0.6"])]
                : [iface(["127.0.0.1"])],
          },
        });
      }),
    );
    const user = userEvent.setup();
    const { container } = renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "addressed" });
    const head = screen.getByRole("columnheader", { name: /IP address/ });
    const col = [...head.parentElement!.children].indexOf(head);
    const ip = (name: string) => rowOf(name).children[col] as HTMLElement;
    await waitFor(() => expect(ip("addressed")).toHaveTextContent("10.1.0.5+1"));
    expect(ip("nonic")).toHaveTextContent(/^No NIC$/);
    expect(ip("off")).toHaveTextContent(/^VM off$/);
    expect(ip("noagent")).toHaveTextContent(/^Agent off$/);
    expect(ip("silent")).toHaveTextContent(/^Agent silent$/);
    expect(ip("loopback")).toHaveTextContent(/^No address$/);
    // 게스트 정보는 돌고 에이전트 채널이 있는 VM만 묻는다(노드 캐시 — 게스트에 새로 묻지 않는다)
    expect(guestAsked.sort()).toEqual(["addressed", "loopback", "silent"]);
    // OS 열(에이전트가 답한 VM)
    expect(rowOf("addressed")).toHaveTextContent("Alpine Linux 3.24");
    // 까닭에 포커스하면 주소를 얻는 길을 풀이한다
    await user.hover(within(ip("noagent")).getByText("Agent off"));
    expect(await screen.findByRole("tooltip")).toHaveTextContent(/qemu-guest-agent/);
    // 찾기는 주소도 본다
    await user.type(screen.getByLabelText("Search by name or IP"), "10.1.0.6");
    await waitFor(() => expect(screen.queryByRole("link", { name: "off" })).toBeNull());
    expect(screen.getByRole("link", { name: "addressed" })).toBeInTheDocument();
    await expectNoAxeViolations(container, { disable: ["region"] });
  });

  it("lists the newest VM first, returns to that order when the sort is cleared and remembers a chosen sort", async () => {
    const old = make("old", "stopped", { day: 1 });
    const mid = make("mid", "stopped", { day: 10 });
    const fresh = make("fresh", "stopped", { day: 20 });
    mockLists({ vm: [mid, old, fresh], node: [NODE] });
    const user = userEvent.setup();
    const { unmount } = renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "old" });
    const order = () =>
      screen
        .getAllByRole("link")
        .map((a) => a.textContent)
        .filter((n) => ["old", "mid", "fresh"].includes(n ?? ""));
    expect(order()).toEqual(["fresh", "mid", "old"]);
    const created = screen.getByRole("columnheader", { name: /Created/ });
    expect(created).toHaveAttribute("aria-sort", "descending");
    // 만든 시각은 해까지(이 브라우저의 시간대)
    expect(within(rowOf("old")).getByText(/^2026-11-01 \d{2}:00:00$/)).toBeInTheDocument();
    // 오름 → 지움(기본 차례로)
    await user.click(within(created).getByRole("button"));
    expect(order()).toEqual(["old", "mid", "fresh"]);
    await user.click(within(created).getByRole("button"));
    expect(order()).toEqual(["fresh", "mid", "old"]);
    expect(created).toHaveAttribute("aria-sort", "descending");
    // 사용자가 고른 정렬은 기억한다
    await user.click(
      within(screen.getByRole("columnheader", { name: /Name/ })).getByRole("button"),
    );
    expect(order()).toEqual(["fresh", "mid", "old"]);
    unmount();
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "old" });
    expect(screen.getByRole("columnheader", { name: /Name/ })).toHaveAttribute(
      "aria-sort",
      "ascending",
    );
    expect(order()).toEqual(["fresh", "mid", "old"].sort());
  });

  it("keeps live usage off until the switch is turned on and remembers it per user", async () => {
    mockLists({ vm: [web, db], node: [LIVE_NODE] });
    const asked: string[] = [];
    server.use(
      http.get(apiUrl("/metrics/vms"), ({ request }) => {
        asked.push(new URL(request.url).search);
        return HttpResponse.json({
          vms: [usageOf(web, 40)],
          total: 1,
          unreachable: [],
          unsupported: [],
        });
      }),
    );
    const user = userEvent.setup();
    const { unmount } = renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "web" });
    const sw = screen.getByRole("switch", { name: "Live usage" });
    expect(sw).toHaveAttribute("aria-checked", "false");
    expect(screen.queryByRole("columnheader", { name: /CPU use/ })).toBeNull();
    expect(asked).toEqual([]);
    await user.click(sw);
    expect(await screen.findByRole("columnheader", { name: /CPU use/ })).toBeInTheDocument();
    expect(window.localStorage.getItem(`opl.${ADMIN.user}.vms.liveUsage`)).toBe("1");
    // 사용 열로 정렬한 뒤 끄면 그 정렬도 지운다(만든 시각 차례로)
    await user.click(
      within(screen.getByRole("columnheader", { name: /CPU use/ })).getByRole("button"),
    );
    unmount();
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "web" });
    const again = screen.getByRole("switch", { name: "Live usage" });
    expect(again).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("columnheader", { name: /CPU use/ })).toHaveAttribute(
      "aria-sort",
      "descending",
    );
    await user.click(again);
    expect(screen.queryByRole("columnheader", { name: /CPU use/ })).toBeNull();
    expect(window.localStorage.getItem(`opl.${ADMIN.user}.vms.liveUsage`)).toBe("0");
    expect(screen.getByRole("columnheader", { name: /Created/ })).toHaveAttribute(
      "aria-sort",
      "descending",
    );
    expect(JSON.parse(window.localStorage.getItem(`opl.${ADMIN.user}.cols.vms`)!).sort).toBe("");
  });

  it("has no row expander — folded columns live in the preview drawer and the column menu", async () => {
    const api = make("api", "running", { nics: nic("blue"), day: 3 });
    mockLists({ vm: [api, db], node: [NODE], volume: [] });
    const user = userEvent.setup();
    const { container } = renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "api" });
    expect(screen.queryByRole("button", { name: /^Show details for/ })).toBeNull();
    expect(container.querySelector("[data-detail-row]")).toBeNull();
    // 열 메뉴에서 정적인 열을 고른다(사용 열이 꺼져 있으면 네트워크·디스크·HA·만든 시각도)
    await user.click(screen.getByRole("button", { name: "Columns" }));
    for (const name of ["IP address", "Network", "Disks", "HA", "Created"]) {
      expect(screen.getByRole("checkbox", { name })).toBeChecked();
    }
    await user.keyboard("{Escape}");
    // 미리 보기 서랍에 접힌 열의 값이 다 있다
    await user.click(within(rowOf("api")).getAllByRole("cell")[2]!);
    const drawer = await screen.findByRole("dialog");
    for (const label of ["IP address", "Network", "Disks", "HA", "Created"]) {
      expect(within(drawer).getByText(label)).toBeInTheDocument();
    }
    expect(within(drawer).getByText("blue")).toBeInTheDocument();
    expect(within(drawer).getByText("Agent off")).toBeInTheDocument();
  });

  it("shows when a running VM was started and the remembered OS of a stopped VM", async () => {
    const on = make("on", "running", { day: 2 });
    on.status = { ...on.status, started_at: new Date(2026, 11, 3, 9, 15, 30).getTime() };
    const off = make("off", "stopped", { day: 1 });
    off.status = { ...off.status, guest_os: "Ubuntu 24.04.1 LTS" };
    mockLists({ vm: [on, off], node: [NODE], volume: [] });
    const user = userEvent.setup();
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "on" });
    expect(screen.getByRole("columnheader", { name: /Started/ })).toBeInTheDocument();
    expect(rowOf("on")).toHaveTextContent("2026-12-03 09:15:30");
    expect(rowOf("off")).toHaveTextContent("Ubuntu 24.04.1 LTS");
    await user.click(within(rowOf("on")).getAllByRole("cell")[2]!);
    const drawer = await screen.findByRole("dialog");
    expect(within(drawer).getByText("Started")).toBeInTheDocument();
    expect(drawer).toHaveTextContent("2026-12-03 09:15:30");
    await user.keyboard("{Escape}");
    await user.click(within(rowOf("off")).getAllByRole("cell")[2]!);
    const offDrawer = await screen.findByRole("dialog", { name: "off" });
    expect(within(offDrawer).getByText("Guest OS")).toBeInTheDocument();
    expect(offDrawer).toHaveTextContent("Ubuntu 24.04.1 LTS");
    expect(within(offDrawer).queryByText("Started")).toBeNull();
  });

  it("filters by network with a chip", async () => {
    const a = make("alpha", "stopped", { nics: nic("blue") });
    const b = make("beta", "stopped", { nics: nic("green") });
    mockLists({ vm: [a, b], node: [NODE] });
    const user = userEvent.setup();
    renderPage(<VmListPage />);
    await screen.findByRole("link", { name: "beta" });
    await user.click(screen.getByRole("button", { name: "Filter by Network" }));
    await user.click(
      within(screen.getByRole("list", { name: "Network" })).getByRole("button", { name: "green" }),
    );
    expect(screen.getByRole("button", { name: "Network: green" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "alpha" })).toBeNull();
    expect(screen.getByRole("link", { name: "beta" })).toBeInTheDocument();
  });
});

// 디스크 사용 정확히: 디스크 열은 "2개 · 실제 사용 / 크기"(같은 단위면 한 번), 올리면 실제 사용·할당과 가장 오래된 측정 시각(해까지).
// 한 볼륨이라도 실제 사용을 모르면(옛 서버 — `allocated_bytes` 없음) 크기만.
it("shows the disks' actual use against their size, and only the size when a use is unknown", async () => {
  const disks = (...names: string[]) =>
    names.map((volume) => ({ volume, bus: "virtio-blk" as const }));
  const two = vm("two", "stopped", {
    spec: { ...vm("two", "stopped").spec, disks: disks("a", "b") },
  });
  const odd = vm("odd", "stopped", { spec: { ...vm("odd", "stopped").spec, disks: disks("c") } });
  const at = new Date(2026, 11, 3, 16, 0, 0).getTime();
  mockLists({
    vm: [two, odd],
    node: [NODE],
    volume: [
      volume("a", "local", { allocated_bytes: 1024 ** 3, allocated_at: at }),
      volume("b", "local", { allocated_bytes: 512 * 1024 ** 2, allocated_at: at + 60_000 }),
      volume("c", "local", { allocated_bytes: null }),
    ],
  });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "two" });
  const cell = await within(rowOf("two")).findByText(/1\.5 \/ 32 GiB/);
  expect(cell.closest("[title]")).toHaveAttribute(
    "title",
    "1.5 GiB used of 32 GiB allocated · measured 2026-12-03 16:00:00",
  );
  expect(rowOf("two")).toHaveTextContent("2 disks · 1.5 / 32 GiB");
  expect(rowOf("odd")).toHaveTextContent("1 disk · 16 GiB");
});

it("does not call the size of a shared LVM volume its actual use", async () => {
  const san = vm("san", "stopped", {
    spec: { ...vm("san", "stopped").spec, disks: [{ volume: "s", bus: "virtio-blk" }] },
  });
  mockLists({
    vm: [san],
    node: [NODE],
    "storage-pool": [pool("lab", { backend: { kind: "lvm-shared", vg: "lab" } })],
    volume: [volume("s", "lab", { allocated_bytes: 48 * 1024 ** 3 })],
  });
  renderPage(<VmListPage />);
  await screen.findByRole("link", { name: "san" });
  await waitFor(() => expect(rowOf("san")).toHaveTextContent("1 disk · 16 GiB"));
});
