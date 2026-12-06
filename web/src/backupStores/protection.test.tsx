import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { BackupStoresPage } from "@/backupStores/BackupStoresPage";
import { localSeconds } from "@/backupStores/StoreProtection";
import type { BackupStore, StoreProtection } from "@/backupStores/stores";
import { setTaskOpener } from "@/tasks/center";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { backupStore, NODE, pool, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { create, fillIn, openPanel } from "@/test/composer";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const now = Math.floor(Date.now() / 1000);
const S3 = {
  s3: {
    endpoint: "https://s3.example.com",
    region: "us-east-1",
    bucket: "bk",
    access_key_id: "AK",
  },
};
const OFFSITE = backupStore("offsite", 1, {
  spec: { backend: S3, immutability: { days: 30 } },
  status: {
    phase: "ready",
    protection: {
      versioning: "enabled",
      object_lock_mode: "governance",
      object_lock_days: 14,
      checked_at: now - 60,
      warning:
        "GOVERNANCE retention can be bypassed; default retention 14 days is shorter than immutability 30 days",
    },
  },
});

function stores(get: () => BackupStore[]) {
  server.use(
    http.get(apiUrl("/backup-stores"), () => HttpResponse.json({ revision: 1, items: get() })),
  );
}

it("shows the immutability policy and whether the bucket enforces it", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  const strong = backupStore("vault", 2, {
    spec: { backend: S3 },
    status: {
      phase: "ready",
      protection: {
        versioning: "enabled",
        object_lock_mode: "compliance",
        object_lock_days: 30,
        checked_at: now,
      },
    },
  });
  const local = backupStore("local", 3);
  // 새 서버는 약한 곳을 코드로도 준다 — 이 언어로 번역하고 할 일을 함께 보인다.
  const coded = backupStore("coded", 4, {
    spec: { backend: S3, immutability: { days: 30 } },
    status: {
      phase: "ready",
      protection: {
        ...OFFSITE.status.protection!,
        warnings: ["governance", "retention_shorter"],
      } as StoreProtection,
    },
  });
  stores(() => [OFFSITE, strong, local, coded]);
  const { container } = renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open offsite" }));
  let sheet = await screen.findByRole("dialog", { name: "Backup store offsite" });
  expect(sheet).toHaveTextContent("Immutable for (backup lock)30 days");
  expect(sheet).toHaveTextContent("Immutability enforced by the storeNo");
  expect(sheet).toHaveTextContent("Bucket versioningOn");
  expect(sheet).toHaveTextContent("Object lock modeGOVERNANCE");
  expect(sheet).toHaveTextContent("Default retention14 days");
  // 옛 서버(코드 없음)는 영어 문구 그대로
  const warnings = within(sheet).getByRole("list", { name: "Weak spots" });
  expect(within(warnings).getAllByRole("listitem")).toHaveLength(2);
  expect(warnings).toHaveTextContent("GOVERNANCE retention can be bypassed");
  expect(within(sheet).getByRole("button", { name: "Recover to a point in time…" })).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  await user.click(screen.getByRole("button", { name: "Open vault" }));
  sheet = await screen.findByRole("dialog", { name: "Backup store vault" });
  expect(sheet).toHaveTextContent("Immutability enforced by the storeYes");
  expect(sheet).toHaveTextContent("Immutable for (backup lock)Off");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  await user.click(screen.getByRole("button", { name: "Open coded" }));
  sheet = await screen.findByRole("dialog", { name: "Backup store coded" });
  const items = within(within(sheet).getByRole("list", { name: "Weak spots" })).getAllByRole(
    "listitem",
  );
  expect(items.map((li) => li.textContent)).toEqual([
    "Object lock is in GOVERNANCE mode, so a key with s3:BypassGovernanceRetention can lift it. Switch to COMPLIANCE.",
    "The bucket default retention (14 days) is shorter than the store immutability (30 days). Raise the default retention to at least 30 days.",
  ]);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  // 백업 풀 안 저장소: 버킷 보호·되돌리기는 없고 한계를 말한다.
  await user.click(screen.getByRole("button", { name: "Open local" }));
  sheet = await screen.findByRole("dialog", { name: "Backup store local" });
  expect(sheet).toHaveTextContent("protected only by Orbivisor locks");
  expect(within(sheet).queryByRole("button", { name: /Recover to a point/ })).toBeNull();
});

it("previews a recovery, asks for the store name and opens the task drawer", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  let current: BackupStore = OFFSITE;
  stores(() => [current]);
  const bodies: unknown[] = [];
  server.use(
    http.post(apiUrl(`/backup-stores/${OFFSITE.id}/actions/recover`), async ({ request }) => {
      const body = (await request.json()) as { before: number; dry_run?: boolean };
      bodies.push(body);
      const id = body.dry_run ? "t-preview" : "t-run";
      if (body.dry_run) {
        // 미리 보기 Task가 끝나 저장소에 할 일을 적었다.
        current = {
          ...OFFSITE,
          status: {
            ...OFFSITE.status,
            last_recover: {
              task: id,
              before: body.before,
              dry_run: true,
              started_at: now,
              finished_at: now,
              summary: {
                keys: 120,
                restore: 7,
                hide: 2,
                sample: [{ key: "snapshots/web/1.json", action: "restore" }],
                skipped_owned: 0,
                // 서버 새 칸(리뷰 1): 되살아날 백업과 없어질 백업
                ...{ backups_revived: ["web-1", "web-2"], backups_missing: ["web-9"] },
              },
            },
          },
        };
      }
      return HttpResponse.json(task(id, "backup-store-recover", OFFSITE.id), { status: 202 });
    }),
  );
  const opened: string[] = [];
  const release = setTaskOpener((id) => opened.push(id));
  renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open offsite" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup store offsite" });
  await user.click(within(sheet).getByRole("button", { name: "Recover to a point in time…" }));
  const dialog = await screen.findByRole("dialog", { name: "Recover offsite to a point in time" });
  const run = within(dialog).getByRole("button", { name: "Recover" });
  // 미리 보기 전에는 실행하지 못한다.
  expect(run).toBeDisabled();
  const when = within(dialog).getByLabelText(/^Recover to \(this browser's time zone, .+\)$/);
  await user.clear(when);
  await user.type(when, "2026-11-28T09:30");
  // 고른 시각을 시간대 이름과 UTC로도 보인다.
  expect(within(dialog).getByText(/ = 2026-11-2\d \d\d:\d\d UTC$/)).toBeVisible();
  await user.click(within(dialog).getByRole("button", { name: "Preview" }));
  expect(
    await within(dialog).findByText("Looks at 120 keys, brings back 7 old versions and hides 2."),
  ).toBeVisible();
  expect(within(dialog).getByRole("list", { name: "Example keys that change" })).toHaveTextContent(
    "restore snapshots/web/1.json",
  );
  expect(within(dialog).getByRole("list", { name: "2 backups come back" })).toHaveTextContent(
    "web-1web-2",
  );
  expect(
    within(dialog).getByRole("list", {
      name: "1 backup will be gone from the store (unlocked ones become failed)",
    }),
  ).toHaveTextContent("web-9");
  expect(bodies).toEqual([{ before: localSeconds("2026-11-28T09:30"), dry_run: true }]);
  await expectNoAxeViolations(dialog);
  await user.type(within(dialog).getByLabelText("Type offsite to confirm"), "offsite");
  await user.click(run);
  await waitFor(() => expect(opened).toEqual(["t-run"]));
  expect(bodies[1]).toEqual({ before: localSeconds("2026-11-28T09:30") });
  release();
});

it("asks for immutable days when creating a store and never lets a policy shrink", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  stores(() => [OFFSITE]);
  let created: unknown;
  let patch: unknown;
  server.use(
    http.post(apiUrl("/backup-stores"), async ({ request }) => {
      created = await request.json();
      return HttpResponse.json(
        {
          store: backupStore("st", 3, { status: { phase: "initializing" } }),
          task: task("t1", "backup-store-init", "st"),
        },
        { status: 201 },
      );
    }),
    http.patch(apiUrl(`/backup-stores/${OFFSITE.id}`), async ({ request }) => {
      patch = await request.json();
      return HttpResponse.json(OFFSITE);
    }),
  );
  renderPage(<BackupStoresPage />, { as: ADMIN });
  await user.click(await screen.findByRole("button", { name: "Create a backup store" }));
  await screen.findByRole("dialog", { name: "Create a backup store" });
  let dialog = await openPanel(user, "Name");
  await fillIn(user, "Name", "st", dialog);
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  dialog = await openPanel(user, "Backup lock");
  const days = within(dialog).getByLabelText("Immutable for (backup lock)");
  expect(within(dialog).getByText(/Lock policies can only grow/)).toBeVisible();
  await user.type(days, "30");
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await create(user);
  // 되돌릴 수 없는 정책이라 저장소 이름을 한 번 더 친다(새 저장소라 곧바로 잠길 백업은 없다).
  const confirm = await screen.findByRole("alertdialog", {
    name: "Put a 30-day lock policy on st?",
  });
  expect(confirm).toHaveTextContent("No existing backup is locked right away.");
  expect(created).toBeUndefined();
  await user.type(within(confirm).getByLabelText("Type st to confirm"), "st");
  await user.click(within(confirm).getByRole("button", { name: "Set policy" }));
  await waitFor(() =>
    expect(created).toMatchObject({ name: "st", spec: { immutability: { days: 30 } } }),
  );

  await user.click(await screen.findByRole("button", { name: "Open offsite" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup store offsite" });
  await user.click(within(sheet).getByRole("button", { name: "Settings" }));
  const settings = await screen.findByRole("dialog", { name: /Settings of offsite/ });
  const field = within(settings).getByLabelText("Immutable for (backup lock)");
  expect(field).toHaveValue(30);
  expect(field).toHaveAttribute("min", "30");
  await user.clear(field);
  await user.type(field, "20");
  await user.click(within(settings).getByRole("button", { name: "Save" }));
  expect(
    within(settings).getByText("It cannot be shorter than the current 30 days."),
  ).toBeVisible();
  await user.clear(field);
  await user.click(within(settings).getByRole("button", { name: "Save" }));
  expect(
    within(settings).getByText("The lock policy cannot be turned off (now 30 days)."),
  ).toBeVisible();
  expect(patch).toBeUndefined();
  await user.type(field, "45");
  await user.click(within(settings).getByRole("button", { name: "Save" }));
  const raise = await screen.findByRole("alertdialog", {
    name: "Put a 45-day lock policy on offsite?",
  });
  expect(patch).toBeUndefined();
  await user.type(within(raise).getByLabelText("Type offsite to confirm"), "offsite");
  await user.click(within(raise).getByRole("button", { name: "Set policy" }));
  await waitFor(() => expect(patch).toEqual({ immutability: { days: 45 } }));
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: /Settings of offsite/ })).toBeNull(),
  );
}, 20_000);

it("hides recovery and the immutability policy without backup.lock and shows a running recovery", async () => {
  const user = userEvent.setup();
  mockLists({ node: [NODE], "storage-pool": [pool("bk", { backups: true })] });
  const recovering = {
    ...OFFSITE,
    status: {
      ...OFFSITE.status,
      gc: { task: "t-r", phase: "sweep", marker_at: now, started_at: now, purpose: "recover" },
    },
  } as BackupStore;
  stores(() => [recovering]);
  // storage.config는 있고 backup.lock은 없다.
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read", "storage.config"],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  renderPage(<BackupStoresPage />, { as: { ...ADMIN, role: "operator" } });
  // 되돌리기도 GC 잠금을 빌려 쓰지만 "공간 정리"가 아니라 "되돌리는 중"이다.
  expect(await screen.findByText("Recovering to a point in time")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Open offsite" }));
  const sheet = await screen.findByRole("dialog", { name: "Backup store offsite" });
  expect(within(sheet).queryByRole("button", { name: /Recover to a point/ })).toBeNull();
  await user.click(within(sheet).getByRole("button", { name: "Settings" }));
  const settings = await screen.findByRole("dialog", { name: /Settings of offsite/ });
  expect(within(settings).queryByLabelText("Immutable for (backup lock)")).toBeNull();
});
