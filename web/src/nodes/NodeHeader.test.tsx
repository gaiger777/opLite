import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { assistantState } from "@/layout/assistantEntry";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { expectNoAxeViolations } from "@/test/axe";
import { history, NODE, NODE_FIELDS, vm } from "@/test/fixtures";
import { limits } from "@/test/overcommit";
import { CAP_B, CAPACITY } from "@/test/physical";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const DOWN = {
  ...NODE,
  id: "n2",
  name: "node-b",
  revision: 7,
  labels: { zone: "rack-a" },
  status: { ...NODE.status, online: false },
};

const at = { path: "/nodes/:name", url: "/nodes/node-b" };

beforeEach(() =>
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
  ),
);

const onB = vm("web", "stopped", { spec: { ...vm("web", "stopped").spec, node: "n2" } });

it("shows the node header with state, a facts line and main actions", async () => {
  mockLists({ node: [DOWN], vm: [onB] });
  const { container } = renderPage(<NodeDetailPage />, at);
  expect(await screen.findByRole("heading", { level: 1, name: "node-b" })).toBeInTheDocument();
  const title = screen.getByRole("heading", { level: 1 }).parentElement!;
  const chip = within(title).getByText("Offline").closest("[data-slot=status-chip]");
  await waitFor(() => expect(chip).toHaveAccessibleDescription(/power|network/i));
  // 요약 카드 대신 사실 한 줄(계획 85-4): 주소 · CPU · 메모리 · VM 수
  const facts = screen.getByText("API address").closest("dl")!;
  expect(facts).toHaveAttribute("data-slot", "facts-line");
  expect(within(facts).getByText("10.0.0.1")).toBeInTheDocument();
  expect(within(facts).getByText("8 CPUs")).toBeInTheDocument();
  expect(within(facts).getByText("16 GiB")).toBeInTheDocument();
  await waitFor(() => expect(within(facts).getByText("1 VM")).toBeInTheDocument());
  expect(screen.getByRole("button", { name: "Enter maintenance" })).toBeInTheDocument();
  // 꺼진 노드는 비우지 못한다(이유와 함께 막힘).
  expect(screen.getByRole("button", { name: "Drain node…" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(screen.getByText("The node is offline.")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("shows maintenance before the server answers and rolls back on failure", async () => {
  mockLists({ node: [DOWN], vm: [] });
  let answer: () => void = () => {};
  server.use(
    http.put(apiUrl("/nodes/n2"), async () => {
      await new Promise<void>((resolve) => (answer = resolve));
      return HttpResponse.json({ code: "revision_mismatch", message: "changed" }, { status: 409 });
    }),
  );
  renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Enter maintenance" }));
  // 켜기는 먼저 묻는다(계획 85-4)
  const confirm = await screen.findByRole("alertdialog", { name: "Put node-b into maintenance?" });
  await userEvent.click(within(confirm).getByRole("button", { name: "Enter maintenance" }));
  // 낙관적: 응답 전에 칩과 단추가 바뀐다.
  // (확인 대화상자가 응답을 기다리는 동안 뒤 화면은 가려져 있다 — hidden)
  expect(await screen.findByText("Maintenance")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "End maintenance", hidden: true })).toBeInTheDocument();
  answer();
  expect(
    await screen.findByText("node-b: Someone else changed it first. Reload and try again."),
  ).toBeInTheDocument();
  expect(screen.queryByText("Maintenance")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Enter maintenance" })).toBeInTheDocument();
});

it("edits labels from the header menu and undoes the change", async () => {
  mockLists({ node: [DOWN], vm: [] });
  const sent: { ifMatch: string | null; labels: unknown }[] = [];
  server.use(
    http.put(apiUrl("/nodes/n2"), async ({ request }) => {
      const body = (await request.json()) as { labels: Record<string, string> };
      sent.push({ ifMatch: request.headers.get("If-Match"), labels: body.labels });
      return HttpResponse.json({ ...DOWN, revision: 7 + sent.length, labels: body.labels });
    }),
  );
  renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit labels" }));
  const dialog = await screen.findByRole("dialog", { name: "Labels of node-b" });
  const input = within(dialog).getByLabelText("Labels");
  await userEvent.clear(input);
  await userEvent.type(input, "zone=rack-b");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Labels of node-b saved.")).toBeInTheDocument();
  // sonner 단추는 pointer capture를 쓰므로(jsdom에 없음) 클릭만 보낸다.
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  expect(await screen.findByText("Undone.")).toBeInTheDocument();
  expect(sent).toEqual([
    { ifMatch: "7", labels: { zone: "rack-b" } },
    { ifMatch: "8", labels: { zone: "rack-a" } },
  ]);
});

it("removes the node from the header after typing its name, listing its VMs", async () => {
  mockLists({ node: [NODE, DOWN], vm: [onB] });
  let removed = false;
  server.use(
    http.delete(apiUrl("/nodes/n2"), () => {
      removed = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const { router } = renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  // 머리에 단추로 있는 유지보수·비우기는 메뉴에 없다.
  expect(screen.queryByRole("menuitem", { name: "Enter maintenance" })).not.toBeInTheDocument();
  await userEvent.click(await screen.findByRole("menuitem", { name: "Remove from cluster" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByRole("list", { name: "What this affects" })).toHaveTextContent(
    "VMs assigned to it: 1",
  );
  // 기본 포커스는 취소다.
  expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
  const confirm = within(dialog).getByRole("button", { name: "Remove from cluster" });
  expect(confirm).toBeDisabled();
  await userEvent.type(within(dialog).getByLabelText("Type node-b to confirm"), "node-b");
  await userEvent.click(confirm);
  await waitFor(() => expect(router.state.location.pathname).toBe("/nodes"));
  expect(removed).toBe(true);
});

it("offers only the read-only dialogs to viewers", async () => {
  mockLists({ node: [{ ...DOWN, status: { ...DOWN.status, online: true } }], vm: [] });
  renderPage(<NodeDetailPage />, {
    ...at,
    as: { user: "00000000-0000-0000-0000-000000000009", name: "v", role: "viewer" },
  });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  expect(await screen.findByRole("menuitem", { name: /interfaces/i })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Edit labels" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Enter maintenance" })).not.toBeInTheDocument();
});

// AI 도우미(계획 84): ⋯ 메뉴의 "AI에게 묻기"가 이 노드를 맥락으로 도우미를 연다. `assistant.use`가 없으면 없다.
it("asks the AI assistant about the node from the header menu", async () => {
  mockLists({ node: [DOWN], vm: [] });
  const page = renderPage(<NodeDetailPage />, at);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Ask AI" }));
  expect(assistantState()).toEqual({
    open: true,
    ask: { context: { kind: "node", name: "node-b" } },
  });
  page.unmount();
  mockLists({ node: [DOWN], vm: [] });
  renderPage(<NodeDetailPage />, {
    ...at,
    as: { user: "00000000-0000-0000-0000-000000000009", name: "v", role: "viewer" },
  });
  await userEvent.click(await screen.findByRole("button", { name: "Actions for node-b" }));
  await screen.findByRole("menuitem", { name: /interfaces/i });
  expect(screen.queryByRole("menuitem", { name: "Ask AI" })).not.toBeInTheDocument();
});

// 계획 86-5: 오버커밋 한도가 있으면 할당은 할당 가능(물리 × 배율)에 대어 "CPU 할당 70 / 64 vCPU 초과 · 물리 8 · 이 노드 8배" —
// 계획 85-4부터 머리 요약 카드가 아니라 개요 탭의 할당 막대
it("shows the allocation against this node's limit on the overview", async () => {
  mockLists({ node: [{ ...DOWN, status: { ...DOWN.status, online: true } }], vm: [] });
  server.use(
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({
        ...CAPACITY,
        nodes: [
          {
            ...CAP_B,
            limits: limits({
              source: "node",
              cpu_pct: 800,
              vcpus_allocatable: 64,
              vcpus_committed: 70,
              over_cpu: true,
            }),
          },
        ],
      }),
    ),
  );
  const { container } = renderPage(<NodeDetailPage />, at);
  const alloc = await screen.findByRole("region", { name: "Allocation & disks" });
  const cpu = (await within(alloc).findByText("CPU allocated")).parentElement!;
  expect(within(cpu).getByRole("meter", { name: /CPU allocated/ })).toHaveTextContent(
    "70 / 64 vCPU",
  );
  expect(cpu).toHaveTextContent("Over");
  expect(cpu).toHaveTextContent("8 physical · this node ×8");
  const memory = within(alloc).getByText("Memory allocated").parentElement!;
  expect(memory).toHaveTextContent("4 GiB / 16 GiB");
  expect(memory).toHaveTextContent("16 GiB physical · this node ×1");
  // 머리의 사실 줄에는 할당이 없다
  expect(screen.getByText("API address").closest("dl")).not.toHaveTextContent("allocated");
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("measures allocation against the physical size without limits", async () => {
  mockLists({ node: [{ ...DOWN, status: { ...DOWN.status, online: true } }], vm: [] });
  const defined = { ...CAP_B, cpu: { ...CAP_B.cpu, vcpus_defined: 6 } };
  server.use(
    http.get(apiUrl("/capacity"), () => HttpResponse.json({ ...CAPACITY, nodes: [defined] })),
  );
  renderPage(<NodeDetailPage />, at);
  const alloc = await screen.findByRole("region", { name: "Allocation & disks" });
  const cpu = (await within(alloc).findByText("CPU allocated")).parentElement!;
  // 만든 VM의 vCPU ÷ 물리 스레드
  expect(within(cpu).getByRole("meter", { name: /CPU allocated/ })).toHaveTextContent("6 / 8 vCPU");
  expect(cpu).not.toHaveTextContent("physical");
  expect(cpu).not.toHaveTextContent("Over");
});

// 계획 104: 머리의 잠금 칩 — 잠김·풀림(비상)·오류, 잠금이 꺼졌으면 없음
it("shows the lockdown state of the node in the header", async () => {
  const locked = {
    ...DOWN,
    status: {
      ...DOWN.status,
      lockdown: { mode: "normal", ssh: "off", cockpit: "off", console: "on" } as const,
    },
  };
  mockLists({ node: [locked], vm: [] });
  const { unmount } = renderPage(<NodeDetailPage />, at);
  const title = (await screen.findByRole("heading", { level: 1, name: "node-b" })).parentElement!;
  expect(within(title).getByText("Locked down")).toHaveAttribute("data-slot", "status-chip");
  unmount();
  const released = {
    ...locked,
    status: { ...locked.status, lockdown: { ...locked.status.lockdown, overridden: true } },
  };
  mockLists({ node: [released], vm: [] });
  renderPage(<NodeDetailPage />, at);
  expect(await screen.findByText("Released (emergency)")).toBeInTheDocument();
  expect(screen.queryByText("Locked down")).not.toBeInTheDocument();
});
