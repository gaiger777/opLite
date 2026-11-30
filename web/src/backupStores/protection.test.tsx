import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { BackupStoresPage } from "@/backupStores/BackupStoresPage";
import { localSeconds } from "@/backupStores/StoreProtection";
import type { BackupStore } from "@/backupStores/stores";
import { setTaskOpener } from "@/tasks/center";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { backupStore, NODE, pool, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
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
  stores(() => [OFFSITE, strong, local]);
  const { container } = renderPage(<BackupStoresPage />);
  await user.click(await screen.findByRole("button", { name: "Open offsite" }));
  let sheet = await screen.findByRole("dialog", { name: "Backup store offsite" });
  expect(sheet).toHaveTextContent("Immutable for (backup lock)30 days");
  expect(sheet).toHaveTextContent("Immutability enforced by the storeNo");
  expect(sheet).toHaveTextContent("Bucket versioningOn");
  expect(sheet).toHaveTextContent("Object lock modeGOVERNANCE");
  expect(sheet).toHaveTextContent("Default retention14 days");
  const warnings = within(sheet).getByRole("list", { name: "Weak spots" });
  expect(within(warnings).getAllByRole("listitem")).toHaveLength(2);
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
  const when = within(dialog).getByLabelText("Recover to (this browser's time zone)");
  await user.clear(when);
  await user.type(when, "2026-11-28T09:30");
  await user.click(within(dialog).getByRole("button", { name: "Preview" }));
  expect(
    await within(dialog).findByText("Looks at 120 keys, brings back 7 old versions and hides 2."),
  ).toBeVisible();
  expect(within(dialog).getByRole("list", { name: "Example keys that change" })).toHaveTextContent(
    "restore snapshots/web/1.json",
  );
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
  const wizard = await screen.findByRole("dialog", { name: "Create a backup store" });
  await user.type(within(wizard).getByLabelText("Name"), "st");
  await user.click(within(wizard).getByRole("button", { name: "Next" }));
  await user.click(within(wizard).getByRole("button", { name: "Next" }));
  const days = within(wizard).getByLabelText("Immutable for (backup lock)");
  expect(within(wizard).getByText(/Lock policies can only grow/)).toBeVisible();
  await user.type(days, "30");
  await user.click(within(wizard).getByRole("button", { name: "Create" }));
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
  await waitFor(() => expect(patch).toEqual({ immutability: { days: 45 } }));
});
