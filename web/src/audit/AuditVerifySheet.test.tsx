import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AuditVerifyResponse } from "@/api/types";
import { AuditPage } from "@/audit/AuditPage";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const RESULT: AuditVerifyResponse = {
  nodes: [
    {
      node: "node-a",
      state: "ok",
      entries: 120,
      first_seq: 1,
      last_seq: 120,
      unchained: 3,
      starts_after_rotation: false,
      anchor: { seq: 118, hash: "ab", at: 1761192200000, checked_at: 1761192217104 },
      keys: [
        { fingerprint: "sha256:aa11", from_seq: 1, trusted: false },
        { fingerprint: "sha256:bb22", from_seq: 60, trusted: true },
      ],
      problems: [],
      problem_count: 0,
    },
    {
      node: "node-b",
      state: "broken",
      entries: 10,
      first_seq: 41,
      last_seq: 52,
      unchained: 0,
      starts_after_rotation: true,
      problems: [
        {
          file: "audit.log",
          line: 4,
          seq: 47,
          kind: "missing",
          message: "2 entries missing between entry 44 and entry 47",
        },
      ],
      problem_count: 3,
    },
    {
      node: "node-c",
      state: "unsupported",
      entries: 0,
      unchained: 0,
      starts_after_rotation: false,
      problems: [],
      problem_count: 0,
    },
  ],
};

/** 감사 목록(빈 것)과 사슬 확인의 응답을 정하고, 확인을 부른 수를 센다. */
function mockApis(result: AuditVerifyResponse = RESULT) {
  const calls = { verify: 0 };
  server.use(
    http.get(apiUrl("/audit"), () =>
      HttpResponse.json({ entries: [], unreachable: [], disabled: [], truncated: false }),
    ),
    http.get(apiUrl("/audit/verify"), () => {
      calls.verify += 1;
      return HttpResponse.json(result);
    }),
  );
  return calls;
}

it("checks the hash chain of every node from the title row and shows each result", async () => {
  const calls = mockApis();
  renderPage(<AuditPage />);
  // 열기 전에는 확인하지 않는다(모든 파일을 읽는 일).
  await screen.findByText("No audit entries in this range.");
  expect(calls.verify).toBe(0);
  await userEvent.click(screen.getByRole("button", { name: "Verify integrity" }));
  const sheet = await screen.findByRole("dialog", { name: "Audit log integrity" });
  expect(await within(sheet).findByRole("alert")).toHaveTextContent(
    "Possible tampering on: node-b. Compare with the copies sent to syslog or SIEM.",
  );
  const a = within(sheet).getByRole("region", { name: "node-a" });
  expect(a).toHaveTextContent("Intact");
  expect(a).toHaveTextContent("1–120");
  expect(a).toHaveTextContent("#118");
  expect(a).toHaveTextContent("3 entries from before the upgrade have no hash");
  const b = within(sheet).getByRole("region", { name: "node-b" });
  expect(b).toHaveTextContent("Tampered");
  expect(b).toHaveTextContent("Older entries were removed by log rotation (normal).");
  const problems = within(b).getByRole("list", { name: "Problems found" });
  expect(within(problems).getAllByRole("listitem")[0]).toHaveTextContent(
    "Lines missingaudit.log:42 entries missing between entry 44 and entry 47",
  );
  expect(problems).toHaveTextContent("and 2 more");
  const c = within(sheet).getByRole("region", { name: "node-c" });
  expect(c).toHaveTextContent("Older version");
  expect(c).not.toHaveTextContent("Entries");
  await expectNoAxeViolations(sheet);

  // 다시 확인하면 새로 센다.
  await userEvent.click(within(sheet).getByRole("button", { name: "Check again" }));
  await vi.waitFor(() => expect(calls.verify).toBe(2));
});

it("does not call unchecked nodes intact", async () => {
  mockApis({ nodes: [RESULT.nodes[0]!, RESULT.nodes[2]!] });
  renderPage(<AuditPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Verify integrity" }));
  const sheet = await screen.findByRole("dialog", { name: "Audit log integrity" });
  expect(
    await within(sheet).findByText(/No problems on the nodes that were checked/),
  ).toHaveTextContent("No problems on the nodes that were checked. Not checked: node-c");
  mockApis({ nodes: [RESULT.nodes[0]!] });
  await userEvent.click(within(sheet).getByRole("button", { name: "Check again" }));
  expect(await within(sheet).findByText("The audit logs of all nodes are intact.")).toBeVisible();
});

it("shows the signing key of a node and marks the older one", async () => {
  mockApis();
  renderPage(<AuditPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Verify integrity" }));
  const nodeA = await screen.findByRole("region", { name: "node-a" });
  expect(within(nodeA).getByText("sha256:bb22")).toBeInTheDocument();
  expect(within(nodeA).getByText(/sha256:aa11/)).toHaveTextContent("Older key (from entry 1)");
});
