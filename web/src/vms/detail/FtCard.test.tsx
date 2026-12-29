// 계획 177: VM 상세 개요의 "무중단 이중화" 카드 — 상태 다섯과 까닭마다의 글, 켤 수 없는 클러스터의 까닭, 권한이 없으면 단추 없음. 켜기 창의 알림과
// 서버가 거절한 까닭, 메뉴의 항목.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Node, Vm } from "@/api/types";
import { resetTasks } from "@/tasks/tasks";
import { NODE, task, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { FtCard } from "@/vms/detail/FtCard";
import { FtDialog } from "@/vms/ft/FtDialog";
import { ftBlock, ftItem, type FtStatus, VM_FT } from "@/vms/ft/model";
import { VmMenu } from "@/vms/VmMenu";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

function node(id: string, name: string, ft: Node["status"]["ft"] = { ready: true }): Node {
  return { ...NODE, id, name, status: { ...NODE.status, features: [VM_FT], ft } };
}
const NODES = [node("n1", "svc01"), node("n2", "svc02")];

function ftVm(state?: FtStatus["state"], extra: Partial<FtStatus> = {}): Vm {
  const v = vm("web", "running");
  return {
    ...v,
    spec: { ...v.spec, node: "n1", ft: {} },
    status: {
      ...v.status,
      ...(state && { ft: { epoch: 3, primary: "n1", secondary: "n2", state, ...extra } }),
    },
  };
}

const solo = (reason: Extract<FtStatus["state"], { kind: "solo" }>["reason"]) =>
  ({ kind: "solo", node: "n1", reason }) as const;

it.each<[string, FtStatus["state"] | undefined, string, string | null]>([
  ["not started", undefined, "Not started", "Not started yet."],
  ["protected", { kind: "protected" }, "Protected", null],
  ["seeding", { kind: "seeding" }, "Making the second copy", null],
  ["paused by a user", { kind: "paused" }, "Paused", "Paused by a user."],
  ["paused by a backup", { kind: "paused", task: "t9" }, "Paused", "Paused during a backup."],
  [
    "waiting",
    { kind: "unprotected", reason: { code: "waiting" } },
    "Not protected",
    "stop and start",
  ],
  ["peer lost", solo({ code: "peer-lost" }), "On one node only", "stopped answering"],
  ["link lost", solo({ code: "link-lost" }), "On one node only", "lost each other"],
  ["stopped", solo({ code: "stopped" }), "On one node only", "being stopped"],
  ["restarted", solo({ code: "restarted" }), "On one node only", "started again on this node"],
  ["no room", solo({ code: "no-room" }), "On one node only", "running out of room"],
  ["stalled", solo({ code: "guest-stalled" }), "On one node only", "stopped making progress"],
  ["drained", solo({ code: "drained" }), "On one node only", "being drained"],
  [
    "failed",
    { kind: "unprotected", reason: { code: "failed", message: "no node fits" } },
    "Not protected",
    "Could not start: no node fits",
  ],
])("says what the state is and why: %s", async (_, state, label, why) => {
  mockLists({ node: NODES });
  renderPage(<FtCard vm={ftVm(state)} />);
  const card = await screen.findByRole("region", { name: "Fault tolerance" });
  expect(within(card).getByText(label)).toBeInTheDocument();
  expect(within(card).getByText("Not verified")).toBeInTheDocument();
  if (why) {
    expect(card).toHaveTextContent(why);
  } else {
    expect(within(card).queryByText("Reason")).toBeNull();
  }
});

it("shows both nodes, the last failover and that writes are being merged", async () => {
  mockLists({ node: NODES });
  renderPage(
    <FtCard
      vm={ftVm(solo({ code: "peer-lost" }), {
        overlay: { node: "n1", disks: ["d"] },
        last_failover: { at: 1_800_000_000_000, from: "n2", to: "n1", took_ms: 840 },
      })}
    />,
  );
  expect(await screen.findByText("svc02 → svc01 · 0.8 s")).toBeInTheDocument();
  expect(screen.getByText(/Merging the writes/)).toBeInTheDocument();
  expect(screen.getByText(/protected again on its own/)).toBeInTheDocument();
});

it("pauses, resumes and hands over", async () => {
  const user = userEvent.setup();
  mockLists({ node: NODES });
  const asked: string[] = [];
  server.use(
    http.post(apiUrl("/vms/:key/ft/:what"), ({ params }) => {
      asked.push(String(params.what));
      return params.what === "test-failover"
        ? HttpResponse.json(task("t1", "vm-ft-test-failover", ftVm().id), { status: 202 })
        : HttpResponse.json(ftVm());
    }),
  );
  const { unmount } = renderPage(<FtCard vm={ftVm({ kind: "protected" })} />);
  await user.click(await screen.findByRole("button", { name: "Pause" }));
  await waitFor(() => expect(asked).toEqual(["pause"]));
  await user.click(screen.getByRole("button", { name: "Test failover" }));
  const dialog = await screen.findByRole("alertdialog", {
    name: "Hand web over to the second node?",
  });
  await user.click(within(dialog).getByRole("button", { name: "Test failover" }));
  await waitFor(() => expect(asked).toEqual(["pause", "test-failover"]));
  unmount();
  renderPage(<FtCard vm={ftVm({ kind: "paused" })} />);
  await user.click(await screen.findByRole("button", { name: "Resume" }));
  await waitFor(() => expect(asked).toEqual(["pause", "test-failover", "resume"]));
  expect(screen.queryByRole("button", { name: "Test failover" })).toBeNull();
});

it("goes on with the second node only when the node that ran the VM is gone", async () => {
  const user = userEvent.setup();
  const on = node("n1", "svc01");
  const off = { ...on, status: { ...on.status, online: false } };
  mockLists({ node: [off, node("n2", "svc02")] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/vms/:key/ft/take-over"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(ftVm(solo({ code: "restarted" })));
    }),
  );
  const { unmount } = renderPage(<FtCard vm={ftVm({ kind: "protected" })} />);
  await user.click(await screen.findByRole("button", { name: "Go on with the second node" }));
  expect(screen.getByText(/If both copies stopped/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Pause", hidden: true })).toBeNull();
  expect(screen.queryByRole("button", { name: "Test failover", hidden: true })).toBeNull();
  const dialog = await screen.findByRole("alertdialog", {
    name: "Go on with web on the second node?",
  });
  const go = within(dialog).getByRole("button", { name: "Go on with the second node" });
  expect(go).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox"), "web");
  await user.click(go);
  await waitFor(() => expect(body).toEqual({ confirm: "web" }));
  unmount();
  // 보호되지 않던 때의 사본으로는 이어 가지 않는다.
  renderPage(
    <FtCard
      vm={ftVm(solo({ code: "peer-lost" }), {
        last_failover: { at: 1_800_000_000_000, from: "n2", to: "n1", took_ms: 0, planned: true },
      })}
    />,
  );
  expect(await screen.findByText("svc02 → svc01 · maintenance")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Go on with the second node" })).toBeNull();
});

it("has no buttons without the rights to the VM", async () => {
  mockLists({ node: NODES });
  renderPage(<FtCard vm={ftVm({ kind: "protected" })} />, {
    as: { ...ADMIN, name: "eve", role: "viewer" },
  });
  expect(await screen.findByText("Protected")).toBeInTheDocument();
  expect(screen.queryByRole("button")).toBeNull();
});

it("says why the cluster cannot do it instead of hiding the card", async () => {
  mockLists({
    node: [node("n1", "svc01"), node("n2", "svc02", { ready: false, reason: "no KVM" })],
  });
  const { unmount } = renderPage(<FtCard vm={vm("web", "running")} />);
  expect(await screen.findByText("svc02: no KVM")).toBeInTheDocument();
  unmount();
  mockLists({ node: [node("n1", "svc01"), { ...NODE, name: "old" }] });
  renderPage(<FtCard vm={vm("web", "running")} />);
  expect(await screen.findByText(/Older nodes: old/)).toBeInTheDocument();
});

it("tells what turning it on costs and shows what the server refuses", async () => {
  const user = userEvent.setup();
  mockLists({ node: NODES });
  let body: unknown;
  let ok = false;
  server.use(
    http.put(apiUrl("/vms/:key/ft"), async ({ request }) => {
      body = await request.json();
      return ok
        ? HttpResponse.json(ftVm())
        : HttpResponse.json(
            {
              code: "ft_conflict",
              message: "x",
              details: { conflicts: ["snapshots", "new-thing"] },
            },
            { status: 409 },
          );
    }),
  );
  const onClose = vi.fn();
  const web = vm("web", "running");
  renderPage(
    <FtDialog
      vm={{ ...web, spec: { ...web.spec, node: "n1", memory_mib: 1024 } }}
      mode="ft-enable"
      onClose={onClose}
    />,
  );
  const dialog = await screen.findByRole("alertdialog", {
    name: "Turn on fault tolerance for web?",
  });
  for (const note of [/Stop and start/, /2 GiB/, /dedicated network/, /IPv6/, /about a minute/]) {
    expect(within(dialog).getByText(note)).toBeInTheDocument();
  }
  const select = await within(dialog).findByLabelText("Second node");
  expect(within(select).queryByText("svc01")).toBeNull();
  await user.selectOptions(select, "svc02");
  await user.click(within(dialog).getByRole("button", { name: "Turn on" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("snapshots, new-thing");
  expect(body).toEqual({ secondary_node: "n2" });
  ok = true;
  await user.click(within(dialog).getByRole("button", { name: "Turn on" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
});

it("offers it in the VM's menu and blocks what does not work together", async () => {
  const user = userEvent.setup();
  const on = ftVm({ kind: "protected" });
  mockLists({ vm: [on], node: NODES });
  renderPage(<VmMenu vm={on} />);
  await user.click(await screen.findByRole("button", { name: /web/ }));
  expect(await screen.findByRole("menuitem", { name: "Turn off fault tolerance" })).toBeVisible();
  for (const name of [/^Clone/, /^Migrate/, /snapshot/i]) {
    expect(screen.getByRole("menuitem", { name })).toHaveAccessibleDescription(
      "Turn off fault tolerance first.",
    );
  }
});

it("offers it only where it can be turned on", () => {
  const web = vm("web", "stopped");
  expect(ftItem(web, NODES)).toBe("ft-enable");
  expect(ftItem(web, undefined)).toBe("ft-enable");
  expect(ftItem(web, [NODES[0]!])).toBeNull();
  expect(ftItem({ ...web, spec: { ...web.spec, template: true } }, NODES)).toBeNull();
  expect(ftItem(ftVm(), [NODE])).toBe("ft-disable");
  expect(ftBlock(NODES)).toBeNull();
});
