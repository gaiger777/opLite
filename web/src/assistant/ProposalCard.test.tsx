import { readFileSync } from "node:fs";
import { join } from "node:path";

import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AiProposal } from "@/assistant/api";
import { PROP, proposal } from "@/assistant/fixtures";
import { drainBlockedText, ProposalCard, warningText } from "@/assistant/ProposalCard";
import i18n from "@/i18n";
import { useState } from "react";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

function Card({ first, owner = true }: { first: AiProposal; owner?: boolean }) {
  const [card, setCard] = useState(first);
  return <ProposalCard proposal={card} owner={owner} onChange={setCard} />;
}

function show(first: AiProposal, owner = true) {
  return renderPage(<Card first={first} owner={owner} />, { path: "*", url: "/" });
}

const PLAN = {
  plan: "pl1",
  steps: [
    {
      n: 1,
      action: "update",
      kind: "Vm",
      name: "web-1",
      diff: [{ op: "replace", path: "spec.memory_mib", old: 2048, new: 4096 }],
    },
    { n: 2, action: "create", kind: "AlertRule", name: "cpu-hot" },
  ],
  summary: { create: 1, update: 1, delete: 0, unchanged: 0, blocked: 0 },
  extra: [
    {
      kind: "AlertRule",
      name: "cpu-hot",
      firing: {
        subjects: [
          {
            subject: { kind: "vm", name: "web-1" },
            truth: "true",
            matched: [{ text: "cpu 97 > 90" }],
          },
        ],
      },
    },
    {
      kind: "HaCheck",
      name: "uplink",
      firing: {
        nodes: [{ node: "svc02", truth: "unknown", outcome: "nothing", leaves: [] }],
      },
    },
    {
      kind: "AlertRule",
      name: "broken",
      error: "rule spec is invalid: unknown metric",
      error_code: "invalid_request",
    },
  ],
};

describe("a card per kind, drawn from the server preview", () => {
  it("apply: the plan table and what would fire now", async () => {
    show(
      proposal({
        kind: "apply",
        target: "",
        action: undefined,
        request: { method: "POST", path: "/apply" },
        preview: PLAN,
        warnings: [],
      }),
    );
    const card = await screen.findByRole("article", { name: "Proposal: Apply manifests" });
    expect(within(card).getByRole("list", { name: "Plan steps" })).toBeInTheDocument();
    expect(within(card).getByText("web-1")).toBeInTheDocument();
    expect(within(card).getByText("Would fire now — AlertRule cpu-hot")).toBeInTheDocument();
    expect(within(card).getByRole("cell", { name: "vm/web-1" })).toBeInTheDocument();
    expect(within(card).getByRole("cell", { name: "cpu 97 > 90" })).toBeInTheDocument();
    // 참·거짓·모름과 HA 검사의 결과는 낱말로(서버 열거값이 아니라), 미리 보기 실패는 아는 오류 code의 글로
    expect(within(card).getByRole("cell", { name: "True" })).toBeInTheDocument();
    expect(within(card).getByRole("cell", { name: "Unknown · nothing to do" })).toBeInTheDocument();
    expect(
      within(card).getByText(/^Cannot tell: .*rule spec is invalid: unknown metric/),
    ).toBeInTheDocument();
    expect(within(card).getByText(/POST \/api\/v1\/apply/)).toBeInTheDocument();
  });

  it("apply in Korean: enum values and plan problems in the screen language", async () => {
    await i18n.changeLanguage("ko");
    try {
      show(
        proposal({
          kind: "apply",
          target: "",
          action: undefined,
          blocked: true,
          request: { method: "POST", path: "/apply" },
          preview: {
            ...PLAN,
            steps: [
              {
                n: 1,
                action: "blocked",
                kind: "Vm",
                name: "web-1",
                problems: [
                  { level: "error", code: "forbidden", message: "you may not change this VM" },
                ],
              },
            ],
            summary: { create: 0, update: 0, delete: 0, unchanged: 0, blocked: 1 },
          },
          warnings: [],
        }),
      );
      const card = await screen.findByRole("article", { name: "제안: 매니페스트 적용" });
      expect(within(card).getByRole("cell", { name: "참" })).toBeInTheDocument();
      expect(
        within(card).getByRole("cell", { name: "알 수 없음 · 작업 없음" }),
      ).toBeInTheDocument();
      // 막힌 단계의 까닭: 오류 code의 한국어 글에 서버의 설명을 덧붙여
      expect(
        within(card).getByText(/^이 작업을 할 권한이 없습니다\..*you may not change this VM/),
      ).toBeInTheDocument();
    } finally {
      await i18n.changeLanguage("en");
    }
  });

  it("history restore: a blocked plan explains why and cannot be approved", async () => {
    show(
      proposal({
        kind: "history_restore",
        target: "vm web-1",
        action: undefined,
        blocked: true,
        request: { method: "POST", path: "/history/vm/web-1/restore", body: { revision: 7 } },
        preview: {
          steps: [
            {
              n: 1,
              action: "blocked",
              kind: "Vm",
              name: "web-1",
              problems: [
                { level: "error", code: "forbidden", message: "you may not change this VM" },
              ],
            },
          ],
          summary: { create: 0, update: 0, delete: 0, unchanged: 0, blocked: 1 },
        },
        warnings: [],
      }),
    );
    const card = await screen.findByRole("article", {
      name: "Proposal: Restore vm web-1 to revision 7",
    });
    expect(within(card).getByText(/you may not change this VM/)).toBeInTheDocument();
    expect(
      within(card).getByText(
        /1 step of the plan is blocked\. A blocked proposal cannot be approved\./,
      ),
    ).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Approve…" })).toBeDisabled();
    expect(within(card).getByRole("button", { name: "Reject" })).toBeEnabled();
  });

  it("vm power action: before and after, the server warnings above the buttons", async () => {
    show(proposal());
    const card = await screen.findByRole("article", { name: "Proposal: Force stop VM web-1" });
    expect(within(card).getByText("running", { selector: "b" })).toBeInTheDocument();
    expect(within(card).getByText("stopped", { selector: "b" })).toBeInTheDocument();
    expect(within(card).getByText("Force — does not wait for the guest")).toBeInTheDocument();
    expect(within(card).getByText("vm-force-stop")).toBeInTheDocument();
    expect(
      within(card).getByText(
        "This is an HA VM: HA does not restart a VM that was stopped on purpose.",
      ),
    ).toBeInTheDocument();
    const warnings = within(card).getByRole("group", { name: "Know this before approving" });
    expect(warnings).toHaveTextContent("Forces the VM off immediately");
    // 경고는 단추보다 앞에 있다
    const approve = within(card).getByRole("button", { name: "Approve…" });
    expect(
      warnings.compareDocumentPosition(approve) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // 승인은 주 단추가 아니다(확인 대화상자에서 한 번 더)
    expect(approve).toHaveAttribute("data-variant", "outline");
    expect(within(card).getByText(/expires in 1[34]:\d\d/)).toBeInTheDocument();
  });

  it("vm restart: power that does not change is said once, not as running → running", async () => {
    show(
      proposal({
        action: "reboot",
        preview: {
          vm: "web-1",
          action: "reboot",
          force: false,
          power: "running",
          phase: "running",
          power_after: "running",
          task: "vm-reboot",
          warnings: [],
        },
      }),
    );
    const card = await screen.findByRole("article");
    expect(within(card).getByText(/stays running/)).toBeInTheDocument();
    expect(within(card).queryByText(/→/)).toBeNull();
  });

  it("vm migrate: source, target and the checks that passed", async () => {
    show(
      proposal({
        action: "migrate",
        request: { method: "POST", path: "/vms/v1/migrate", body: { node: "n2" } },
        preview: {
          vm: "web-1",
          source: "svc01",
          target: "svc02",
          target_id: "n2",
          checks: ["vm_running", "target_capacity"],
          disks_copied: 1,
          warnings: ["crosses placement rule keep-apart"],
        },
        warnings: [],
      }),
    );
    const card = await screen.findByRole("article", { name: "Proposal: Migrate VM web-1" });
    expect(within(card).getByText("svc01 → svc02")).toBeInTheDocument();
    expect(within(card).getByText("VM is running, target has capacity")).toBeInTheDocument();
    expect(within(card).getByText("Local disks to copy")).toBeInTheDocument();
    expect(within(card).getByText("crosses placement rule keep-apart")).toBeInTheDocument();
  });

  it("node drain: the simulation table", async () => {
    show(
      proposal({
        kind: "node_drain",
        target: "svc02",
        action: undefined,
        request: { method: "POST", path: "/nodes/n2/drain" },
        preview: {
          steps: [
            {
              drain: {
                node: "svc02",
                moved: [{ vm: "v1", vm_name: "web-1", to: "n1", to_name: "svc01" }],
                blocked: [
                  { vm: "v2", vm_name: "db-1", reason: "pinned to svc02" },
                  {
                    vm_name: "app-1",
                    reason: "placement rule keep-here",
                    code: "placement_rule",
                    params: { rules: "keep-here" },
                  },
                  {
                    vm_name: "app-2",
                    reason: "an affinity partner you cannot see could not move",
                    code: "affinity_partner_hidden",
                  },
                ],
                hidden_vms: 2,
              },
            },
          ],
          warnings: [
            "placed by allocation only",
            {
              code: "sim_drain_local_disks",
              message:
                "the drain preview does not check snapshots or storage migration support of VMs with disks on local pools",
            },
          ],
          readiness: { level: "ok" },
        },
        warnings: [{ code: "node_drain", message: "draining moves every VM off svc02" }],
      }),
    );
    const card = await screen.findByRole("article", { name: "Proposal: Drain node svc02" });
    const table = within(card).getByRole("table", { name: "Drain simulation of svc02" });
    expect(
      within(table)
        .getAllByRole("row")
        .map((r) => r.textContent),
    ).toEqual([
      "VMMoves toCannot move because",
      "web-1svc01",
      // code 없는 까닭(스케줄러 문구·옛 노드)은 서버 문구 그대로, code가 있으면 이 화면의 언어로
      "db-1—pinned to svc02",
      "app-1—Placement rule keep-here keeps it here",
      "app-2—An affinity partner you cannot see could not move",
    ]);
    expect(within(card).getByText("2 VMs you cannot see were left out.")).toBeInTheDocument();
    expect(within(card).getByText("placed by allocation only")).toBeInTheDocument();
    expect(
      within(card).getByText(/^The drain preview does not check snapshots/),
    ).toBeInTheDocument();
    expect(within(card).getByText("N+1 after draining: Met")).toBeInTheDocument();
  });

  it("a preview that failed its checks says why and disables Approve", async () => {
    show(
      proposal({
        action: "reboot",
        blocked: true,
        preview: { error: { code: "vm_busy", message: "the VM has a task running" } },
        warnings: [],
      }),
    );
    const card = await screen.findByRole("article", { name: "Proposal: Reboot VM web-1" });
    expect(
      // 아는 오류 code는 이 화면의 언어로, 서버의 설명은 덧붙여서
      within(card).getByText(
        /Blocked: Another operation on this VM .* Details: the VM has a task running \(vm_busy\)/,
      ),
    ).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Approve…" })).toBeDisabled();
  });

  it("draws server text as text, never as markup", async () => {
    const { container } = show(
      proposal({
        target: "<img src=x onerror=alert(1)>",
        warnings: [{ code: "not_known_here", message: "<b>bold</b> warning" }],
      }),
    );
    await screen.findByRole("article");
    expect(container.querySelectorAll("img, b:not(.font-medium)")).toHaveLength(0);
    expect(screen.getByText("<b>bold</b> warning")).toBeInTheDocument();
  });
});

// 서버 경고는 code로 온다: 아는 code는 이 화면의 언어로(값은 params), 모르는 code는 서버의 영어 문구 그대로.
describe("server warnings by code", () => {
  const en = i18n.getFixedT("en");
  const ko = i18n.getFixedT("ko");

  it("translates known codes with their params in both languages", () => {
    const acts = {
      code: "ha_check_acts",
      params: { object: "HaCheck ping", effect: "fence" },
      message: "HaCheck ping: when this check fails the cluster will power a node off (fencing)",
    };
    expect(warningText(en, acts)).toBe(
      "HaCheck ping: when this check fails the cluster will power a node off (fencing) — it is not in observe mode.",
    );
    expect(warningText(ko, acts)).toBe(
      "HaCheck ping: 이 검사가 실패하면 클러스터가 노드의 전원을 끕니다(강제 차단) — 관찰 모드가 아닙니다.",
    );
    const already = { code: "already_in_state", params: { power: "stopped" }, message: "m" };
    expect(warningText(ko, already)).toBe(
      "VM이 이미 정지 상태로 설정되어 있습니다. 이 동작으로 변경되는 내용은 없습니다.",
    );
    expect(warningText(ko, { code: "vm_force_stop", message: "Forces the VM off" })).toMatch(
      /^VM을 즉시 강제 정지합니다/,
    );
    const cpu = { code: "cpu_differs", params: { flags: "avx512vbmi" }, message: "lacks" };
    expect(warningText(ko, cpu)).toBe(
      "대상 노드에 게스트가 사용 중일 수 있는 CPU 기능이 없습니다: avx512vbmi",
    );
    expect(warningText(en, cpu)).toBe(
      "The target node lacks CPU features the guest may be using: avx512vbmi",
    );
    // 글에 넣을 값이 모자라면(옛 서버의 경고) 서버의 영어 문구 그대로
    expect(warningText(ko, { code: "cpu_differs", message: "host model differs" })).toBe(
      "host model differs",
    );
  });

  it("falls back to the server message for unknown codes and odd shapes", () => {
    expect(warningText(ko, { code: "brand_new", message: "something new" })).toBe("something new");
    expect(warningText(ko, { code: "effect.fence", message: "not a key" })).toBe("not a key");
    expect(warningText(ko, "an older server's plain line")).toBe("an older server's plain line");
    expect(warningText(ko, null)).toBe("");
  });

  it("has a Korean and an English line for every code the server sends", () => {
    // 서버 코드에서 경고를 만드는 곳(제안의 경고·`dry_run` 미리 보기)의 code를 모은다 — 서버가 code를 더하면 여기서 걸린다.
    const crates = join(import.meta.dirname, "../../../crates/orbivisor-api/src");
    const found = (file: string, pattern: RegExp) =>
      [...readFileSync(join(crates, file), "utf8").matchAll(pattern)].map((m) => m[1]!);
    const codes = [
      ...found("ai/proposal.rs", /(?:AiWarning::new|\bnote)\(\s*"([a-z0-9_]+)"/g),
      ...found("vms.rs", /AiWarning::new\(\s*"([a-z0-9_]+)"/g),
    ];
    expect(new Set(codes).size).toBeGreaterThanOrEqual(23);
    for (const code of codes) {
      for (const lng of ["en", "ko"]) {
        expect(i18n.exists(`assistant.warning.${code}`, { lng }), `${lng} ${code}`).toBe(true);
      }
    }
  });
});

// 비우기 시뮬레이션의 못 옮기는 까닭은 code로 온다(계획 84-9): 서버가 쓰는 code마다(이름을 가린 `_hidden` 짝까지) 두 언어 글이 있다.
describe("drain blocked reasons by code", () => {
  it("has a Korean and an English line for every code the server sends", () => {
    const crates = join(import.meta.dirname, "../../../crates/orbivisor-api/src");
    const found = (file: string) =>
      [
        ...readFileSync(join(crates, file), "utf8").matchAll(/Blocked::coded\(\s*"([a-z0-9_]+)"/g),
      ].map((m) => m[1]!);
    const codes = [...found("tasks/drain.rs"), ...found("simulate_api.rs")];
    expect(new Set(codes).size).toBeGreaterThanOrEqual(6);
    // 스케줄러가 주는 갈래(scheduler.rs의 MoveBlocked·오버커밋)
    const scheduler = [
      "cpu_not_migratable",
      "node_untrusted",
      "cpu_model",
      "numa",
      "qemu_version",
      "overcommit",
    ];
    for (const code of [...codes, ...scheduler, "affinity_partner_hidden", "local_cdrom_hidden"]) {
      for (const lng of ["en", "ko"]) {
        expect(i18n.exists(`assistant.drainBlocked.${code}`, { lng }), `${lng} ${code}`).toBe(true);
      }
    }
  });

  it("draws known codes with their params and falls back to the server reason", () => {
    const ko = i18n.getFixedT("ko");
    const cdrom = {
      reason: 'VM "db" has ISO …',
      code: "local_cdrom",
      params: { vm: "db", iso: "x.iso", pool: "local" },
    };
    expect(drainBlockedText(ko, cdrom)).toBe(
      "VM db의 CD-ROM에 노드 로컬 풀 local의 ISO x.iso이(가) 있습니다 — 꺼내거나 ISO를 공유 풀에 보관하세요",
    );
    expect(drainBlockedText(ko, { reason: "no node with capacity", code: "no_capacity" })).toBe(
      "여유 용량이 있는 노드가 없습니다",
    );
    expect(
      drainBlockedText(ko, {
        reason: "no node has room for …",
        code: "overcommit",
        params: {
          need_vcpus: "4",
          need_mib: "1024",
          node: "b",
          left_vcpus: "3",
          vcpus: "4",
          left_mib: "7168",
          total_mib: "8192",
        },
      }),
    ).toBe(
      "오버커밋 한도 때문에 수용할 노드가 없습니다(vCPU 4개, 메모리 1024 MiB 필요). 여유가 가장 많은 노드 b의 잔여 용량: vCPU 3/4개, 메모리 7168/8192 MiB",
    );
    // 모르는 code·값이 모자람·code 없음은 서버 문구
    expect(drainBlockedText(ko, { reason: "r1", code: "brand_new" })).toBe("r1");
    expect(drainBlockedText(ko, { reason: "r2", code: "local_cdrom" })).toBe("r2");
    expect(drainBlockedText(ko, { reason: "r3" })).toBe("r3");
  });
});

describe("a card per state", () => {
  it.each<[string, Partial<AiProposal>, string, RegExp | null]>([
    ["pending", {}, "Awaiting approval", null],
    ["stale", { state: "stale" }, "Changed", /preview was rebuilt/],
    ["rejected", { state: "rejected" }, "Rejected", null],
    ["expired by the server", { state: "expired" }, "Expired", null],
    ["expired by the clock", { expires: Date.now() - 1000 }, "Expired", null],
    [
      "failed",
      { state: "failed", result: { status: 409, code: "vm_locked", message: "the VM is locked" } },
      "Failed",
      /Could not apply: the VM is locked \(vm_locked\)/,
    ],
    [
      "unknown outcome",
      { state: "failed", result: { code: "unknown_outcome", message: "check the task list" } },
      "Failed",
      /Outcome unknown — check the task list\./,
    ],
    ["applied", { state: "applied", result: { status: 202, task: "t-9" } }, "Applied", /Applied\./],
  ])("%s", async (_name, extra, badge, text) => {
    show(proposal(extra));
    const card = await screen.findByRole("article");
    expect(within(card).getByText(badge)).toBeInTheDocument();
    if (text) {
      expect(within(card).getByText(text)).toBeInTheDocument();
    }
    const open = badge === "Awaiting approval" || badge === "Changed";
    expect(within(card).queryByRole("button", { name: "Approve…" }) !== null).toBe(open);
    expect(within(card).queryByText(/expires in/) !== null).toBe(open);
    // 끝난 카드에는 경고 상자를 다시 보이지 않는다
    expect(within(card).queryByRole("group", { name: "Know this before approving" }) !== null).toBe(
      open,
    );
  });

  it("links an applied proposal to its task and an unknown outcome to the task list", async () => {
    const applied = show(proposal({ state: "applied", result: { status: 202, task: "t-9" } }));
    expect(await screen.findByRole("link", { name: "See the task" })).toHaveAttribute(
      "href",
      "/tasks?task=t-9",
    );
    applied.unmount();
    show(proposal({ state: "failed", result: { code: "unknown_outcome", message: "x" } }));
    expect(await screen.findByRole("link", { name: "Task list" })).toHaveAttribute(
      "href",
      "/tasks",
    );
  });

  it("shows Approve only to the owner of the conversation", async () => {
    show(proposal(), false);
    const card = await screen.findByRole("article");
    expect(within(card).queryByRole("button", { name: "Approve…" })).toBeNull();
    expect(within(card).queryByRole("button", { name: "Reject" })).toBeNull();
    expect(
      within(card).getByText("Only the owner of this conversation can approve or reject."),
    ).toBeInTheDocument();
  });
});

describe("approving", () => {
  it("confirms with the target, action and warnings and sends the hash of the card shown", async () => {
    const user = userEvent.setup();
    const bodies: unknown[] = [];
    server.use(
      http.post(apiUrl(`/ai/proposals/${PROP}/approve`), async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(
          proposal({ state: "applied", result: { status: 202, task: "t-1" } }),
        );
      }),
    );
    show(proposal());
    await user.click(await screen.findByRole("button", { name: "Approve…" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Approve this proposal?" });
    expect(dialog).toHaveTextContent("Force stop VM web-1");
    expect(dialog).toHaveTextContent("Forces the VM off immediately");
    expect(dialog).toHaveTextContent("POST /api/v1/vms/v1/actions/stop?mode=force");
    expect(bodies).toEqual([]);
    await user.click(within(dialog).getByRole("button", { name: "Approve and apply" }));
    await waitFor(() => expect(bodies).toEqual([{ preview_hash: "hash-1" }]));
    expect(await screen.findByText("Applied")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See the task" })).toHaveAttribute(
      "href",
      "/tasks?task=t-1",
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("replaces a stale card with the fresh one and asks for a new confirmation", async () => {
    const user = userEvent.setup();
    const bodies: { preview_hash: string }[] = [];
    const fresh = proposal({
      state: "stale",
      preview_hash: "hash-2",
      preview: {
        vm: "web-1",
        action: "stop",
        force: true,
        power: "stopped",
        phase: "stopped",
        power_after: "stopped",
        task: "vm-force-stop",
        warnings: ["web-1 is already stopped"],
      },
    });
    server.use(
      http.post(apiUrl(`/ai/proposals/${PROP}/approve`), async ({ request }) => {
        const body = (await request.json()) as { preview_hash: string };
        bodies.push(body);
        if (body.preview_hash !== "hash-2") {
          return HttpResponse.json(
            { code: "proposal_stale", message: "the preview changed", details: fresh },
            { status: 409 },
          );
        }
        return HttpResponse.json(proposal({ state: "applied", result: { status: 202 } }));
      }),
    );
    show(proposal());
    await user.click(await screen.findByRole("button", { name: "Approve…" }));
    await user.click(await screen.findByRole("button", { name: "Approve and apply" }));
    // 새 카드로 바뀌고 대화상자는 닫힌다 — 아무것도 적용되지 않았다
    expect(await screen.findByText("web-1 is already stopped")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(screen.getByRole("status")).toHaveTextContent(/preview was rebuilt/);
    expect(screen.getByText("Changed")).toBeInTheDocument();
    expect(bodies).toEqual([{ preview_hash: "hash-1" }]);
    // 다시 승인하면 새 카드의 지문을 보낸다
    await user.click(screen.getByRole("button", { name: "Approve…" }));
    await user.click(await screen.findByRole("button", { name: "Approve and apply" }));
    await waitFor(() => expect(bodies.at(-1)).toEqual({ preview_hash: "hash-2" }));
    expect(await screen.findByText("Applied")).toBeInTheDocument();
  });

  it("explains a proposal the server will not apply and keeps the dialog open", async () => {
    const user = userEvent.setup();
    server.use(
      http.post(apiUrl(`/ai/proposals/${PROP}/approve`), () =>
        HttpResponse.json(
          { code: "proposal_invalid", message: "the stored request is not allowed" },
          { status: 409 },
        ),
      ),
    );
    show(proposal());
    await user.click(await screen.findByRole("button", { name: "Approve…" }));
    await user.click(await screen.findByRole("button", { name: "Approve and apply" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /cannot be applied.*Nothing was changed/,
    );
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
  });

  it("rejects, and shows the CLI command", async () => {
    const user = userEvent.setup();
    let rejected = 0;
    server.use(
      http.post(apiUrl(`/ai/proposals/${PROP}/reject`), () => {
        rejected += 1;
        return HttpResponse.json(proposal({ state: "rejected" }));
      }),
    );
    show(proposal());
    await user.click(await screen.findByRole("button", { name: "Show in CLI" }));
    expect(screen.getByText(`orbivisorctl ai approve ${PROP}`)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Reject" }));
    expect(await screen.findByText("Rejected")).toBeInTheDocument();
    expect(rejected).toBe(1);
    expect(screen.queryByRole("button", { name: "Approve…" })).toBeNull();
  });
});

it("has no axe violations", async () => {
  const { container } = show(proposal());
  await screen.findByRole("article");
  await expectNoAxeViolations(container, { disable: ["region"] });
});
