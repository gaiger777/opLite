// 승인형 AI 운영(계획 204): 서버의 미리 보기로 승인하고, 본 것과 다르면 다시 보게 한다. 정책은 무엇이 나가는지 알리고 켠다.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import i18n from "@/i18n";
import {
  checkForm,
  formOf,
  newForm,
  type Policy,
  reasonText,
  type Remediation,
  specOf,
  track,
} from "@/remediations/remediations";
import { RemediationsPage } from "@/remediations/RemediationsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const ID = "019a0f3c-0000-7000-8204-000000000001";
const ACCOUNT = "019a0f3c-0000-7000-8204-0000000000aa";
const NOW = Math.floor(Date.now() / 1000);

const POLICY: Policy = {
  id: "019a0f3c-0000-7000-8204-000000000009",
  name: "all-alerts",
  revision: 3,
  labels: {},
  spec: {
    enabled: false,
    rules: [],
    min_severity: "warning",
    account: ACCOUNT,
    actions: ["vm-start", "history-restore"],
    approvals: 1,
    verify_minutes: 10,
    max_per_hour: 4,
    language: "ko",
  },
  status: {},
};

function remediation(
  status: Partial<Remediation["status"]> = {},
  spec: Partial<Remediation["spec"]> = {},
): Remediation {
  return {
    id: ID,
    name: "fix-1798700000-1",
    revision: 5,
    labels: {},
    spec: {
      policy: POLICY.id,
      policy_name: "all-alerts",
      account: ACCOUNT,
      node: ACCOUNT,
      alert: {
        rule: ID,
        rule_name: "vm-down",
        severity: "critical",
        condition: "vm_failed",
        subject: { kind: "vm", id: ID, name: "web" },
        since: NOW - 300,
      },
      opened: NOW - 100,
      approvals: 1,
      verify_minutes: 10,
      language: "ko",
      ...spec,
    },
    status: {
      state: "proposed",
      summary: "The node ran out of memory <b>now</b>.",
      proposal: {
        action: "vm-start",
        kind: "vm_action",
        target: "web",
        request: { method: "POST", path: "/vms/web/actions/start" },
        at: NOW - 60,
      },
      ...status,
    },
  };
}
const preview = (hash: string, more = {}) => ({
  preview: {
    vm: "web",
    power: "stopped",
    power_after: "running",
    phase: "stopped",
    task: "vm-start",
  },
  preview_hash: hash,
  blocked: false,
  warnings: [],
  ...more,
});

function serve({
  remediations = [remediation()],
  policies = [POLICY],
  seen = () => HttpResponse.json(preview("h1")),
  approve = () => HttpResponse.json(remediation({ state: "applying" })),
}: {
  remediations?: Remediation[];
  policies?: Policy[];
  seen?: () => Response;
  approve?: () => Response;
} = {}) {
  mockLists({
    node: [{ ...NODE_FIXTURE, status: { ...NODE_FIXTURE.status, features: ["ai-remediation"] } }],
  });
  const sent: { call: string; match: string | null; body: unknown }[] = [];
  const record =
    (reply: () => Response) =>
    async ({ request }: { request: Request }) => {
      const text = await request.text();
      sent.push({
        call: `${request.method} ${new URL(request.url).pathname.replace(/^.*\/api\/v\d+/, "")}`,
        match: request.headers.get("If-Match"),
        body: text === "" ? null : JSON.parse(text),
      });
      return reply();
    };
  server.use(
    http.get(apiUrl("/remediations"), () =>
      HttpResponse.json({ revision: 9, items: remediations }),
    ),
    // 목록에는 근거가 없고, 하나를 읽으면 있다.
    http.get(apiUrl("/remediations/:key"), ({ params }) =>
      HttpResponse.json(remediations.find((r) => r.id === params.key)),
    ),
    http.get(apiUrl("/remediations/:key/preview"), () => seen()),
    http.post(apiUrl("/remediations/:key/approve"), record(approve)),
    http.post(
      apiUrl("/remediations/:key/reject"),
      record(() => HttpResponse.json(remediation({ state: "rejected" }))),
    ),
    http.get(apiUrl("/remediation-policies"), () =>
      HttpResponse.json({ revision: 9, items: policies }),
    ),
    http.post(
      apiUrl("/remediation-policies"),
      record(() => HttpResponse.json(POLICY)),
    ),
    http.put(
      apiUrl("/remediation-policies/:key"),
      record(() => HttpResponse.json(POLICY)),
    ),
    http.get(apiUrl("/users"), () =>
      HttpResponse.json({ revision: 1, items: [{ id: ACCOUNT, name: "ai-investigator" }] }),
    ),
    http.get(apiUrl("/ai/disclosure"), () =>
      HttpResponse.json({ enabled: true, host: "llm.example.com", model: "m1" }),
    ),
  );
  return sent;
}
const show = (tab = "") =>
  renderPage(<RemediationsPage />, { path: "/remediations", url: `/remediations${tab}` });
async function openSheet() {
  await userEvent.click(await screen.findByRole("button", { name: "Open the proposal for web" }));
  return screen.findByRole("dialog", { name: "Proposal for web" });
}

test("approving sends the hash of the preview that was shown, and the AI text comes second", async () => {
  const sent = serve();
  const { container } = show();
  const sheet = await openSheet();
  const row = await within(sheet).findByText("Task to create");
  const summary = within(sheet).getByRole("heading", { name: "Analysis written by the AI" });
  // 서버의 미리 보기가 AI의 글보다 앞이다. AI의 글은 글자로만 그린다.
  expect(row.compareDocumentPosition(summary)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  expect(sheet).toHaveTextContent("The node ran out of memory <b>now</b>.");
  await expectNoAxeViolations(container);
  await userEvent.click(within(sheet).getByRole("button", { name: "Approve" }));
  const confirm = await screen.findByRole("alertdialog", { name: /^Approve: Start VM web/ });
  expect(sent).toEqual([]);
  await userEvent.click(within(confirm).getByRole("button", { name: "Approve" }));
  await waitFor(() =>
    expect(sent).toEqual([
      { call: `POST /remediations/${ID}/approve`, match: null, body: { preview_hash: "h1" } },
    ]),
  );
});

test("a preview that changed is shown again before anything can be approved", async () => {
  let stale = true;
  const sent = serve({
    approve: () =>
      stale
        ? HttpResponse.json(
            { code: "proposal_stale", message: "changed", details: preview("h2") },
            { status: 409 },
          )
        : HttpResponse.json(remediation({ state: "applying" })),
  });
  show();
  const sheet = await openSheet();
  const approve = async () => {
    await userEvent.click(await within(sheet).findByRole("button", { name: "Approve" }));
    const confirm = await screen.findByRole("alertdialog");
    await userEvent.click(within(confirm).getByRole("button", { name: "Approve" }));
  };
  await waitFor(() => expect(within(sheet).getByRole("button", { name: "Approve" })).toBeEnabled());
  await approve();
  expect(await within(sheet).findByText(/so nothing ran/)).toBeVisible();
  stale = false;
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  await approve();
  await waitFor(() =>
    expect(sent.map((s) => s.body)).toEqual([{ preview_hash: "h1" }, { preview_hash: "h2" }]),
  );
});

test("someone who may not run the action sees why and can still reject with a reason", async () => {
  const sent = serve({
    seen: () => HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }),
  });
  show();
  const sheet = await openSheet();
  expect(await within(sheet).findByText(/You are not allowed to run this action/)).toBeVisible();
  expect(within(sheet).getByRole("button", { name: "Approve" })).toBeDisabled();
  await userEvent.click(within(sheet).getByRole("button", { name: "Reject" }));
  const dialog = await screen.findByRole("dialog", { name: "Reject this action?" });
  await userEvent.type(within(dialog).getByLabelText("Reason"), "planned work");
  await userEvent.click(within(dialog).getByRole("button", { name: "Reject" }));
  await waitFor(() =>
    expect(sent).toEqual([
      { call: `POST /remediations/${ID}/reject`, match: null, body: { note: "planned work" } },
    ]),
  );
});

test("the first of two approvals does not promise that the action runs", async () => {
  serve({ remediations: [remediation({}, { approvals: 2 })] });
  show();
  const sheet = await openSheet();
  expect(await within(sheet).findByText("Approvals 0/2")).toBeVisible();
  await waitFor(() => expect(within(sheet).getByRole("button", { name: "Approve" })).toBeEnabled());
  await userEvent.click(within(sheet).getByRole("button", { name: "Approve" }));
  expect(await screen.findByRole("alertdialog")).toHaveTextContent("after 1 more user approves it");
});

test("a finished proposal has nothing to approve and points at the way back", async () => {
  const done = remediation({
    state: "unresolved",
    detail: "the alert is still firing after the action",
    closed_at: NOW,
  });
  done.status.proposal!.action = "history-restore";
  serve({ remediations: [done] });
  show();
  const sheet = await openSheet();
  expect(within(sheet).queryByRole("button", { name: "Approve" })).toBeNull();
  expect(sheet).toHaveTextContent("The alert continues after the action.");
  expect(within(sheet).getByRole("link", { name: "Change history" })).toHaveAttribute(
    "href",
    "/history",
  );
});

test("an analysis written from logs says why it is not shown", async () => {
  serve({ remediations: [remediation({ summary: "", needs: ["cluster.admin"] })] });
  show();
  const sheet = await openSheet();
  expect(within(sheet).getByText(/wrote this analysis from logs or audit records/)).toBeVisible();
  expect(within(sheet).queryByRole("heading", { name: "Analysis written by the AI" })).toBeNull();
});

test("a policy is turned on only after saying where the data goes", async () => {
  const sent = serve();
  const { container } = show("?tab=policies");
  await userEvent.click(await screen.findByRole("button", { name: "Actions for all-alerts" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Turn on" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Turn on policy all-alerts?" });
  expect(confirm).toHaveTextContent("is sent to llm.example.com (m1)");
  await userEvent.click(within(confirm).getByRole("button", { name: "Turn on" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ match: "3", body: { spec: { ...POLICY.spec, enabled: true } } });
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  await expectNoAxeViolations(container);
});

test("a new policy starts off and needs an account", async () => {
  const sent = serve({ policies: [], remediations: [] });
  show();
  expect(await screen.findByText("There are no AI remediation policies.")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Add policy" }));
  const form = await screen.findByRole("dialog", { name: "Add policy" });
  await userEvent.type(within(form).getByLabelText("Name"), "night");
  await userEvent.click(within(form).getByRole("button", { name: "Add" }));
  expect(await within(form).findByText("Select an investigation account.")).toBeVisible();
  expect(sent).toEqual([]);
  await expectNoAxeViolations(form);
  await userEvent.selectOptions(
    within(form).getByLabelText("Investigation account"),
    "ai-investigator",
  );
  await userEvent.click(within(form).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]?.body).toEqual({
    name: "night",
    spec: {
      enabled: false,
      account: ACCOUNT,
      rules: [],
      min_severity: "warning",
      actions: ["vm-start", "vm-reboot", "vm-migrate", "history-restore"],
      approvals: 1,
      verify_minutes: 10,
      max_per_hour: 4,
      language: "en",
    },
  });
});

test("the form keeps the policy and refuses what the server refuses", () => {
  expect(specOf(formOf(POLICY))).toEqual(POLICY.spec);
  const bad = {
    ...newForm("ko"),
    name: "all-alerts",
    actions: [],
    verifyMinutes: "4",
    maxPerHour: "21",
  };
  expect(Object.keys(checkForm(bad, ["all-alerts"])).sort()).toEqual([
    "account",
    "actions",
    "maxPerHour",
    "name",
    "verifyMinutes",
  ]);
  expect(checkForm(formOf(POLICY), null)).toEqual({});
});

test("the record of a policy counts the last 30 days", () => {
  const old = remediation({ applied_at: 1 }, { opened: NOW - 31 * 86_400 });
  const all = [
    remediation(),
    remediation({ state: "resolved", applied_at: NOW }),
    remediation({ state: "no-action", proposal: undefined }),
    remediation({ state: "resolved", applied_at: NOW }, { policy: ID }),
    old,
  ];
  expect(track(POLICY, all, NOW)).toEqual({ proposed: 2, applied: 1, resolved: 1 });
});

test("the server's reasons are shown in the language of the screen", () => {
  const ko = i18n.getFixedT("ko");
  for (const text of [
    "the policy does not allow the proposed action",
    "the proposed change is too large to review here",
    "the model gave no answer",
    "the model declined to investigate this",
    "the node that investigates did not finish",
    "the policy was turned off or deleted",
    "applying started but no result was recorded; check the task list",
    "the alert cleared before approval",
    "nobody decided within 24 hours",
    "the node that evaluates the alert did not answer",
    "the alert is still firing after the action",
  ]) {
    expect(reasonText(ko, text)).toMatch(/[가-힣]/);
  }
  expect(reasonText(ko, "the task failed: no space")).toBe("작업이 실패했습니다: no space");
  expect(reasonText(ko, "planned work")).toBe("planned work");
});
