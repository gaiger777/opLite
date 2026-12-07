// 원격 범위(계획 90-4 — `ApiScopeProvider`) 안의 빠른 카드·작성기는 그 원격의 중계로 만든다(만들기 개편 CX-13): 경보 규칙
// 작성기 안 웹훅 카드, 지금 백업 카드 안 백업 풀 카드, 알림 대상 작성기.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { QuickTarget, TargetComposer } from "@/alerts/create/target";
import { ApiScopeProvider } from "@/api/scope";
import { create, openPanel } from "@/test/composer";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { BackupPoolCard } from "@/storage/create/BackupPoolCard";
import { loadStorageCreateStrings } from "@/storage/create/load";

const RELAY = "/remotes/west/api";

beforeAll(() => loadStorageCreateStrings());

function posts(path: string) {
  const local: unknown[] = [];
  const relayed: unknown[] = [];
  server.use(
    http.post(apiUrl(path), async ({ request }) => {
      local.push(await request.json());
      return HttpResponse.json({}, { status: 201 });
    }),
    http.post(apiUrl(RELAY + path), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      relayed.push(body);
      return HttpResponse.json({ id: "x", name: body.name, revision: 1 }, { status: 201 });
    }),
  );
  return { local, relayed };
}

const inScope = (element: React.ReactElement) =>
  renderPage(<ApiScopeProvider remote="west">{element}</ApiScopeProvider>);

it("makes the webhook card's target on the remote the rule is made on", async () => {
  const sent = posts("/notification-targets");
  const user = userEvent.setup();
  inScope(<QuickTarget taken={[]} onCreated={() => {}} />);
  const card = await screen.findByRole("form", { name: "New webhook target" });
  await user.type(within(card).getByLabelText("URL"), "https://hooks.example.com/x");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(sent.relayed).toHaveLength(1));
  expect(sent.local).toEqual([]);
});

it("makes the backup pool card's pool on the remote", async () => {
  const sent = posts("/storage-pools");
  const user = userEvent.setup();
  inScope(<BackupPoolCard taken={[]} onMade={() => {}} />);
  const card = await screen.findByRole("form", { name: "Create a backup pool" });
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(sent.relayed).toEqual([
      {
        name: "backups",
        spec: {
          backend: { kind: "dir", path: "/var/lib/orbivisor/backups" },
          nodes: [],
          backups: true,
        },
      },
    ]),
  );
  expect(sent.local).toEqual([]);
});

it("saves a notification target from the composer on the remote", async () => {
  const sent = posts("/notification-targets");
  const user = userEvent.setup();
  inScope(
    <TargetComposer target={null} taken={[]} onClose={() => {}} onDone={() => Promise.resolve()} />,
  );
  await screen.findByRole("button", { name: /^Name: webhook/ });
  // 이름은 자동, URL만 채운다
  const pop = await openPanel(user, "Send to");
  await user.type(within(pop).getByLabelText("URL"), "https://hooks.example.com/y");
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await create(user);
  await waitFor(() => expect(sent.relayed).toHaveLength(1));
  expect(sent.local).toEqual([]);
});
