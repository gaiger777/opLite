import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SETTINGS_KEY } from "@/api/live";

import { SubscriptionPage } from "@/settings/SubscriptionPage";
import { ADMIN, renderPage } from "@/test/render";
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

it.each([
  [
    { ...ACTIVE, development: true },
    ["Active", "Development key", "Example Corp", "Premium", "3 / 4"],
  ],
  [{ ...ACTIVE, state: "expired", expires_at: 1767225600 }, ["Expired", "Example Corp"]],
  [{ ...ACTIVE, state: "over_limit", used_nodes: 5 }, ["Over the node limit", "5 / 4"]],
  [{ state: "none", used_nodes: 2 }, ["No subscription", "2"]],
  [{ state: "invalid", used_nodes: 2 }, ["Invalid key"]],
])("shows the subscription state %#", async (info, texts) => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/subscription"), () => HttpResponse.json(info)),
  );
  renderPage(<SubscriptionPage />);
  const section = await screen.findByRole("region", { name: "Subscription" });
  for (const text of texts) {
    expect(await within(section).findByText(text)).toBeInTheDocument();
  }
  if (info.state === "none" || info.state === "invalid") {
    expect(within(section).queryByText("Customer")).not.toBeInTheDocument();
    expect(within(section).queryByText("Expires")).not.toBeInTheDocument();
  } else {
    expect(within(section).getByText("Expires")).toBeInTheDocument();
  }
  expect(within(section).queryByText("Development key") !== null).toBe("development" in info);
});

it("applies and removes a subscription key", async () => {
  const sent: { method: string; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.get(apiUrl("/subscription"), () => HttpResponse.json({ state: "none", used_nodes: 3 })),
    http.put(apiUrl("/subscription"), async ({ request }) => {
      sent.push({ method: "PUT", body: await request.json() });
      return HttpResponse.json(ACTIVE);
    }),
    http.delete(apiUrl("/subscription"), () => {
      sent.push({ method: "DELETE", body: null });
      return HttpResponse.json({ state: "none", used_nodes: 3 });
    }),
  );
  renderPage(<SubscriptionPage />);
  const section = await screen.findByRole("region", { name: "Subscription" });
  expect(await within(section).findByText("No subscription")).toBeInTheDocument();
  // 지울 키가 없다.
  expect(within(section).queryByRole("button", { name: "Remove key" })).not.toBeInTheDocument();
  // 설정 틀: "구독 키" 줄의 바꾸기 → 키 → 아래 저장 막대(계획 85-7)
  expect(screen.queryByRole("region", { name: "Save bar" })).toBeNull();
  await userEvent.click(within(section).getByRole("button", { name: "Change Subscription key" }));
  await userEvent.type(within(section).getByLabelText("Subscription key"), "  opl1.abc.def\n");
  const bar = screen.getByRole("region", { name: "Save bar" });
  expect(bar).toHaveTextContent("Subscription key");
  await userEvent.click(within(bar).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(sent).toEqual([{ method: "PUT", body: { key: "opl1.abc.def" } }]);
  expect(within(section).getByText("Active")).toBeInTheDocument();
  // 저장하면 줄을 닫는다(키는 다시 보이지 않는다)
  expect(within(section).queryByLabelText("Subscription key")).toBeNull();

  await userEvent.click(within(section).getByRole("button", { name: "Remove key" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog).toHaveTextContent("Remove the subscription key?");
  // 확인하기 전에는 지우지 않는다.
  expect(sent).toHaveLength(1);
  await userEvent.click(within(dialog).getByRole("button", { name: "Remove key" }));
  expect(await screen.findByText("Subscription key removed.")).toBeInTheDocument();
  expect(sent[1]).toEqual({ method: "DELETE", body: null });
  expect(await within(section).findByText("No subscription")).toBeInTheDocument();
  await vi.waitFor(() =>
    expect(within(section).getByRole("heading", { name: "Subscription" })).toHaveFocus(),
  );
});

it("says why a subscription key was rejected", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.put(apiUrl("/subscription"), () =>
      HttpResponse.json(
        {
          code: "invalid_subscription_key",
          message: "the subscription key signature does not match this build",
        },
        { status: 400 },
      ),
    ),
  );
  renderPage(<SubscriptionPage />);
  const section = await screen.findByRole("region", { name: "Subscription" });
  await userEvent.click(within(section).getByRole("button", { name: "Change Subscription key" }));
  await userEvent.type(within(section).getByLabelText("Subscription key"), "opl1.x.y");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(await within(section).findByRole("alert")).toHaveTextContent(
    "The subscription key is not valid: the subscription key signature does not match this build",
  );
});

it("marks the settings stale after the subscription key changes", async () => {
  // 업데이트 채널(enterprise)이 구독을 따르므로 설정 화면이 다시 읽게 한다.
  server.use(
    http.get(apiUrl("/subscription"), () => HttpResponse.json({ state: "none", used_nodes: 1 })),
    http.put(apiUrl("/subscription"), () => HttpResponse.json(ACTIVE)),
    http.delete(apiUrl("/subscription"), () => HttpResponse.json({ state: "none", used_nodes: 1 })),
  );
  const { queryClient } = renderPage(<SubscriptionPage />);
  queryClient.setQueryData(SETTINGS_KEY, DEFAULT);
  const stale = () => queryClient.getQueryState(SETTINGS_KEY)?.isInvalidated;
  const section = await screen.findByRole("region", { name: "Subscription" });
  await within(section).findByText("No subscription");
  expect(stale()).toBe(false);
  await userEvent.click(within(section).getByRole("button", { name: "Change Subscription key" }));
  await userEvent.type(within(section).getByLabelText("Subscription key"), "opl1.a.b");
  await userEvent.click(screen.getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(stale()).toBe(true));

  queryClient.setQueryData(SETTINGS_KEY, DEFAULT);
  await userEvent.click(within(section).getByRole("button", { name: "Remove key" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Remove key" }));
  await vi.waitFor(() => expect(stale()).toBe(true));
});

it("shows why the subscription key could not be removed", async () => {
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)),
    http.delete(apiUrl("/subscription"), () =>
      HttpResponse.json(
        {
          code: "cluster_upgrading",
          message:
            "some nodes run an older Orbivisor (node2); finish the upgrade on every node first",
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<SubscriptionPage />);
  const section = await screen.findByRole("region", { name: "Subscription" });
  await userEvent.click(await within(section).findByRole("button", { name: "Remove key" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Remove key" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "The cluster is being upgraded: some nodes run an older Orbivisor (node2)",
  );
  // 지우지 못했으니 그대로다.
  expect(within(section).getByText("Active")).toBeInTheDocument();
});

it("shows the subscription read-only to everyone but admins", async () => {
  server.use(http.get(apiUrl("/settings"), () => HttpResponse.json(DEFAULT)));
  renderPage(<SubscriptionPage />, { as: { ...ADMIN, role: "operator" } });
  const subscription = await screen.findByRole("region", { name: "Subscription" });
  expect(await within(subscription).findByText("Active")).toBeInTheDocument();
  expect(within(subscription).queryByLabelText("Subscription key")).not.toBeInTheDocument();
  expect(within(subscription).queryByRole("button")).not.toBeInTheDocument();
});
