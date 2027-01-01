import { fireEvent, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { SecurityGroupPage } from "@/security-groups/SecurityGroupPage";
import { NODE, securityGroup, vm } from "@/test/fixtures";
import { simulatedFlow, simulation } from "@/test/flows";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const ssh = securityGroup(
  "ssh",
  [
    { direction: "in", action: "accept", protocol: "tcp", ports: "22", remote: "10.0.0.0/8" },
    { direction: "out", action: "drop" },
  ],
  "SSH",
);

// 되돌리기 알림은 10초 남으므로 앞 시험의 알림이 다음 시험에 보이지 않게 닫는다.
afterEach(() => toast.dismiss());

function open(as = ADMIN) {
  return renderPage(<SecurityGroupPage />, {
    path: "/security-groups/:name",
    url: "/security-groups/ssh",
    as,
  });
}

it("shows the rules in order", async () => {
  mockLists({ "security-group": [ssh] });
  open();
  expect(await screen.findByRole("heading", { name: "ssh" })).toBeInTheDocument();
  expect(screen.getByLabelText("Description")).toHaveValue("SSH");
  expect(screen.getByLabelText("Direction of rule 1")).toHaveValue("in");
  expect(screen.getByLabelText("Protocol of rule 1")).toHaveValue("tcp");
  expect(screen.getByLabelText("Ports of rule 1")).toHaveValue("22");
  expect(screen.getByLabelText("Remote CIDR of rule 1")).toHaveValue("10.0.0.0/8");
  expect(screen.getByLabelText("Direction of rule 2")).toHaveValue("out");
  expect(screen.getByLabelText("Action of rule 2")).toHaveValue("drop");
  // 프로토콜이 없으면 모두이고 포트는 쓸 수 없다.
  expect(screen.getByLabelText("Protocol of rule 2")).toHaveValue("any");
  expect(screen.getByLabelText("Ports of rule 2")).toBeDisabled();
  expect(screen.getByRole("button", { name: "Move rule 1 up" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Move rule 2 down" })).toBeDisabled();
});

it("edits, reorders and saves the rules with the revision it read", async () => {
  mockLists({ "security-group": [ssh] });
  let ifMatch: string | null = null;
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/security-groups/${ssh.id}`), async ({ request }) => {
      ifMatch = request.headers.get("if-match");
      body = await request.json();
      return HttpResponse.json({ ...ssh, revision: 2 });
    }),
  );
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Add a rule" }));
  // 새 규칙은 들어오는 tcp 허용이다.
  expect(screen.getByLabelText("Protocol of rule 3")).toHaveValue("tcp");
  await user.selectOptions(screen.getByLabelText("Protocol of rule 3"), "icmp");
  await user.click(screen.getByRole("button", { name: "Move rule 3 up" }));
  await user.click(screen.getByRole("button", { name: "Move rule 2 up" }));
  // tcp에서 udp로 바꾸면 포트는 그대로다.
  await user.selectOptions(screen.getByLabelText("Protocol of rule 2"), "udp");
  expect(screen.getByLabelText("Ports of rule 2")).toHaveValue("22");
  await user.clear(screen.getByLabelText("Ports of rule 2"));
  await user.type(screen.getByLabelText("Ports of rule 2"), "53");
  await user.click(screen.getByRole("button", { name: "Remove rule 3" }));
  await user.clear(screen.getByLabelText("Description"));
  await user.click(screen.getByRole("button", { name: "Save" }));

  expect(await screen.findByText("Saved security group ssh.")).toBeInTheDocument();
  expect(ifMatch).toBe("1");
  expect(body).toEqual({
    description: "",
    rules: [
      { direction: "in", action: "accept", protocol: "icmp" },
      { direction: "in", action: "accept", protocol: "udp", ports: "53", remote: "10.0.0.0/8" },
    ],
  });
});

it("clears the ports when the protocol cannot have them", async () => {
  mockLists({ "security-group": [ssh] });
  open();
  const user = userEvent.setup();
  await user.selectOptions(await screen.findByLabelText("Protocol of rule 1"), "icmp");
  expect(screen.getByLabelText("Ports of rule 1")).toHaveValue("");
  expect(screen.getByLabelText("Ports of rule 1")).toBeDisabled();
});

it("ties input errors to their rules without calling the API", async () => {
  mockLists({ "security-group": [ssh] });
  let called = false;
  server.use(
    http.patch(apiUrl(`/security-groups/${ssh.id}`), () => {
      called = true;
      return HttpResponse.json(ssh);
    }),
  );
  open();
  const user = userEvent.setup();
  await user.clear(await screen.findByLabelText("Ports of rule 1"));
  await user.type(screen.getByLabelText("Ports of rule 1"), "70000");
  await user.type(screen.getByLabelText("Remote CIDR of rule 2"), "10.0.0/8");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByLabelText("Ports of rule 1")).toHaveAccessibleDescription(
    "Use a port like 22 or a range like 8000-8080 (1–65535).",
  );
  expect(screen.getByLabelText("Remote CIDR of rule 2")).toHaveAccessibleDescription(
    "Use a CIDR like 10.0.0.0/8 or 2001:db8::/32.",
  );
  expect(called).toBe(false);
  // 행을 옮기면 행 번호로 단 오류는 지운다.
  await user.click(screen.getByRole("button", { name: "Move rule 2 up" }));
  expect(screen.getByLabelText("Ports of rule 2")).not.toHaveAttribute("aria-invalid");
});

it("offers to reload when someone else changed the group first", async () => {
  mockLists({ "security-group": [ssh] });
  server.use(
    http.patch(apiUrl(`/security-groups/${ssh.id}`), () =>
      HttpResponse.json(
        { code: "revision_mismatch", message: "expected 1, found 2" },
        { status: 412 },
      ),
    ),
  );
  const { queryClient } = open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Remove rule 2" }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Someone else changed it first.");

  const changed = { ...ssh, revision: 2, spec: { ...ssh.spec, rules: [] } };
  queryClient.setQueryData(["list", "security-group"], { revision: 2, items: [changed] });
  await user.click(screen.getByRole("button", { name: "Reload" }));
  expect(screen.getByText(/^No rules/)).toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("explains a group without rules and adds the first rule from there", async () => {
  mockLists({ "security-group": [securityGroup("empty", [])] });
  renderPage(<SecurityGroupPage />, {
    path: "/security-groups/:name",
    url: "/security-groups/empty",
  });
  expect(await screen.findByText("No rules")).toBeInTheDocument();
  expect(screen.queryByRole("table", { name: "Rules" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Learn more" })).toBeEnabled();
  await userEvent.click(screen.getByRole("button", { name: "Add a rule" }));
  expect(screen.getByLabelText("Direction of rule 1")).toBeInTheDocument();
});

it("shows the rules read-only to operators", async () => {
  mockLists({ "security-group": [ssh] });
  open({ ...ADMIN, role: "operator" });
  expect(await screen.findByLabelText("Ports of rule 1")).toBeDisabled();
  expect(screen.getByLabelText("Direction of rule 1")).toBeDisabled();
  for (const name of ["Save", "Add a rule", "Remove rule 1"]) {
    expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
  }
});

it("says when the group does not exist", async () => {
  mockLists({ "security-group": [] });
  open();
  expect(
    await screen.findByRole("heading", { name: "Security group ssh not found" }),
  ).toBeInTheDocument();
  expect(within(document.body).queryByRole("table")).not.toBeInTheDocument();
});

it("undoes a save by writing the previous description and rules back", async () => {
  mockLists({ "security-group": [ssh] });
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.patch(apiUrl(`/security-groups/${ssh.id}`), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("if-match"), body: await request.json() });
      return HttpResponse.json({ ...ssh, revision: 1 + sent.length });
    }),
  );
  open();
  const user = userEvent.setup();
  await user.clear(await screen.findByLabelText("Description"));
  await user.type(screen.getByLabelText("Description"), "Shell");
  await user.click(screen.getByRole("button", { name: "Remove rule 2" }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved security group ssh.")).toBeInTheDocument();
  // sonner 단추는 pointer capture를 쓰므로(jsdom에 없음) 클릭만 보낸다.
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  expect(await screen.findByText("Undone.")).toBeInTheDocument();
  expect(sent[1]).toEqual({
    ifMatch: "2",
    body: { description: "SSH", rules: ssh.spec.rules },
  });
  expect(screen.getByLabelText("Description")).toHaveValue("SSH");
  expect(screen.getByLabelText("Direction of rule 2")).toHaveValue("out");
});

it("shows the rule and VM counts under the header", async () => {
  mockLists({ "security-group": [ssh] });
  open();
  const rules = await screen.findByText("Rules", { selector: "dt" });
  expect(rules.nextSibling).toHaveTextContent("2");
});

// 계획 89-1: 원격 그룹·기록만은 모든 노드가 알릴 때만 고른다.
const NEW_NODE = { ...NODE, status: { ...NODE.status, features: ["sg-remote-group", "sg-audit"] } };
const OLD_NODE = { ...NODE, status: { ...NODE.status, features: [] } };

it("picks a remote group and the audit mode on a cluster that knows them", async () => {
  const app = securityGroup("app", []);
  mockLists({ "security-group": [ssh, app], node: [NEW_NODE] });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/security-groups/${ssh.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({ ...ssh, revision: 2 });
    }),
  );
  open();
  const user = userEvent.setup();
  await user.selectOptions(await screen.findByLabelText("Peer kind of rule 1"), "group");
  // 고르지 않으면 보내지 않는다.
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByLabelText("Remote group of rule 1")).toHaveAccessibleDescription(
    "Pick a remote group.",
  );
  await user.selectOptions(screen.getByLabelText("Remote group of rule 1"), "app");
  await user.selectOptions(screen.getByLabelText("Mode"), "audit");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved security group ssh.")).toBeInTheDocument();
  expect(body).toEqual({
    description: "SSH",
    mode: "audit",
    rules: [
      { direction: "in", action: "accept", protocol: "tcp", ports: "22", remote_group: "app" },
      { direction: "out", action: "drop" },
    ],
  });
});

it("hides the new choices on an older cluster and shows the audit chip", async () => {
  const audit = securityGroup("ssh", [{ direction: "in", action: "accept", remote_group: "ssh" }]);
  audit.spec.mode = "audit";
  audit.status = { ...audit.status, unresolved_members: 2 };
  mockLists({ "security-group": [ssh], node: [OLD_NODE] });
  const { unmount } = open();
  expect(await screen.findByLabelText("Remote CIDR of rule 1")).toBeInTheDocument();
  expect(screen.queryByLabelText("Peer kind of rule 1")).not.toBeInTheDocument();
  expect(screen.queryByLabelText("Mode")).not.toBeInTheDocument();
  expect(screen.queryByText("Audit only")).not.toBeInTheDocument();
  unmount();

  // 이미 쓰는 그룹은 옛 판에서도 보이고 그대로 보낸다(모드는 바꾸지 않으면 보내지 않음).
  mockLists({ "security-group": [audit], node: [OLD_NODE] });
  let body: unknown;
  server.use(
    http.patch(apiUrl(`/security-groups/${audit.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json({ ...audit, revision: 2 });
    }),
  );
  open();
  expect(await screen.findByText("Audit only")).toBeInTheDocument();
  expect(screen.getByLabelText("Remote group of rule 1")).toHaveValue("ssh");
  expect(screen.getByLabelText("Mode")).toHaveValue("audit");
  expect(screen.getByText(/2 interfaces have no address \(simple network\)/)).toBeInTheDocument();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved security group ssh.")).toBeInTheDocument();
  expect(body).toEqual({
    description: "",
    rules: [{ direction: "in", action: "accept", remote_group: "ssh" }],
  });
});

// 계획 89-8: 규칙 맞은 수(관측된 NIC만)와 저장 전 돌려 보기(89-7 끝점 — 흉내 어댑터)
const FLOW_SG_NODE = {
  ...NODE,
  status: { ...NODE.status, features: ["sg-remote-group", "sg-audit", "flow-observe"] },
};

function hits(counted: number) {
  return {
    rules: [
      { rule: 1, allowed: 120, denied: 0, would_deny: 0, last_ms: Date.now() - 60_000 },
      { rule: 2, allowed: 0, denied: 4, would_deny: 0 },
    ],
    default_in: { rule: 0, allowed: 0, denied: 7, would_deny: 0 },
    counted_nics: counted,
    total_nics: 2,
    incomplete_nodes: [],
    mode: "enforce",
  };
}

it("shows rule hits from watched NICs and blanks edited rows", async () => {
  mockLists({ "security-group": [ssh], node: [FLOW_SG_NODE] });
  let asked: URL | undefined;
  server.use(
    http.get(apiUrl(`/security-groups/${ssh.id}/hits`), ({ request }) => {
      asked = new URL(request.url);
      return HttpResponse.json(hits(1));
    }),
  );
  open();
  expect(
    await screen.findByText(
      "Hits: past 7 days, counted on 1/2 watched NICs · default inbound drop 7",
    ),
  ).toBeInTheDocument();
  expect(Number(asked!.searchParams.get("to")) - Number(asked!.searchParams.get("from"))).toBe(
    7 * 86_400_000 - 1,
  );
  const table = screen.getByRole("table");
  expect(within(table).getByRole("columnheader", { name: "Hits" })).toBeInTheDocument();
  const rows = within(table).getAllByRole("row");
  expect(rows[1]).toHaveTextContent("120");
  expect(rows[2]).toHaveTextContent("4");
  // 고친 줄은 저장한 규칙의 맞은 수가 아니다
  const user = userEvent.setup();
  await user.clear(screen.getByLabelText("Ports of rule 1"));
  await user.type(screen.getByLabelText("Ports of rule 1"), "2222");
  expect(within(table).getAllByRole("row")[1]).not.toHaveTextContent("120");
});

it("says when no NIC with the group is watched", async () => {
  mockLists({ "security-group": [ssh], node: [FLOW_SG_NODE] });
  server.use(http.get(apiUrl(`/security-groups/${ssh.id}/hits`), () => HttpResponse.json(hits(0))));
  open();
  expect(
    await screen.findByText(/none of the 2 NICs with this group are watched/),
  ).toBeInTheDocument();
  expect(screen.queryByRole("columnheader", { name: "Hits" })).not.toBeInTheDocument();
});

it("simulates the edited rules before saving", async () => {
  mockLists({ "security-group": [ssh], node: [FLOW_SG_NODE] });
  let body: unknown;
  server.use(
    http.get(apiUrl(`/security-groups/${ssh.id}/hits`), () => HttpResponse.json(hits(1))),
    http.post(apiUrl("/security-groups/-simulate"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        simulation([{ group: "ssh", would_block: [simulatedFlow({ count: 9 })] }], {
          unobserved_nics: 2,
          partly_observed_nics: 1,
          incomplete_nodes: ["node2"],
        }),
      );
    }),
  );
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Simulate before saving" }));
  const line = await screen.findByText(
    /With this change 9 connections from the past 7 days would be blocked/,
  );
  expect(line).toHaveTextContent("2 unobserved NICs are unknown.");
  expect(line).toHaveTextContent("1 NIC was observed for only part of this period.");
  expect(line).toHaveTextContent("Some nodes did not answer");
  expect(body).toMatchObject({ groups: [{ name: "ssh", spec: { mode: "enforce" } }] });
  expect(body).toHaveProperty("window");
});

it("hides hits and simulate on a cluster that does not observe flows", async () => {
  mockLists({ "security-group": [ssh], node: [NEW_NODE] });
  open();
  await screen.findByLabelText("Ports of rule 1");
  expect(screen.queryByRole("button", { name: "Simulate before saving" })).not.toBeInTheDocument();
  expect(screen.queryByRole("columnheader", { name: "Hits" })).not.toBeInTheDocument();
});

it("checks a connection with the unsaved edits and says which rule decides", async () => {
  const nic = (ip: string, groups: string[]) => ({
    network: "lan",
    model: "virtio" as const,
    ips: [ip],
    security_groups: groups,
  });
  const web = vm("web", "running", {});
  web.spec.nics = [nic("10.0.0.5", ["ssh"])];
  const admin = vm("admin", "running", {});
  admin.spec.nics = [nic("10.0.0.9", [])];
  mockLists({ "security-group": [ssh], vm: [web, admin] });
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl("/security-groups/-check"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({
        result: "allow",
        from_ip: "10.0.0.9",
        to_ip: "10.0.0.5",
        out: { verdict: "allow", default: true, groups: [] },
        in: { verdict: "allow", group: "ssh", rule: 1, default: false, groups: ["ssh"] },
      });
    }),
  );
  open();
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Connection check" });
  // 처음 값: 받는 쪽은 이 그룹을 건 VM, 보낸 쪽은 다른 VM, 포트는 첫 들어오기 허용 규칙
  expect(within(card).getByLabelText("To")).toHaveValue("vm:web:0");
  expect(within(card).getByLabelText("From")).toHaveValue("vm:admin:0");
  expect(within(card).getByLabelText("Port")).toHaveValue("22");
  // 저장하지 않은 고침이 없으면 얹기 칸도 없다
  expect(within(card).queryByLabelText("Include unsaved edits")).toBeNull();
  await user.click(within(card).getByRole("button", { name: "Check" }));
  expect(await within(card).findByText("Allowed — admin → web 22/tcp")).toBeInTheDocument();
  expect(within(card).getByText(/Rule 1 of group ssh accepts it\./)).toBeInTheDocument();
  expect(bodies[0]).toEqual({
    from: { vm: "admin", nic: 0 },
    to: { vm: "web", nic: 0 },
    protocol: "tcp",
    port: 22,
  });
  // 규칙을 고치면 얹어 묻는다(기본 켬)
  await user.clear(screen.getByLabelText("Ports of rule 1"));
  await user.type(screen.getByLabelText("Ports of rule 1"), "2222");
  expect(within(card).getByLabelText("Include unsaved edits")).toBeChecked();
  await user.click(within(card).getByRole("button", { name: "Check" }));
  await vi.waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1]).toMatchObject({
    change: {
      groups: [
        {
          name: "ssh",
          spec: {
            rules: [{ ports: "2222" }, { direction: "out", action: "drop" }],
            mode: "enforce",
          },
        },
      ],
    },
  });
});

it("keeps rule numbers across pages and opens the page of a new or wrong rule", async () => {
  const rules = Array.from({ length: 12 }, (_, i) => ({
    direction: "in" as const,
    action: "accept" as const,
    protocol: "tcp" as const,
    ports: String(1000 + i),
  }));
  const long = securityGroup("ssh", rules, "SSH");
  mockLists({ "security-group": [long] });
  let called = false;
  server.use(
    http.patch(apiUrl(`/security-groups/${long.id}`), () => {
      called = true;
      return HttpResponse.json(long);
    }),
  );
  open();
  const user = userEvent.setup();
  expect(await screen.findByLabelText("Ports of rule 10")).toHaveValue("1009");
  expect(screen.queryByLabelText("Ports of rule 11")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add a rule" }));
  expect(screen.getByLabelText("Ports of rule 11")).toHaveValue("1010");
  expect(screen.getByLabelText("Ports of rule 13")).toBeInTheDocument();
  await user.clear(screen.getByLabelText("Ports of rule 11"));
  await user.type(screen.getByLabelText("Ports of rule 11"), "70000");
  await user.click(screen.getByRole("button", { name: "Previous" }));
  expect(screen.queryByLabelText("Ports of rule 11")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByLabelText("Ports of rule 11")).toHaveAttribute("aria-invalid", "true");
  expect(called).toBe(false);
  await user.click(screen.getByRole("button", { name: "Move rule 11 up" }));
  expect(screen.getByLabelText("Ports of rule 10")).toHaveValue("70000");
});
