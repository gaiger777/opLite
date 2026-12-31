import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useQueryClient } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { useState } from "react";

import { SETTINGS_KEY, useSettings } from "@/api/live";
import type { Settings } from "@/api/types";
import { SaveBar, SettingsDraftProvider, useSaveUnit } from "@/settings/draft";
import { patchSettings } from "@/settings/save";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const BASE = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  labels: {},
  status: {},
} as const;

/** 설정 PATCH를 받는 가짜 서버: 받은 차례·If-Match·본문을 남기고 revision을 하나씩 올린다 */
function settingsServer(start = 5) {
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  let current: Settings = { ...BASE, revision: start, spec: {} } as Settings;
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(current)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as Record<string, unknown>;
      sent.push({ ifMatch: request.headers.get("If-Match"), body });
      current = { ...current, revision: current.revision + 1, spec: { ...current.spec, ...body } };
      return HttpResponse.json(current);
    }),
  );
  return sent;
}

/** 저장 막대의 카드 하나: 누르면 바뀐 값이 생기고, 저장하면 그 절만 보낸다 */
function Section({ id, order, body }: { id: string; order: number; body: object }) {
  const queryClient = useQueryClient();
  const [changed, setChanged] = useState(false);
  useSaveUnit({
    id,
    order,
    title: id,
    changes: changed ? [id] : [],
    async save(latest) {
      await patchSettings(queryClient, latest.revision, body as never);
      setChanged(false);
    },
    discard: () => setChanged(false),
  });
  return (
    <button type="button" onClick={() => setChanged(true)}>
      {`change ${id}`}
    </button>
  );
}

/** 설정을 읽은 뒤에 절을 그린다(저장 막대는 읽은 설정의 revision으로 보낸다) */
function Loaded({ children }: { children: React.ReactNode }) {
  return useSettings().data ? <>{children}</> : null;
}

it("sends the If-Match revision it read and keeps the stored answer", async () => {
  const sent = settingsServer(7);
  const { queryClient } = renderPage(<p>settings</p>);
  await patchSettings(queryClient, 7, { placement: { mode: "auto" } } as never);
  expect(sent).toEqual([{ ifMatch: "7", body: { placement: { mode: "auto" } } }]);
  expect(queryClient.getQueryData<Settings>(SETTINGS_KEY)?.revision).toBe(8);
});

it("saves each changed section with one PATCH in screen order, each with the revision the last one returned", async () => {
  const sent = settingsServer(5);
  const user = userEvent.setup();
  renderPage(
    <SettingsDraftProvider>
      <Loaded>
        <Section id="telemetry" order={1} body={{ telemetry: { enabled: true } }} />
        <Section id="updates" order={2} body={{ updates: { channel: "testing" } }} />
        <Section id="ha" order={3} body={{ shutdown_policy: "migrate" }} />
        <Section
          id="overcommit"
          order={4}
          body={{ overcommit: { cpu_ratio: 4, memory_ratio: 1.5 } }}
        />
        <Section id="prometheus" order={6} body={{ prometheus: { enabled: true } }} />
      </Loaded>
      <SaveBar />
    </SettingsDraftProvider>,
  );
  // 아래 절부터 고쳐도 위에서 아래 차례로 보낸다. 고치지 않은 절(updates)은 보내지 않는다.
  await user.click(await screen.findByRole("button", { name: "change prometheus" }));
  await user.click(screen.getByRole("button", { name: "change overcommit" }));
  await user.click(screen.getByRole("button", { name: "change ha" }));
  await user.click(screen.getByRole("button", { name: "change telemetry" }));
  const bar = screen.getByRole("region", { name: "Save changes" });
  expect(bar).toHaveTextContent("4 changes — telemetry, ha, overcommit, prometheus");
  await user.click(within(bar).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(4));
  expect(sent).toEqual([
    { ifMatch: "5", body: { telemetry: { enabled: true } } },
    { ifMatch: "6", body: { shutdown_policy: "migrate" } },
    { ifMatch: "7", body: { overcommit: { cpu_ratio: 4, memory_ratio: 1.5 } } },
    { ifMatch: "8", body: { prometheus: { enabled: true } } },
  ]);
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
});
