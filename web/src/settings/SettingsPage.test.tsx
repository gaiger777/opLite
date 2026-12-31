import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { QueryClient } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";

import { SETTINGS_KEY, SUBSCRIPTION_KEY } from "@/api/live";
import { closeHelp, openHelp } from "@/help/help";
import { HelpPanel } from "@/help/HelpPanel";
import { SettingsLayout } from "@/settings/SettingsLayout";
import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

// 아직 저장한 적 없는 설정: 서버가 기본값을 revision 0으로 돌려준다.
const DEFAULT = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 0,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const ACTIVE = {
  state: "active",
  id: "sub-1",
  customer: "Example Corp",
  level: "premium",
  nodes: 4,
  used_nodes: 3,
  expires_at: 4102444800,
};

const VIEWER = { ...ADMIN, role: "viewer" } as const;

/** 처음 설정 도우미가 읽는 목록(기본: 모두 비었다) */
function lists({
  targets = [],
  ...rest
}: Parameters<typeof mockLists>[0] & { targets?: object[] } = {}) {
  mockLists(rest);
  server.use(
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({ revision: 1, items: targets }),
    ),
  );
}

beforeEach(() => lists());

const card = (name: string) => screen.findByRole("region", { name });
const bar = () => screen.getByRole("region", { name: "Save changes" });
const saveAll = () => userEvent.click(within(bar()).getByRole("button", { name: "Save" }));

it("saves a changed update channel from the save bar with the revision it read", async () => {
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { updates: { channel: string } };
      sent.push({ ifMatch: request.headers.get("If-Match"), body });
      return HttpResponse.json({ ...DEFAULT, revision: 12, spec: { updates: body.updates } });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  const stable = within(updates).getByRole("radio", { name: /^Stable/ });
  expect(stable).toBeChecked();
  // 기본값 배지
  expect(within(updates).getByText("Default")).toBeInTheDocument();
  // 바뀐 것이 없으면 저장 막대도 없다.
  expect(screen.queryByRole("region", { name: "Save changes" })).not.toBeInTheDocument();
  await userEvent.click(within(updates).getByRole("radio", { name: /^Testing/ }));
  expect(bar()).toHaveTextContent("1 change — Update channel");
  expect(within(updates).getByText("Not saved")).toBeInTheDocument();
  await saveAll();
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(sent).toEqual([{ ifMatch: "0", body: { updates: { channel: "testing" } } }]);
  // 응답을 바로 보여 주고 막대는 사라진다.
  expect(within(updates).getByRole("radio", { name: /^Testing/ })).toBeChecked();
  expect(screen.queryByRole("region", { name: "Save changes" })).not.toBeInTheDocument();
  expect(within(updates).queryByText("Not saved")).not.toBeInTheDocument();
});

it("keeps newer settings that arrived while saving", async () => {
  const page: { queryClient?: QueryClient } = {};
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), () => {
      // 응답 전에 watch가 더 새 설정(다른 admin이 stable로 되돌림)을 넣었다.
      page.queryClient!.setQueryData(SETTINGS_KEY, { ...DEFAULT, revision: 20 });
      return HttpResponse.json({
        ...DEFAULT,
        revision: 12,
        spec: { updates: { channel: "testing" } },
      });
    }),
  );
  page.queryClient = renderPage(<SettingsPage />, { path: "/settings/updates" }).queryClient;
  const updates = await card("Updates");
  await userEvent.click(within(updates).getByRole("radio", { name: /^Testing/ }));
  await saveAll();
  await vi.waitFor(() =>
    expect(within(updates).getByRole("radio", { name: /^Stable/ })).toBeChecked(),
  );
  expect(page.queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({ revision: 20 });
});

it("says on the card and the bar why the settings could not be saved", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json({ code: "revision_mismatch", message: "stale" }, { status: 412 }),
    ),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  await userEvent.click(within(updates).getByRole("radio", { name: /^Testing/ }));
  await saveAll();
  expect(await within(updates).findByRole("alert")).toHaveTextContent(
    "Someone else changed it first. Reload and try again.",
  );
  expect(within(bar()).getByRole("alert")).toHaveTextContent(
    "Could not save: Updates. See the error on the card.",
  );
  // 고친 값은 남아 다시 저장할 수 있다.
  expect(bar()).toHaveTextContent("1 change — Update channel");
});

it("asks before leaving the page with unsaved changes (review C5)", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  const { router } = renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  await userEvent.click(within(updates).getByRole("radio", { name: /^Testing/ }));
  expect(bar()).toHaveTextContent("1 change — Update channel");
  // 같은 화면 안(카드로 가기)은 묻지 않는다
  await act(() => router.navigate("/settings/updates#card-updates"));
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  // 다른 화면으로 가려면 묻는다 — 남으면 고친 값이 그대로
  await act(() => router.navigate("/settings/notifications"));
  const ask = await screen.findByRole("alertdialog", { name: "1 unsaved change" });
  expect(ask).toHaveTextContent("Update channel");
  await userEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(router.state.location.pathname).toBe("/settings/updates");
  expect(bar()).toHaveTextContent("1 change");
  // 버리고 떠나기
  await act(() => router.navigate("/settings/notifications"));
  const again = await screen.findByRole("alertdialog", { name: "1 unsaved change" });
  await userEvent.click(within(again).getByRole("button", { name: "Discard and leave" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings/notifications"));
});

it("saves the changed cards in order and shows which one failed", async () => {
  const sent: { ifMatch: string | null; body: Record<string, unknown> }[] = [];
  let current: { revision: number; spec: Record<string, unknown> } = { ...DEFAULT };
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json({ ...DEFAULT, ...current })),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as Record<string, unknown>;
      sent.push({ ifMatch: request.headers.get("If-Match"), body });
      if ("voters" in body) {
        return HttpResponse.json(
          { code: "cluster_upgrading", message: "node-b does not support voter limits" },
          { status: 409 },
        );
      }
      current = { revision: current.revision + 1, spec: { ...current.spec, ...body } };
      return HttpResponse.json({ ...DEFAULT, ...current });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  // 화면 아래 카드부터 고쳐도 저장은 위에서 아래 차례다.
  const quorum = await card("Cluster quorum");
  await userEvent.click(within(quorum).getByRole("radio", { name: "5" }));
  const ha = await card("High availability");
  const row = ha.querySelector<HTMLElement>('[data-setting="shutdown"]')!;
  await userEvent.click(
    within(row).getByRole("button", { name: "Change HA VMs on host shutdown" }),
  );
  await userEvent.selectOptions(within(row).getByLabelText("HA VMs on host shutdown"), "migrate");
  expect(bar()).toHaveTextContent(/^2 changes/);
  await saveAll();
  expect(await within(quorum).findByRole("alert")).toHaveTextContent(
    "The cluster is being upgraded: node-b does not support voter limits",
  );
  // 카드마다 PATCH 하나, 앞 저장의 revision을 이어 쓴다.
  expect(sent).toEqual([
    { ifMatch: "0", body: { shutdown_policy: "migrate" } },
    { ifMatch: "1", body: { voters: 5 } },
  ]);
  expect(within(bar()).getByRole("alert")).toHaveTextContent(
    "Could not save: Cluster quorum. See the error on the card. High availability saved.",
  );
  expect(bar()).toHaveTextContent("1 change — Voting members");
  expect(within(ha).queryByText("Not saved")).not.toBeInTheDocument();
  expect(within(quorum).getByText("Not saved")).toBeInTheDocument();
});

it("reverts every changed card from the save bar", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  const row = ha.querySelector<HTMLElement>('[data-setting="shutdown"]')!;
  await userEvent.click(
    within(row).getByRole("button", { name: "Change HA VMs on host shutdown" }),
  );
  await userEvent.selectOptions(within(row).getByLabelText("HA VMs on host shutdown"), "migrate");
  const quorum = await card("Cluster quorum");
  await userEvent.click(within(quorum).getByRole("radio", { name: "5" }));
  expect(bar()).toHaveTextContent("2 changes");
  await userEvent.click(within(bar()).getByRole("button", { name: "Revert" }));
  expect(within(quorum).getByRole("radio", { name: "3" })).toBeChecked();
  expect(row).toHaveTextContent("Conditional");
  expect(screen.queryByRole("region", { name: "Save changes" })).not.toBeInTheDocument();
});

it("shows the settings read-only to everyone but admins", async () => {
  server.use(
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({ ...DEFAULT, revision: 3, spec: { updates: { channel: "testing" } } }),
    ),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates", as: VIEWER });
  const updates = await card("Updates");
  expect(within(updates).getByRole("radio", { name: /^Testing/ })).toBeChecked();
  expect(within(updates).getByRole("radio", { name: /^Testing/ })).toBeDisabled();
  expect(screen.queryByRole("button", { name: /^Change / })).not.toBeInTheDocument();
  // 업그레이드 카드는 계획만 볼 수 있다(시작 단추 없음)
  expect(await card("Cluster upgrade")).toBeInTheDocument();
  expect(screen.getByText("Only administrators can change the settings.")).toBeInTheDocument();
  // 도우미는 바꿀 수 있는 사람에게만
  expect(screen.queryByRole("region", { name: "Setup guide" })).not.toBeInTheDocument();
});

it("lets admins pick enterprise only with an active subscription", async () => {
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/subscription"), () => HttpResponse.json({ ...ACTIVE, state: "expired" })),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { updates: { channel: string } };
      sent.push(body);
      return HttpResponse.json({ ...DEFAULT, revision: 2, spec: { updates: body.updates } });
    }),
  );
  const { unmount, queryClient } = renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  await vi.waitFor(() => expect(queryClient.getQueryData(SUBSCRIPTION_KEY)).toBeDefined());
  expect(within(updates).getByRole("radio", { name: /^Enterprise/ })).toBeDisabled();
  expect(
    within(updates).getByRole("radiogroup", { name: "Update channel" }),
  ).toHaveAccessibleDescription(/Enterprise needs an active subscription key\./);
  unmount();
  server.use(http.get(apiUrl("/subscription"), () => HttpResponse.json(ACTIVE)));
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  // 구독을 읽으면 enterprise를 고를 수 있다.
  const again = await card("Updates");
  const enterprise = within(again).getByRole("radio", { name: /^Enterprise/ });
  await vi.waitFor(() => expect(enterprise).toBeEnabled());
  await userEvent.click(enterprise);
  await saveAll();
  await vi.waitFor(() => expect(sent).toEqual([{ updates: { channel: "enterprise" } }]));
});

it("explains when the enterprise channel needs a subscription", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json(
        { code: "subscription_required", message: "an active subscription is required" },
        { status: 400 },
      ),
    ),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  const enterprise = within(updates).getByRole("radio", { name: /^Enterprise/ });
  await vi.waitFor(() => expect(enterprise).toBeEnabled());
  await userEvent.click(enterprise);
  await saveAll();
  expect(await within(updates).findByRole("alert")).toHaveTextContent(
    "An active subscription is required for the enterprise channel.",
  );
});

it("says when another settings change is in progress", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json(
        { code: "busy", message: "the settings are being changed; try again" },
        { status: 409 },
      ),
    ),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const updates = await card("Updates");
  await userEvent.click(within(updates).getByRole("radio", { name: /^Testing/ }));
  await saveAll();
  expect(await within(updates).findByRole("alert")).toHaveTextContent(
    "Another settings change is in progress. Try again.",
  );
});

const REPORT = {
  schema: 1,
  id: "00000000-0000-0000-0000-000000000000",
  sent_at: 1767225600,
  versions: { "0.9.0": 2 },
  nodes: { total: 2, witness: 0 },
  arch: { x86_64: 2 },
  hypervisor: { kvm: 2 },
  cpus: 16,
  memory_gib: 64,
  vms: { total: 3, running: 2, ha: 1 },
  pools: { dir: 1 },
  networks: { bridge: 1 },
  security_groups: 0,
  backup_jobs: 0,
  imports: {},
  subscription: "premium",
};

it("shows the report before turning telemetry on and turns it on when saved", async () => {
  const patches: unknown[] = [];
  let previews = 0;
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/telemetry/preview"), () => {
      previews += 1;
      return HttpResponse.json(REPORT);
    }),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { telemetry: { enabled: boolean } };
      patches.push({ ifMatch: request.headers.get("If-Match"), body });
      return HttpResponse.json({
        ...DEFAULT,
        revision: 5,
        spec: { ...DEFAULT.spec, telemetry: body.telemetry },
        status: { telemetry: { id: "0a1b2c3d-0000-4000-8000-000000000001" } },
      });
    }),
  );
  renderPage(<SettingsPage />);
  const general = await card("General");
  expect(within(general).getByText("Off")).toBeInTheDocument();
  expect(
    within(general).getByText("Not set (the build's default address is used if it has one)"),
  ).toBeInTheDocument();
  expect(within(general).getByText("Never")).toBeInTheDocument();
  const toggle = within(general).getByRole("switch", { name: "Send usage reports" });
  // 처음에는 취소한다: 켜지 않는다.
  await userEvent.click(toggle);
  let dialog = await screen.findByRole("dialog", { name: "Turn on telemetry" });
  expect(dialog).toHaveTextContent('"memory_gib": 64');
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(toggle).not.toBeChecked();
  expect(screen.queryByRole("region", { name: "Save changes" })).not.toBeInTheDocument();
  await userEvent.click(toggle);
  dialog = await screen.findByRole("dialog", { name: "Turn on telemetry" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  // 확인은 고친 값일 뿐 — 저장해야 켜진다.
  expect(patches).toEqual([]);
  expect(toggle).toBeChecked();
  expect(within(general).getByText(/Turns on when you save\./)).toBeInTheDocument();
  await saveAll();
  await vi.waitFor(() =>
    expect(patches).toEqual([{ ifMatch: "0", body: { telemetry: { enabled: true } } }]),
  );
  expect(previews).toBe(2);
  expect(await within(general).findByText("On")).toBeInTheDocument();
  expect(within(general).getByText("0a1b2c3d-0000-4000-8000-000000000001")).toBeInTheDocument();
});

it("turns telemetry off, sets the endpoint and makes a new report id", async () => {
  const sent: unknown[] = [];
  let settings = {
    ...DEFAULT,
    revision: 4,
    spec: { ...DEFAULT.spec, telemetry: { enabled: true, endpoint: "https://t.example/r" } },
    status: {
      telemetry: {
        id: "0a1b2c3d-0000-4000-8000-000000000001",
        last_sent_at: 1767225600,
        last_error: "HTTP 503",
      },
    },
  };
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as {
        telemetry: { enabled?: boolean; endpoint?: string };
      };
      sent.push(body);
      settings = {
        ...settings,
        revision: settings.revision + 1,
        spec: { ...settings.spec, telemetry: { ...settings.spec.telemetry, ...body.telemetry } },
      };
      return HttpResponse.json(settings);
    }),
    http.post(apiUrl("/telemetry/reset-id"), () => {
      sent.push("reset-id");
      settings = {
        ...settings,
        revision: settings.revision + 1,
        status: {
          telemetry: { ...settings.status.telemetry, id: "0a1b2c3d-0000-4000-8000-000000000002" },
        },
      };
      return HttpResponse.json(settings);
    }),
  );
  renderPage(<SettingsPage />);
  const general = await card("General");
  expect(within(general).getByText("On")).toBeInTheDocument();
  expect(within(general).getByText("https://t.example/r")).toBeInTheDocument();
  expect(within(general).getByText("HTTP 503")).toBeInTheDocument();
  expect(within(general).queryByText("Never")).not.toBeInTheDocument();
  // 보고 ID 새로 만들기는 설정 값이 아니라 동작이라 바로 한다.
  await userEvent.click(within(general).getByRole("button", { name: "New report ID" }));
  expect(
    await within(general).findByText("0a1b2c3d-0000-4000-8000-000000000002"),
  ).toBeInTheDocument();
  await userEvent.click(within(general).getByRole("switch", { name: "Send usage reports" }));
  await userEvent.click(within(general).getByRole("button", { name: "Change Report address" }));
  const endpoint = within(general).getByLabelText("Report address");
  expect(endpoint).toHaveValue("https://t.example/r");
  await userEvent.clear(endpoint);
  expect(bar()).toHaveTextContent("2 changes — Send usage reports, Report address");
  await saveAll();
  await vi.waitFor(() => expect(within(general).getByText("Off")).toBeInTheDocument());
  expect(
    within(general).getByText("Not set (the build's default address is used if it has one)"),
  ).toBeInTheDocument();
  // 한 카드의 두 줄은 PATCH 하나다.
  expect(sent).toEqual(["reset-id", { telemetry: { enabled: false, endpoint: "" } }]);
});

it("says when telemetry needs an endpoint", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/telemetry/preview"), () => HttpResponse.json(REPORT)),
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json(
        { code: "telemetry_endpoint_required", message: "set telemetry.endpoint" },
        { status: 400 },
      ),
    ),
  );
  renderPage(<SettingsPage />);
  const general = await card("General");
  await userEvent.click(within(general).getByRole("switch", { name: "Send usage reports" }));
  const dialog = await screen.findByRole("dialog", { name: "Turn on telemetry" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
  await saveAll();
  expect(await within(general).findByRole("alert")).toHaveTextContent(
    "Set a telemetry endpoint first. This build has no default endpoint.",
  );
});

it("shows telemetry read-only to everyone but admins", async () => {
  server.use(
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({
        ...DEFAULT,
        spec: { ...DEFAULT.spec, telemetry: { enabled: true } },
        status: { telemetry: { id: "0a1b2c3d-0000-4000-8000-000000000001" } },
      }),
    ),
  );
  renderPage(<SettingsPage />, { as: { ...ADMIN, role: "operator" } });
  const general = await card("General");
  expect(within(general).getByText("On")).toBeInTheDocument();
  expect(within(general).queryByLabelText("Report address")).not.toBeInTheDocument();
  expect(within(general).getByRole("switch", { name: "Send usage reports" })).toBeDisabled();
  // 도움말 ⓘ와 스위치 말고는 단추가 없다.
  expect(
    within(general)
      .queryAllByRole("button")
      .filter((b) => !b.hasAttribute("data-info-button")),
  ).toHaveLength(0);
});

it("sends the endpoint typed with turning telemetry on", async () => {
  const patches: unknown[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/telemetry/preview"), () => HttpResponse.json(REPORT)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { telemetry: object };
      patches.push(body);
      return HttpResponse.json({
        ...DEFAULT,
        revision: 5,
        spec: { ...DEFAULT.spec, telemetry: body.telemetry },
      });
    }),
  );
  renderPage(<SettingsPage />);
  const general = await card("General");
  await userEvent.click(within(general).getByRole("button", { name: "Change Report address" }));
  await userEvent.type(within(general).getByLabelText("Report address"), " https://t.example/r ");
  await userEvent.click(within(general).getByRole("switch", { name: "Send usage reports" }));
  const dialog = await screen.findByRole("dialog", { name: "Turn on telemetry" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
  await saveAll();
  await vi.waitFor(() =>
    expect(patches).toEqual([{ telemetry: { enabled: true, endpoint: "https://t.example/r" } }]),
  );
  expect(await within(general).findByText("https://t.example/r")).toBeInTheDocument();
});

it("says why the telemetry report could not be shown", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/telemetry/preview"), () =>
      HttpResponse.json({ code: "forbidden", message: "admin only" }, { status: 403 }),
    ),
  );
  renderPage(<SettingsPage />);
  const general = await card("General");
  await userEvent.click(within(general).getByRole("switch", { name: "Send usage reports" }));
  expect(await within(general).findByRole("alert")).toHaveTextContent(
    "You do not have permission to do this.",
  );
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("changes the shutdown policy and shows the default when none is saved", async () => {
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { shutdown_policy: string };
      sent.push(body);
      return HttpResponse.json({
        ...DEFAULT,
        revision: 4,
        spec: { ...DEFAULT.spec, shutdown_policy: body.shutdown_policy },
      });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  const row = ha.querySelector<HTMLElement>('[data-setting="shutdown"]')!;
  // 기본(conditional)은 저장하지 않으므로 없으면 기본이다.
  expect(row).toHaveTextContent("Conditional");
  expect(within(row).getByText("Default")).toBeInTheDocument();
  const change = within(row).getByRole("button", { name: "Change HA VMs on host shutdown" });
  expect(change).toHaveAttribute("aria-expanded", "false");
  await userEvent.click(change);
  const policy = within(row).getByLabelText("HA VMs on host shutdown");
  expect(policy).toHaveValue("conditional");
  expect(policy).toHaveAccessibleDescription(
    /^On reboot, pause \(start again on the same node when it returns\); on power off, start on another node\./,
  );
  await userEvent.selectOptions(policy, "migrate");
  expect(row).toHaveTextContent("Move first");
  await saveAll();
  await vi.waitFor(() => expect(sent).toEqual([{ shutdown_policy: "migrate" }]));
  // 응답을 바로 보여 주고 접는다.
  await vi.waitFor(() =>
    expect(screen.queryByRole("region", { name: "Save changes" })).not.toBeInTheDocument(),
  );
  expect(row).toHaveTextContent("Move first");
  expect(within(row).queryByText("Default")).not.toBeInTheDocument();
});

it("says the cluster is upgrading when old nodes do not know shutdown policies", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node n2 does not support ha-placement yet" },
        { status: 409 },
      ),
    ),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  await userEvent.click(within(ha).getByRole("button", { name: "Change HA VMs on host shutdown" }));
  await userEvent.selectOptions(within(ha).getByLabelText("HA VMs on host shutdown"), "freeze");
  await saveAll();
  expect(await within(ha).findByRole("alert")).toHaveTextContent(
    "The cluster is being upgraded: node n2 does not support ha-placement yet",
  );
});

it("reserves HA capacity, sets the concurrent starts and refuses bad input", async () => {
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as {
        ha_reserve: { nodes: number };
        ha_start_concurrency: number;
      };
      sent.push(body);
      return HttpResponse.json({
        ...DEFAULT,
        revision: 5,
        spec: {
          ...DEFAULT.spec,
          ha_reserve: body.ha_reserve,
          ha_start_concurrency: body.ha_start_concurrency,
        },
      });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  // 저장하지 않은 기본: 예약 없음, 동시 시작 4
  const reserveRow = ha.querySelector<HTMLElement>('[data-setting="haReserve"]')!;
  expect(reserveRow).toHaveTextContent("None");
  await userEvent.click(
    within(ha).getByRole("button", { name: "Change Capacity reserved for HA recovery" }),
  );
  await userEvent.click(
    within(ha).getByRole("button", {
      name: "Change VMs started at once per node during recovery",
    }),
  );
  const reserve = within(ha).getByLabelText("Capacity reserved for HA recovery");
  expect(reserve).toHaveValue("none");
  const concurrency = within(ha).getByLabelText("VMs started at once per node during recovery");
  expect(concurrency).toHaveValue(4);
  await userEvent.selectOptions(reserve, "nodes");
  // 노드 1대분은 권장
  expect(within(reserveRow).getByText("Recommended")).toBeInTheDocument();
  const nodes = within(ha).getByLabelText("Nodes (1–8)");
  await userEvent.clear(nodes);
  await userEvent.type(nodes, "9");
  await userEvent.clear(concurrency);
  await userEvent.type(concurrency, "0");
  await saveAll();
  expect(within(ha).getByText("From 1 to 8.")).toBeInTheDocument();
  expect(within(ha).getByText("From 1 to 32.")).toBeInTheDocument();
  expect(within(bar()).getByRole("alert")).toHaveTextContent(
    "Fix the input before saving: High availability",
  );
  expect(sent).toEqual([]);
  await userEvent.clear(nodes);
  await userEvent.type(nodes, "1");
  await userEvent.clear(concurrency);
  await userEvent.type(concurrency, "8");
  await saveAll();
  await vi.waitFor(() =>
    expect(sent).toEqual([{ ha_reserve: { nodes: 1 }, ha_start_concurrency: 8 }]),
  );
  await vi.waitFor(() => expect(reserveRow).toHaveTextContent("1 node's worth"));
});

// 계획 117 남은 일: 플랩 설정 칸 — 없으면 기본(10분에 3번), 범위 밖은 막고, 세 칸을 모두 보낸다.
it("sets unstable node detection and refuses bad input", async () => {
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { ha_flap: unknown };
      sent.push(body);
      return HttpResponse.json({
        ...DEFAULT,
        revision: 5,
        spec: { ...DEFAULT.spec, ha_flap: body.ha_flap },
      });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  const row = ha.querySelector<HTMLElement>('[data-setting="haFlap"]')!;
  expect(row).toHaveTextContent("3 times in 10 min");
  expect(within(row).getByText("Default")).toBeInTheDocument();
  await userEvent.click(within(ha).getByRole("button", { name: "Change Unstable node detection" }));
  const minutes = within(ha).getByLabelText("Time (minutes, 1–1440)");
  const count = within(ha).getByLabelText("Drops (2–20)");
  expect(minutes).toHaveValue(10);
  expect(count).toHaveValue(3);
  await userEvent.clear(count);
  await userEvent.type(count, "1");
  await userEvent.clear(minutes);
  await userEvent.type(minutes, "0");
  await saveAll();
  expect(within(ha).getByText("From 2 to 20.")).toBeInTheDocument();
  expect(within(ha).getByText("From 1 to 1440 minutes.")).toBeInTheDocument();
  expect(sent).toEqual([]);
  await userEvent.clear(count);
  await userEvent.type(count, "5");
  await userEvent.clear(minutes);
  await userEvent.type(minutes, "30");
  await userEvent.click(
    within(ha).getByLabelText("Live-migrate running HA VMs off an unstable node early"),
  );
  await saveAll();
  await vi.waitFor(() =>
    expect(sent).toEqual([{ ha_flap: { count: 5, window_secs: 1800, premigrate: true } }]),
  );
  await vi.waitFor(() => expect(row).toHaveTextContent("5 times in 30 min · moves HA VMs early"));
  expect(row).toHaveAttribute("data-setting-changed");
});

it("clears the HA capacity reserve with none and sends only that", async () => {
  const sent: unknown[] = [];
  const saved = { ...DEFAULT, spec: { ...DEFAULT.spec, ha_reserve: { percent: 25 } } };
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(saved)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ ...DEFAULT, revision: 6 });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  expect(ha.querySelector('[data-setting="haReserve"]')).toHaveTextContent("25% of memory");
  await userEvent.click(
    within(ha).getByRole("button", { name: "Change Capacity reserved for HA recovery" }),
  );
  expect(within(ha).getByLabelText("Percent (1–90)")).toHaveValue(25);
  await userEvent.selectOptions(
    within(ha).getByLabelText("Capacity reserved for HA recovery"),
    "none",
  );
  await saveAll();
  await vi.waitFor(() => expect(sent).toEqual([{ ha_reserve: "none" }]));
});

it("finds a setting by name or old name and goes to its row", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  // 장(계획 110-9)마다 같은 화면 — 다른 장의 줄이면 그 장으로 가서 연다
  const { router } = renderPage(<SettingsPage />, { path: "/settings/*", url: "/settings" });
  await card("General");
  const search = screen.getByRole("combobox", { name: "Find a setting" });
  // `/` 단축키가 포커스를 주는 목록 찾기 칸이다.
  expect(search).toHaveAttribute("data-list-search");
  // 영어 낱말은 앞부터 맞춘다("HA"가 "channel"에 걸리지 않는다).
  await userEvent.type(search, "ha");
  expect(screen.queryByRole("option", { name: /Update channel/ })).not.toBeInTheDocument();
  await userEvent.clear(search);
  // 계획 77 카드 이름(HA 용량)으로도 찾는다.
  await userEvent.type(search, "HA capacity");
  const results = screen.getByRole("listbox", { name: "Matching settings" });
  expect(
    within(results)
      .getAllByRole("option")
      .map((o) => o.firstChild?.textContent),
  ).toEqual(["Capacity reserved for HA recovery", "VMs started at once per node during recovery"]);
  await userEvent.keyboard("{ArrowDown}{Enter}");
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings/ha"));
  const row = await waitFor(() => {
    const el = document.querySelector('[data-setting="haConcurrency"]');
    expect(el).toHaveAttribute("data-found");
    return el!;
  });
  expect(row.contains(document.activeElement)).toBe(true);
  expect(search).toHaveValue("");
  await userEvent.type(search, "zzz");
  expect(screen.getByText("No setting matches.")).toBeInTheDocument();
  await userEvent.clear(search);
  // 다른 설정 화면도 찾는다.
  await userEvent.type(search, "smtp");
  await userEvent.click(screen.getByRole("option", { name: /Notification targets/ }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings/notifications"));
});

it("judges the setup guide from the lists and opens the next step in wizard mode", async () => {
  lists({
    node: [{ spec: { address: "10.0.0.1" }, status: { arch: "x86_64" } } as never],
    "storage-pool": [{ name: "local" }],
  });
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  renderPage(<SettingsPage />, { path: "/settings" });
  const guide = await screen.findByRole("region", { name: "Setup guide" });
  // 늘 끝난 단계(클러스터 이름·관리 네트워크)는 빼고 4단계(리뷰 1 중요 3)
  expect(within(guide).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "1");
  expect(guide).toHaveTextContent("1 / 4");
  // 끝난 단계는 "시작" 없이 체크 줄 하나로 접힌다.
  expect(within(guide).queryByRole("link", { name: "Start Storage pool" })).not.toBeInTheDocument();
  expect(guide.querySelector("[data-done-steps]")).toHaveTextContent("Storage pool");
  expect(within(guide).getByRole("link", { name: "Start VM network" })).toHaveAttribute(
    "href",
    "/networks?create=1&setup=network",
  );
  expect(
    within(guide).getByRole("link", { name: "Start Backup store and schedule" }),
  ).toHaveAttribute("href", "/backup-jobs?create=1&setup=backup");
  expect(within(guide).getByRole("link", { name: "Start Notification targets" })).toHaveAttribute(
    "href",
    "/settings/notifications?create=1&setup=notify",
  );
  await expectNoAxeViolations(document.body, { disable: ["region"] });
  // 숨기면 이 사용자에게 기억하고, 머리의 단추로 다시 본다.
  await userEvent.click(within(guide).getByRole("button", { name: "Hide" }));
  expect(screen.queryByRole("region", { name: "Setup guide" })).not.toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.settings.setupGuide`)).toBe("hidden");
  await userEvent.click(screen.getByRole("button", { name: "Setup guide" }));
  expect(await screen.findByRole("region", { name: "Setup guide" })).toBeInTheDocument();
  expect(localStorage.getItem(`opl.${ADMIN.user}.settings.setupGuide`)).toBe("shown");
});

it("hides the finished setup guide until it is asked for again", async () => {
  lists({
    node: [{ spec: { address: "10.0.0.1" }, status: { arch: "x86_64" } } as never],
    "storage-pool": [{ name: "local" }],
    network: [{ name: "lan" }],
    "backup-job": [{ name: "nightly" }],
    targets: [{ id: "t1", name: "ops" }],
  });
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings" });
  await card("General");
  await screen.findByRole("button", { name: "Setup guide" });
  expect(screen.queryByRole("region", { name: "Setup guide" })).not.toBeInTheDocument();
  unmount();
  // 팔레트 "처음 설정 도우미 다시 보기"
  renderPage(<SettingsPage />, { path: "/settings", url: "/settings?guide=1" });
  const guide = await screen.findByRole("region", { name: "Setup guide" });
  expect(guide).toHaveTextContent("Setup is complete.");
});

// 2026-12-02 사용자: 목차에는 제 화면이 있는 것만 — 업데이트·고가용성·CPU·모니터링 연동은 "일반" 화면 안의 구획이다
it("lists only real screens in the table of contents", async () => {
  renderPage(<SettingsLayout />, { path: "/settings" });
  const toc = await screen.findByRole("navigation", { name: "Settings contents" });
  const links = within(toc).getAllByRole("link");
  expect(links.map((l) => [l.textContent, l.getAttribute("href")])).toEqual([
    ["General", "/settings"],
    ["Updates", "/settings/updates"],
    ["High availability", "/settings/ha"],
    ["State backup", "/settings/state-backup"],
    ["Resources & CPU", "/settings/resources"],
    ["License", "/settings/license"],
    ["Notification targets", "/settings/notifications"],
    ["AI assistant", "/settings/ai"],
    ["Sign-in & two-factor", "/settings/security"],
    ["Lockdown, trust & audit", "/settings/hardening"],
    ["Certificates", "/settings/certificates"],
    ["Key providers", "/settings/key-providers"],
    ["Security check", "/security"],
  ]);
  expect(within(toc).getByRole("link", { name: "General" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  // 묶음 이름은 남는다(항목이 하나여도)
  expect(toc).toHaveTextContent("Cluster");
  expect(toc).toHaveTextContent("Connections");
  await expectNoAxeViolations(toc);
});

it("marks the current screen, and lists no settings for users who are not administrators", async () => {
  const admin = renderPage(<SettingsLayout />, { path: "/settings/certificates" });
  const toc = await screen.findByRole("navigation", { name: "Settings contents" });
  await waitFor(() =>
    expect(within(toc).getByRole("link", { name: "Certificates" })).toHaveAttribute(
      "aria-current",
      "page",
    ),
  );
  expect(within(toc).getByRole("link", { name: "General" })).not.toHaveAttribute("aria-current");
  admin.unmount();
  // 설정은 관리자 전용이다(사용자 2026-12-31) — 주소로 열면 셸이 권한 없음을 보이고 목차도 비어 있다
  renderPage(<SettingsLayout />, { path: "/settings/certificates", as: VIEWER });
  const empty = await screen.findByRole("navigation", { name: "Settings contents" });
  expect(within(empty).queryAllByRole("link")).toEqual([]);
});

// 계획 85-7: 1920 넘는 창에서는 본문 880px 오른쪽에 도움말 칸 — 고른 줄의 설명, ⓘ 도움말은 떠 있는 패널 대신 그 자리에
it("shows the chosen row and the help in a column beside the settings on very wide screens", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    ...original(query),
    matches: query === "(min-width: 120rem)",
  })) as typeof window.matchMedia;
  try {
    const user = userEvent.setup();
    renderPage(
      <>
        <SettingsLayout />
        <HelpPanel />
      </>,
      { path: "/settings" },
    );
    const help = await screen.findByRole("complementary", { name: "Settings help" });
    expect(help).toHaveTextContent("Choose a setting to see what it does here.");
    // 레이아웃만 그렸다(본문 없음) — 줄 하나를 꾸며 고른다
    const body = document.querySelector<HTMLElement>("[data-settings-body]")!;
    const row = document.createElement("div");
    row.dataset.setting = "x";
    for (const [attr, text] of [
      ["settingName", "Update channel"],
      ["settingDescription", "Where updates come from."],
    ] as const) {
      const span = document.createElement("span");
      span.dataset[attr] = "";
      span.textContent = text;
      row.append(span);
    }
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "Change";
    row.append(button);
    body.append(row);
    await user.click(within(body).getByRole("button", { name: "Change" }));
    expect(help).toHaveTextContent("Update channel");
    expect(help).toHaveTextContent("Where updates come from.");
    // ⓘ 도움말은 이 칸에(떠 있는 패널은 열리지 않는다)
    act(() => openHelp({ topic: "settings.channel", label: "Update channel help" }));
    expect(
      await within(help).findByRole("heading", { name: "Update channel help" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).toBeNull();
    await user.click(within(help).getByRole("button", { name: "Close help" }));
    expect(help).not.toHaveTextContent("Update channel help");
  } finally {
    window.matchMedia = original;
    closeHelp();
  }
});

it("still scrolls to a section from an old deep link (/settings#card-updates)", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  const scrolled: string[] = [];
  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function () {
    scrolled.push(this.id);
  };
  try {
    renderPage(<SettingsPage />, {
      path: "/settings/*",
      url: "/settings#card-updates",
    });
    await card("Updates");
    await waitFor(() => expect(scrolled).toContain("card-updates"));
  } finally {
    Element.prototype.scrollIntoView = original;
  }
});

// 계획 110-9(설계 D6): 장마다 짧은 화면, 기본값과 다른 줄에 "바꿈", "바꾼 것만"
it("marks rows that differ from the default and shows only those on request", async () => {
  server.use(
    http.get(apiUrl("/settings"), () =>
      HttpResponse.json({ ...DEFAULT, spec: { ...DEFAULT.spec, shutdown_policy: "migrate" } }),
    ),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<SettingsPage />, { path: "/settings/ha" });
  const ha = await card("High availability");
  const shutdown = ha.querySelector('[data-setting="shutdown"]')!;
  expect(shutdown).toHaveAttribute("data-setting-changed");
  expect(within(shutdown as HTMLElement).getByText("Changed")).toBeInTheDocument();
  const concurrency = ha.querySelector('[data-setting="haConcurrency"]')!;
  expect(concurrency).not.toHaveAttribute("data-setting-changed");
  expect(within(concurrency as HTMLElement).getByText("Default")).toBeInTheDocument();
  await user.click(screen.getByRole("switch", { name: "Changed only" }));
  await waitFor(() => expect(router.state.location.search).toBe("?changed=1"));
  // 감추기는 CSS(`[data-only-changed]`)가 한다 — 바꾼 줄이 있으니 "모두 기본값" 글은 없다
  expect(document.querySelector("[data-only-changed]")).toContainElement(ha);
  expect(screen.queryByText("Everything on this page is at its default.")).not.toBeInTheDocument();
});

it("sends an old link to a card to the chapter that now has it", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  const { router } = renderPage(<SettingsPage />, {
    path: "/settings/*",
    url: "/settings#card-overcommit",
  });
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings/resources"));
  expect(router.state.location.hash).toBe("#card-overcommit");
});
