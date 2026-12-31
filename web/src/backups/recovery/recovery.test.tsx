import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { ApiError } from "@/api/client";
import { BackupsPage } from "@/backups/BackupsPage";
import type { RecoveryCheck, RecoveryPoints } from "@/backups/recovery/points";
import { cutoffIndex } from "@/backups/recovery/points";
import en from "@/i18n/en.json";
import { errorMessage } from "@/i18n/errors";
import i18n from "@/i18n";
import ko from "@/i18n/ko.json";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { backup, pool, sdnNetwork, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { VmDetailPage } from "@/vms/VmDetailPage";

afterEach(resetTasks);

const web = vm("web", "running", {
  spec: {
    ...vm("web", "running").spec,
    nics: [
      { network: "lan", model: "virtio" },
      { network: "dmz", model: "virtio" },
      { network: "user", model: "virtio" },
    ],
  },
});
const b1 = backup("web-1", web, 1, { status: { created_at: 100 } });
const b2 = backup("web-2", web, 2, { status: { created_at: 200 } });
const b3 = backup("web-3", web, 3, { status: { created_at: 300 } });
const b4 = backup("web-4", web, 4, { status: { created_at: 400 } });

/** 서버 `recovery_points`의 답: 새것부터, 의심 백업 web-3에서 자름, web-2를 권함 */
const POINTS: RecoveryPoints = {
  points: [
    point(b4, "after-suspicion", "made at or after suspicious backup web-3"),
    point(b3, "suspicious", "62% of the disk changed"),
    point(b2, "clean", "", "verified"),
    point(b1, "dismissed", "suspicion dismissed by admin"),
  ],
  recommended: b2.id,
  cutoff: { at: 300, reason: { kind: "suspicion", backup: b3.id, name: "web-3" } },
};

function point(
  b: typeof b1,
  verdict: RecoveryPoints["points"][number]["verdict"],
  reason: string,
  confidence: RecoveryPoints["points"][number]["confidence"] = "unchecked",
) {
  return {
    backup: b.id,
    name: b.name,
    created_at: b.status.created_at!,
    target: "bk",
    verdict,
    confidence,
    reason,
  };
}

function check(
  name: string,
  n: number,
  status: Partial<RecoveryCheck["status"]>,
  spec: Partial<RecoveryCheck["spec"]> = {},
): RecoveryCheck {
  return {
    id: `019a0f3c-0000-7000-8108-${String(n).padStart(12, "0")}`,
    name,
    revision: 1,
    labels: {},
    spec: { backups: [b2.id, b1.id], pool: "local", settle_secs: 60, timeout_secs: 900, ...spec },
    status: { state: "pending", started_at: 1_000, ...status },
  };
}

function setup({
  checks = [] as RecoveryCheck[],
  points = POINTS,
  url = "/backups",
  page = true,
}: { checks?: RecoveryCheck[]; points?: RecoveryPoints; url?: string; page?: boolean } = {}) {
  mockLists({
    vm: [web],
    backup: [b1, b2, b3, b4],
    "storage-pool": [pool("local")],
    network: [sdnNetwork("lan"), sdnNetwork("dmz"), sdnNetwork("iso"), sdnNetwork("prod")],
  });
  const asked: URLSearchParams[] = [];
  server.use(
    http.get(apiUrl("/backups/recovery-points"), ({ request }) => {
      asked.push(new URL(request.url).searchParams);
      return HttpResponse.json(points);
    }),
    http.get(apiUrl("/recovery-checks"), () => HttpResponse.json({ revision: 1, items: checks })),
  );
  if (page) {
    renderPage(<BackupsPage />, { path: "/backups", url });
  }
  return asked;
}

async function openFinder() {
  await userEvent.click(await screen.findByRole("button", { name: "Find recovery point" }));
  const dialog = await screen.findByRole("dialog", { name: "Find a clean recovery point" });
  await userEvent.selectOptions(within(dialog).getByLabelText("VM"), "web");
  await within(dialog).findByRole("table", { name: "Recovery points" });
  return dialog;
}

it("lists recovery points with the cutoff band, the recommended point and verdict badges", async () => {
  const asked = setup();
  const dialog = await openFinder();
  const table = within(dialog).getByRole("table", { name: "Recovery points" });
  const rows = within(table).getAllByRole("row").slice(1);
  // 새것부터, 의심 뒤(web-4·web-3) 다음에 띠, 그 아래 깨끗한 지점
  expect(
    rows.map((r) =>
      r.hasAttribute("data-cutoff")
        ? "band"
        : within(r).getAllByRole("cell")[0]!.firstChild!.textContent,
    ),
  ).toEqual(["web-4", "web-3", "band", "web-2", "web-1"]);
  expect(rows[2]).toHaveTextContent(
    /Above this line: after the suspicion \(suspicious backup web-3/,
  );
  expect(within(rows[3]!).getByText("Recommended")).toBeVisible();
  expect(within(rows[0]!).queryByText("Recommended")).toBeNull();
  expect(rows[0]).toHaveTextContent("After suspicion");
  expect(rows[1]).toHaveTextContent("Possible ransomware");
  expect(rows[3]).toHaveTextContent("Clean");
  expect(rows[3]).toHaveTextContent("Data verified");
  expect(rows[4]).toHaveTextContent("Clean (false alarm)");
  expect(rows[4]).toHaveTextContent("suspicion dismissed by admin");
  await expectNoAxeViolations(dialog);
  // VM id로 묻고, 공격 시각을 주면 그 시각(유닉스 초)도 보낸다.
  expect(asked.at(-1)?.get("vm")).toBe(web.id);
  expect(asked.at(-1)?.has("before")).toBe(false);
  await userEvent.type(
    within(dialog).getByLabelText("Only before the attack time"),
    "2026-12-01T10:00",
  );
  await waitFor(() =>
    expect(asked.at(-1)?.get("before")).toBe(
      String(Math.floor(new Date("2026-12-01T10:00").getTime() / 1000)),
    ),
  );
});

it("puts the band at the end when every point is after the cutoff and nowhere without one", () => {
  const pts = POINTS.points;
  expect(cutoffIndex(pts, POINTS.cutoff)).toBe(2);
  expect(cutoffIndex(pts.slice(0, 2), POINTS.cutoff)).toBe(2);
  expect(cutoffIndex(pts, { at: 1_000, reason: { kind: "before" } })).toBe(0);
  expect(cutoffIndex(pts, undefined)).toBe(-1);
});

it("opens the matching dialog from each point action", async () => {
  setup();
  let dialog = await openFinder();
  await userEvent.click(within(dialog).getByRole("button", { name: "Restore web-2" }));
  expect(await screen.findByRole("dialog", { name: "Restore web-2" })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));

  dialog = await openFinder();
  await userEvent.click(within(dialog).getByRole("button", { name: "Isolated restore of web-2" }));
  let check = await screen.findByRole("dialog", { name: "Isolated restore" });
  expect(
    within(check).getByRole("switch", { name: "Keep the VM that boots running" }),
  ).toBeChecked();
  expect(within(check).getByRole("listitem")).toHaveTextContent("web-2");
  await userEvent.click(within(check).getByRole("button", { name: "Cancel" }));

  dialog = await openFinder();
  await userEvent.click(within(dialog).getByRole("button", { name: "Boot check web-1" }));
  check = await screen.findByRole("dialog", { name: "Boot check" });
  expect(
    within(check).getByRole("switch", { name: "Keep the VM that boots running" }),
  ).not.toBeChecked();
  await userEvent.click(within(check).getByRole("button", { name: "Cancel" }));

  // 머리 단추: 쓸 수 있는 지점(깨끗함·오탐) 새것부터
  dialog = await openFinder();
  await userEvent.click(
    within(dialog).getByRole("button", { name: "Check candidates in turn (2)" }),
  );
  check = await screen.findByRole("dialog", { name: "Boot check" });
  expect(
    within(check)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["web-2", "web-1"]);
});

it("sends only the pool and candidates by default and opens the new check", async () => {
  const created = check("web-20261215-100000", 9, {});
  let body: unknown;
  let checks: RecoveryCheck[] = [];
  setup();
  server.use(
    http.post(apiUrl("/recovery-checks"), async ({ request }) => {
      body = await request.json();
      checks = [created];
      return HttpResponse.json(created, { status: 202 });
    }),
    http.get(apiUrl("/recovery-checks"), () => HttpResponse.json({ revision: 1, items: checks })),
  );
  const dialog = await openFinder();
  await userEvent.click(
    within(dialog).getByRole("button", { name: "Check candidates in turn (2)" }),
  );
  const form = await screen.findByRole("dialog", { name: "Boot check" });
  await userEvent.click(within(form).getByRole("button", { name: "Start check" }));
  expect(within(form).getByText("Choose a storage pool.")).toBeVisible();
  await userEvent.selectOptions(within(form).getByLabelText("Storage pool for the disks"), "local");
  await userEvent.click(within(form).getByRole("button", { name: "Start check" }));
  // 복구 시험 탭의 그 시험 서랍으로 간다.
  expect(
    await screen.findByRole("dialog", { name: "Recovery check web-20261215-100000" }),
  ).toBeVisible();
  expect(JSON.stringify(body)).toBe(`{"backups":["${b2.id}","${b1.id}"],"pool":"local"}`);
  expect(screen.getByRole("link", { name: "Recovery checks", hidden: true })).toHaveAttribute(
    "aria-current",
    "page",
  );
});

it("sends the network map, wait, time limit and keep when changed", async () => {
  let body: unknown;
  setup();
  server.use(
    http.post(apiUrl("/recovery-checks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(check("c", 9, {}), { status: 202 });
    }),
  );
  const dialog = await openFinder();
  await userEvent.click(within(dialog).getByRole("button", { name: "Boot check web-2" }));
  const form = await screen.findByRole("dialog", { name: "Boot check" });
  await userEvent.selectOptions(within(form).getByLabelText("Storage pool for the disks"), "local");
  // 백업 NIC의 네트워크마다(user는 빼고) 거품이 기본
  expect(within(form).getByLabelText("Instead of lan")).toHaveValue("");
  expect(within(form).getByLabelText("Instead of dmz")).toHaveValue("");
  expect(within(form).queryByLabelText("Instead of user")).toBeNull();
  await userEvent.selectOptions(within(form).getByLabelText("Instead of lan"), "iso");
  await userEvent.selectOptions(within(form).getByLabelText("Wait for"), "agent");
  await userEvent.clear(within(form).getByLabelText("Time limit (minutes)"));
  await userEvent.type(within(form).getByLabelText("Time limit (minutes)"), "90");
  await userEvent.click(
    within(form).getByRole("switch", { name: "Keep the VM that boots running" }),
  );
  await userEvent.click(within(form).getByRole("button", { name: "Start check" }));
  expect(within(form).getByText("Enter 1 to 60 minutes.")).toBeVisible();
  await userEvent.clear(within(form).getByLabelText("Time limit (minutes)"));
  await userEvent.type(within(form).getByLabelText("Time limit (minutes)"), "30");
  await userEvent.click(within(form).getByRole("button", { name: "Start check" }));
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    backups: [b2.id],
    pool: "local",
    wait: "agent",
    timeout_secs: 1800,
    networks: { lan: "iso" },
    keep: true,
  });
});

it("finds recovery points of the VM itself from the VM's backups tab", async () => {
  const asked = setup({ page: false });
  renderPage(<VmDetailPage />, { path: "/vms/:name", url: "/vms/web?tab=backups", as: ADMIN });
  await userEvent.click(await screen.findByRole("button", { name: "Find recovery point" }));
  const dialog = await screen.findByRole("dialog", { name: "Find a clean recovery point" });
  // VM은 고정 — 고르는 칸이 없다
  expect(within(dialog).queryByRole("combobox", { name: "VM" })).toBeNull();
  expect(await within(dialog).findByRole("table", { name: "Recovery points" })).toBeVisible();
  expect(asked.at(-1)?.get("vm")).toBe(web.id);
});

const RUNNING = check("web-run", 1, {
  state: "running",
  attempts: [
    {
      backup: b2.id,
      backup_name: "web-2",
      phase: "waiting",
      vm: "web-chk",
      started_at: 1_000,
      networks: ["rc-00000001-1"],
    },
  ],
});
const KEPT = check(
  "web-kept",
  2,
  {
    state: "kept",
    bubbles: { lan: "rc-00000002-1" },
    attempts: [
      {
        backup: b2.id,
        backup_name: "web-2",
        phase: "passed",
        result: "ok",
        vm: "web-chk",
        started_at: 1_000,
        booted_at: 1_030,
        guest: { os: "Rocky Linux 10", ips: ["10.0.0.5"] },
        detail: "guest agent answered (Rocky Linux 10)",
      },
    ],
  },
  { keep: true, networks: { dmz: "iso" } },
);
const FAILED = check("web-failed", 3, {
  state: "failed",
  finished_at: 1_900,
  attempts: [
    {
      backup: b2.id,
      backup_name: "web-2",
      phase: "cleaned",
      result: "failed",
      started_at: 1_000,
      detail: "guest agent did not answer within 15m",
    },
  ],
});

it("lists recovery checks with state, candidates, passed backup and time", async () => {
  const passed = check("web-ok", 4, {
    state: "passed",
    passed: b1.id,
    finished_at: 1_125,
    attempts: [
      {
        backup: b2.id,
        backup_name: "web-2",
        phase: "cleaned",
        result: "failed",
        started_at: 1_000,
      },
      { backup: b1.id, backup_name: "web-1", phase: "cleaned", result: "ok", started_at: 1_050 },
    ],
  });
  setup({ checks: [passed, FAILED], url: "/backups?tab=checks" });
  const table = await screen.findByRole("table", { name: "Recovery checks" });
  const row = (await within(table).findByText("web-ok")).closest("tr")!;
  expect(row).toHaveTextContent("Passed");
  expect(row).toHaveTextContent("web-1");
  expect(row).toHaveTextContent("2m 5s");
  expect(within(table).getByText("web-failed").closest("tr")).toHaveTextContent("Failed");
});

it("offers cancel while a check runs and shows the step of each attempt", async () => {
  let cancelled = false;
  setup({ checks: [RUNNING], url: `/backups?tab=checks&open=${RUNNING.id}` });
  server.use(
    http.post(apiUrl(`/recovery-checks/${RUNNING.id}/actions/cancel`), () => {
      cancelled = true;
      return HttpResponse.json(RUNNING);
    }),
  );
  const sheet = await screen.findByRole("dialog", { name: "Recovery check web-run" });
  const steps = within(sheet).getByRole("list", {
    name: "Steps of attempt 1: Waiting for the guest",
  });
  expect(within(steps).getByText("Wait").closest("li")).toHaveAttribute("aria-current", "step");
  expect(within(sheet).getByRole("link", { name: "web-chk" })).toHaveAttribute(
    "href",
    "/vms/web-chk",
  );
  expect(within(sheet).queryByRole("button", { name: "Delete" })).toBeNull();
  expect(within(sheet).queryByRole("button", { name: "Move to production" })).toBeNull();
  await userEvent.click(within(sheet).getByRole("button", { name: "Cancel check" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Cancel recovery check web-run" });
  await userEvent.click(within(confirm).getByRole("button", { name: "Cancel check" }));
  await waitFor(() => expect(cancelled).toBe(true));
});

it("moves a kept VM to production after typing the check name, sending only changed networks", async () => {
  let body: unknown;
  setup({ checks: [KEPT], url: `/backups?tab=checks&open=${KEPT.id}` });
  server.use(
    http.post(apiUrl(`/recovery-checks/${KEPT.id}/actions/promote`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(KEPT);
    }),
  );
  const sheet = await screen.findByRole("dialog", { name: "Recovery check web-kept" });
  expect(within(sheet).getByRole("link", { name: "Open console" })).toHaveAttribute(
    "href",
    "/vms/web-chk/console",
  );
  expect(within(sheet).getByText("Rocky Linux 10")).toBeVisible();
  expect(within(sheet).getByText("10.0.0.5")).toBeVisible();
  await expectNoAxeViolations(sheet);
  expect(within(sheet).getByRole("button", { name: "Clean up" })).toBeVisible();
  expect(within(sheet).queryByRole("button", { name: "Cancel check" })).toBeNull();
  await userEvent.click(within(sheet).getByRole("button", { name: "Move to production" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Move web-chk to production" });
  // 이름을 바꾸지 않고 꺼진 채 남는다고 말한다.
  expect(confirm).toHaveTextContent("keeps its test name web-chk and stays stopped");
  // 원본 네트워크(거품 lan, 고른 격리 dmz)마다 기본은 원본
  expect(within(confirm).getByLabelText("Network for dmz")).toHaveValue("dmz");
  expect(within(confirm).getByLabelText("Network for lan")).toHaveValue("lan");
  await userEvent.selectOptions(within(confirm).getByLabelText("Network for lan"), "prod");
  const go = within(confirm).getByRole("button", { name: "Move to production" });
  expect(go).toBeDisabled();
  await userEvent.type(within(confirm).getByLabelText("Type web-kept to confirm"), "web-kept");
  await userEvent.click(go);
  await waitFor(() => expect(body).toEqual({ networks: { lan: "prod" } }));
});

it("deletes a finished check and cleans up a kept one", async () => {
  let deleted = false;
  let cleaned = false;
  setup({ checks: [FAILED, KEPT], url: `/backups?tab=checks&open=${FAILED.id}` });
  server.use(
    http.delete(apiUrl(`/recovery-checks/${FAILED.id}`), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
    http.post(apiUrl(`/recovery-checks/${KEPT.id}/actions/cleanup`), () => {
      cleaned = true;
      return HttpResponse.json(KEPT);
    }),
  );
  let sheet = await screen.findByRole("dialog", { name: "Recovery check web-failed" });
  expect(within(sheet).getByText("guest agent did not answer within 15m")).toBeVisible();
  // 치운 시도의 VM은 링크가 아니다(없다), 끝난 시험에는 취소·넘기기가 없다.
  expect(within(sheet).queryByRole("button", { name: "Cancel check" })).toBeNull();
  expect(within(sheet).queryByRole("button", { name: "Clean up" })).toBeNull();
  await userEvent.click(within(sheet).getByRole("button", { name: "Delete" }));
  let confirm = await screen.findByRole("alertdialog", {
    name: "Delete recovery check web-failed",
  });
  await userEvent.click(within(confirm).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(deleted).toBe(true));

  await userEvent.click(
    await screen.findByRole("button", { name: "Details of recovery check web-kept" }),
  );
  sheet = await screen.findByRole("dialog", { name: "Recovery check web-kept" });
  expect(within(sheet).queryByRole("button", { name: "Delete" })).toBeNull();
  await userEvent.click(within(sheet).getByRole("button", { name: "Clean up" }));
  confirm = await screen.findByRole("alertdialog", { name: "Clean up recovery check web-kept" });
  await userEvent.click(within(confirm).getByRole("button", { name: "Clean up" }));
  await waitFor(() => expect(cleaned).toBe(true));
});

it("shows the boot result of each backup with its time and reason", async () => {
  const ok = backup("web-ok", web, 5, {
    status: {
      boot_check: {
        at: 1_793_761_200,
        state: "ok",
        wait: "agent",
        detail: "guest agent answered (Rocky Linux 10)",
        check: RUNNING.id,
        os: "Rocky Linux 10",
      },
    },
  });
  const bad = backup("web-bad", web, 6, {
    status: {
      boot_check: {
        at: 1_793_761_200,
        state: "failed",
        wait: "running",
        detail: "VM stopped after 12s",
        check: RUNNING.id,
      },
    },
  });
  mockLists({ vm: [web], backup: [ok, bad, b1], "storage-pool": [pool("local")] });
  renderPage(<BackupsPage />);
  const table = await screen.findByRole("table", { name: "Backups" });
  const headers = within(table).getAllByRole("columnheader");
  const cell = async (name: string) =>
    within((await within(table).findByText(name)).closest("tr")!).getAllByRole("cell")[
      headers.findIndex((h) => h.textContent === "Boot")
    ]!;
  expect(await cell("web-ok")).toHaveTextContent("Boots");
  expect(
    within(await cell("web-bad"))
      .getByText("Boot failed")
      .closest("[data-slot=status-chip]"),
  ).toHaveAccessibleDescription(/^Boot check 2026-11-04 03:00 UTC: VM stopped after 12s/);
  expect(await cell("web-1")).toHaveTextContent("—");
  // 서랍의 "부팅 검증" 칸: 마지막 결과·그 시험·단추
  await userEvent.click(within(table).getByRole("button", { name: "Details of web-ok" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup web-ok" });
  const section = within(sheet).getByRole("region", { name: /Boot check/ });
  expect(section).toHaveTextContent("Guest OS: Rocky Linux 10");
  expect(within(section).getByRole("link", { name: "See the check" })).toHaveAttribute(
    "href",
    `/backups?tab=checks&open=${RUNNING.id}`,
  );
  await userEvent.click(within(section).getByRole("button", { name: "Boot check" }));
  const form = await screen.findByRole("dialog", { name: "Boot check" });
  expect(within(form).getByRole("listitem")).toHaveTextContent("web-ok");
});

it("restores into an isolated network as a kept recovery check when the switch is on", async () => {
  let body: unknown;
  const created = check("web-20261215-110000", 7, {});
  setup();
  server.use(
    http.post(apiUrl("/recovery-checks"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(created, { status: 202 });
    }),
    http.get(apiUrl("/recovery-checks"), () =>
      HttpResponse.json({ revision: 1, items: [created] }),
    ),
  );
  await userEvent.click(await screen.findByRole("button", { name: "Restore web-2" }));
  const dialog = await screen.findByRole("dialog", { name: "Restore web-2" });
  await userEvent.click(
    within(dialog).getByRole("switch", {
      name: "Power on in an isolated network (isolated restore)",
    }),
  );
  // 이름·네트워크 맵·라이브 복원 대신 시험이 만들어진다.
  expect(within(dialog).queryByLabelText("New VM name")).toBeNull();
  expect(within(dialog).queryByLabelText("Network for lan")).toBeNull();
  await userEvent.selectOptions(
    within(dialog).getByLabelText("Storage pool for the disks"),
    "local",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Start isolated restore" }));
  expect(
    await screen.findByRole("dialog", { name: "Recovery check web-20261215-110000" }),
  ).toBeVisible();
  expect(body).toEqual({ backups: [b2.id], pool: "local", keep: true });
});

it("translates the recovery check error codes in both languages", () => {
  for (const code of [
    "recovery_check_invalid",
    "recovery_check_network_required",
    "recovery_check_not_isolated",
    "recovery_check_busy",
    "recovery_check_not_kept",
    "recovery_check_leftovers",
    "vm_not_found",
  ]) {
    expect(en.errors).toHaveProperty(code);
    expect(ko.errors).toHaveProperty(code);
  }
  const busy = new ApiError(409, "recovery_check_busy", 'backup "web-2" is in check web-run');
  expect(errorMessage(i18n.getFixedT("ko"), busy)).toBe(
    `${ko.errors.recovery_check_busy} 상세 정보: backup "web-2" is in check web-run`,
  );
  expect(errorMessage(i18n.getFixedT("en"), busy)).toBe(
    `${en.errors.recovery_check_busy} Details: backup "web-2" is in check web-run`,
  );
  // 경보 조건 이름
  expect(ko.alerts.condition.recovery_check_failed).toBe("복구 테스트 실패");
  expect(en.alerts.condition.recovery_check_failed).toBe("Recovery check failed");
});
