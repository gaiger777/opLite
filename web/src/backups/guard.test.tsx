import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Backup } from "@/api/types";
import { BackupsPage } from "@/backups/BackupsPage";
import { DAY } from "@/backups/locks";
import { RansomwareHelpButton } from "@/backups/RansomwareHelp";
import { closeHelp } from "@/help/help";
import { HelpPanel } from "@/help/HelpPanel";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { pool, storeBackup, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { rowAction } from "@/test/rowMenu";

afterEach(() => {
  toast.dismiss();
  resetTasks();
  act(() => closeHelp());
});

const now = Math.floor(Date.now() / 1000);
const web = vm("web", "running");
const SUSPICION = {
  at: now - 3600,
  change: 0.62,
  ratio: 0.99,
  baseline_change: 0.03,
  baseline_ratio: 0.41,
  reason: "62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)",
};
// 저장소 정책 30일로 잠긴 깨끗한 백업, 그 뒤의 의심 백업, 잠금이 끝난 옛 백업
const clean = storeBackup("web-1", web, 1, "st", {
  status: { created_at: now - DAY, lock: { until: now + 29 * DAY + 3600, source: "policy" } },
});
const suspect = storeBackup("web-2", web, 2, "st", {
  status: { created_at: now - 600, suspicion: SUSPICION },
});
const ended = storeBackup("web-0", web, 3, "st", {
  status: { created_at: now - 60 * DAY, lock: { until: now - DAY, source: "policy" } },
});

function render3() {
  mockLists({ vm: [web], backup: [ended, clean, suspect], "storage-pool": [pool("local")] });
  return renderPage(<BackupsPage />);
}

it("shows a padlock and a red shield, and filters locked or suspicious backups", async () => {
  const user = userEvent.setup();
  const { container } = render3();
  const table = await screen.findByRole("table", { name: "Backups" });
  const row = (name: string) => within(table).getByText(name).closest("tr")!;
  await within(table).findByText("web-1");
  const lock = row("web-1").querySelector("[data-lock]")!;
  expect(lock.getAttribute("title")).toMatch(/^Locked until .+ · store policy 30 days$/);
  // 툴팁 없이도 화면 읽기에 읽힌다.
  expect(within(row("web-1")).getByText(/^Locked until/)).toHaveClass("sr-only");
  // 끝난 잠금은 자물쇠가 없다.
  expect(row("web-0").querySelector("[data-lock]")).toBeNull();
  const shield = row("web-2").querySelector("[data-suspect]")!;
  expect(shield).toHaveTextContent("Possible ransomware");
  expect(shield.getAttribute("title")).toBe(
    "62% of the disk changed (usual 3%) and the new data barely compresses (size left after compression 99%, usual 41%).",
  );
  await expectNoAxeViolations(container);

  await user.selectOptions(screen.getByRole("combobox", { name: "Protection" }), "locked");
  await waitFor(() => expect(within(table).queryByText("web-2")).not.toBeInTheDocument());
  expect(within(table).getByText("web-1")).toBeVisible();
  expect(within(table).queryByText("web-0")).not.toBeInTheDocument();
  // 고른 상태가 무엇인지 표 위에 글로 보인다
  expect(screen.getByText(/^Nobody, administrators included, can delete/)).toBeVisible();
  await user.selectOptions(screen.getByRole("combobox", { name: "Protection" }), "suspicious");
  expect(screen.getByText(/after ransomware in the VM encrypted its files/)).toBeVisible();
  await waitFor(() => expect(within(table).queryByText("web-1")).not.toBeInTheDocument());
  expect(within(table).getByText("web-2")).toBeVisible();
});

it("turns off Delete for a locked backup and says until when and why", async () => {
  render3();
  const item = await rowAction("Delete backup web-1");
  expect(item).toHaveAttribute("aria-disabled", "true");
  expect(item).toHaveAccessibleDescription(
    /^Locked until .+ · store policy 30 days — nobody can delete it while it is locked\.$/,
  );
  // 잠금이 끝난 백업은 지울 수 있다.
  expect(await rowAction("Delete backup web-0")).not.toHaveAttribute("aria-disabled");
});

it("extends the lock from the details by days and refuses to shorten it", async () => {
  const user = userEvent.setup();
  render3();
  let body: unknown;
  server.use(
    http.post(apiUrl(`/backups/${clean.id}/actions/lock`), async ({ request }) => {
      body = await request.json();
      const sent = body as { days?: number; until?: number };
      const until = sent.until ?? now + (sent.days ?? 0) * DAY;
      return HttpResponse.json({
        ...clean,
        revision: 2,
        status: {
          ...clean.status,
          locked_until: until,
          lock_reason: "manual by admin",
          lock: { until, source: "manual", reason: "manual by admin" },
        },
      } satisfies Backup);
    }),
  );
  await user.click(await screen.findByRole("button", { name: "Details of web-1" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup web-1" });
  expect(sheet).toHaveTextContent(/Locked until .+ · store policy 30 days/);
  await user.click(within(sheet).getByRole("button", { name: "Extend lock" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Extend the lock of web-1" });
  expect(dialog).toHaveTextContent("A lock cannot be shortened or removed.");
  const days = within(dialog).getByLabelText("Days (1–3650)");
  // 지금 잠금(29일 남음)보다 짧게는 못 고른다.
  expect(days).toHaveAttribute("min", "30");
  await user.clear(days);
  await user.type(days, "20");
  expect(within(dialog).getByText(/must be longer than the current lock/)).toBeVisible();
  await user.type(within(dialog).getByLabelText("Type web-1 to confirm"), "web-1");
  expect(within(dialog).getByRole("button", { name: "Extend lock" })).toBeDisabled();
  // 입력 중 오류도 화면 읽기가 바로 읽는다.
  expect(within(dialog).getByText(/must be longer than the current lock/)).toHaveAttribute(
    "aria-live",
    "polite",
  );
  // 1년을 넘으면 햇수를 함께 경고 색으로 보인다(365와 3650을 헷갈리지 않게).
  await user.clear(days);
  await user.type(days, "3650");
  expect(within(dialog).getByText(/\(about 10 years\)\.$/)).toHaveClass("text-warning-fg");
  await user.clear(days);
  await user.type(days, "60");
  expect(within(dialog).getByText(/^Locked until .+\.$/)).not.toHaveClass("text-warning-fg");
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Extend lock" }));
  await waitFor(() => expect(body).toBeDefined());
  // 날 수는 날 수로 보낸다 — 서버 시계로 센다(브라우저 시계가 빠르면 3650일이 거절되던 것).
  expect(body).toEqual({ days: 60 });
  // 응답으로 목록이 바뀐다: 손 잠금
  await waitFor(() => expect(sheet).toHaveTextContent(/locked by hand \(admin\)/));
});

it("hides lock and false-alarm buttons without backup.lock", async () => {
  const user = userEvent.setup();
  mockLists({ vm: [web], backup: [clean, suspect] });
  renderPage(<BackupsPage />, { as: { ...ADMIN, role: "operator" } });
  await user.click(await screen.findByRole("button", { name: "Details of web-2" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup web-2" });
  expect(sheet).toHaveTextContent("Ransomware suspicion");
  expect(within(sheet).queryByRole("button", { name: "Lock" })).toBeNull();
  expect(within(sheet).queryByRole("button", { name: "Mark as false alarm" })).toBeNull();
});

it("draws the suspicion signals and marks a false alarm", async () => {
  const user = userEvent.setup();
  render3();
  let dismissed = false;
  server.use(
    http.post(apiUrl(`/backups/${suspect.id}/actions/dismiss-suspicion`), () => {
      dismissed = true;
      return HttpResponse.json({
        ...suspect,
        revision: 2,
        status: {
          ...suspect.status,
          suspicion: { ...SUSPICION, dismissed_by: "admin", dismissed_at: now },
        },
      } satisfies Backup);
    }),
  );
  await user.click(await screen.findByRole("button", { name: "Details of web-2" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup web-2" });
  expect(within(sheet).getByRole("img", { name: "Changed: 62%, usual 3%" })).toBeVisible();
  expect(
    within(sheet).getByRole("img", { name: "Size left after compression: 99%, usual 41%" }),
  ).toBeVisible();
  expect(sheet).toHaveTextContent("Not locked. This backup can be deleted now.");
  // web-1은 정책으로 잠겼지 자동 잠금이 아니다 — 자동으로 잠갔다고 말하지 않는다.
  expect(sheet).toHaveTextContent("No clean backup was locked automatically");
  expect(sheet).not.toHaveTextContent("was locked automatically until");
  const next = within(sheet).getByRole("list", { name: "What to do next" });
  expect(next).toHaveTextContent("Open the VM console");
  expect(next).toHaveTextContent("Restore the last clean backup, web-1, to a new VM.");
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  await user.click(within(sheet).getByRole("button", { name: "Mark as false alarm" }));
  const confirm = await screen.findByRole("alertdialog", {
    name: "Mark web-2 as a false alarm?",
  });
  expect(confirm).toHaveTextContent("The automatic lock stays.");
  await user.click(within(confirm).getByRole("button", { name: "Mark as false alarm" }));
  await waitFor(() => expect(dismissed).toBe(true));
  await waitFor(() => expect(sheet).toHaveTextContent(/admin marked it as a false alarm at/));
  expect(within(sheet).getByText("Marked as a false alarm")).toBeVisible();
  expect(within(sheet).queryByRole("button", { name: "Mark as false alarm" })).toBeNull();
});

it("says which clean backup was locked automatically and restores it from the details", async () => {
  const user = userEvent.setup();
  const auto = storeBackup("web-1", web, 1, "st", {
    status: {
      created_at: now - DAY,
      lock: {
        until: now + 14 * DAY,
        source: "auto",
        reason: "last clean backup before suspicious web-2",
      },
    },
  });
  mockLists({ vm: [web], backup: [auto, suspect], "storage-pool": [pool("local")] });
  renderPage(<BackupsPage />);
  // ⋯ 메뉴에서도 서랍을 연다.
  await user.click(await rowAction("Details of web-2"));
  const sheet = await screen.findByRole("dialog", { name: "Backup web-2" });
  expect(sheet).toHaveTextContent(
    /The last clean backup before it, web-1, was locked automatically until .+\./,
  );
  await user.click(within(sheet).getByRole("button", { name: "Restore from web-1…" }));
  const dialog = await screen.findByRole("dialog", { name: /web-1/ });
  // 깨끗한 백업이라 의심 경고가 없다.
  expect(within(dialog).queryByRole("alert")).toBeNull();
});

it("opens the details from ?open= (alert links)", async () => {
  mockLists({ vm: [web], backup: [clean, suspect], "storage-pool": [pool("local")] });
  renderPage(<BackupsPage />, { url: `/?open=${suspect.id}` });
  expect(await screen.findByRole("dialog", { name: "Backup web-2" })).toBeVisible();
});

it("warns when restoring a suspicious backup and switches to the last clean one", async () => {
  const user = userEvent.setup();
  render3();
  await user.click(await screen.findByRole("button", { name: "Restore web-2" }));
  let dialog = await screen.findByRole("dialog", { name: /web-2/ });
  expect(within(dialog).getByRole("alert")).toHaveTextContent(
    "Ransomware is suspected in this backup.",
  );
  await user.click(
    within(dialog).getByRole("button", { name: "Use the last clean backup (web-1)" }),
  );
  dialog = await screen.findByRole("dialog", { name: /web-1/ });
  expect(within(dialog).queryByRole("alert")).toBeNull();
});

it("opens the ransomware help with the three threats and a diagram", async () => {
  const user = userEvent.setup();
  renderPage(
    <>
      <RansomwareHelpButton />
      <HelpPanel />
    </>,
  );
  // 머리의 단추(주 동작 자리는 "지금 백업" — 계획 85-7; 항목 하나뿐인 ⋯ 메뉴는 두지 않는다)
  await user.click(await screen.findByRole("button", { name: "Ransomware protection" }));
  const panel = await screen.findByRole("dialog", { name: "Ransomware protection" });
  // 도움말 문구는 늦게 받는다.
  expect(await within(panel).findByText(/A stolen administrator account/)).toBeVisible();
  expect(panel).toHaveTextContent("object lock (COMPLIANCE");
  expect(panel).toHaveTextContent("receiving pool or store of the DR cluster");
  expect(await within(panel).findByRole("img", { name: /^Ransomware protection:/ })).toBeVisible();
  await expectNoAxeViolations(panel);
});
