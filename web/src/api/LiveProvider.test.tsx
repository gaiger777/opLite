import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { http, HttpResponse, ws } from "msw";

import { listKey, SETTINGS_KEY, useList, useSettings, useSubscription } from "@/api/live";
import { LiveProvider, useLiveStatus } from "@/api/LiveProvider";
import { createQueryClient } from "@/api/queryClient";
import { useNodeHistory } from "@/charts/metrics";
import { useRouters } from "@/routing/routing";
import { apiUrl, server } from "@/test/server";

const watch = ws.link(`ws://${window.location.host}/api/v1/watch`);

// 실패한 테스트가 가짜 타이머를 남기지 않게 한다.
afterEach(() => vi.useRealTimers());

function vm(id: string, revision: number, phase: string) {
  return { id, name: id, revision, spec: {}, status: { phase } };
}

function Probe() {
  const status = useLiveStatus();
  const vms = useList("vm");
  return (
    <p>
      {status}: {vms.data?.map((v) => `${v.name}=${v.status.phase}`).join(",")}
    </p>
  );
}

function lists(vms: unknown[], revision: number) {
  const empty = () => HttpResponse.json({ revision, items: [] });
  return [
    http.get(apiUrl("/vms"), () => HttpResponse.json({ revision, items: vms })),
    http.get(apiUrl("/volumes"), empty),
    http.get(apiUrl("/storage-pools"), empty),
    http.get(apiUrl("/nodes"), empty),
    http.get(apiUrl("/tasks"), empty),
    http.get(apiUrl("/networks"), empty),
    http.get(apiUrl("/snapshots"), empty),
    http.get(apiUrl("/security-groups"), empty),
    http.get(apiUrl("/backups"), empty),
    http.get(apiUrl("/backup-jobs"), empty),
    http.get(apiUrl("/vm-imports"), empty),
    http.get(apiUrl("/ha-groups"), empty),
    http.get(apiUrl("/placement-rules"), empty),
    http.get(apiUrl("/folders"), empty),
  ];
}

it("watches from the oldest list revision and applies changes", async () => {
  const urls: string[] = [];
  server.use(
    ...lists([vm("web", 3, "stopped")], 7),
    watch.addEventListener("connection", ({ client }) => {
      urls.push(client.url.toString());
      client.send(JSON.stringify({ type: "put", kind: "vm", resource: vm("web", 9, "running") }));
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <Probe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: web=running")).toBeInTheDocument();
  expect(urls[0]).toContain(
    "kinds=vm,volume,storage-pool,node,task,network,snapshot,security-group,backup,backup-job,vm-import,ha-group,placement-rule,folder,router,floating-ip,load-balancer,network-migration,tls-certificate,backup-store,vmware-source,vmware-migration,vmware-vm,apply-set,acme-account,acme-dns,certificate,recovery-plan,dr-run,vm-replica,network-zone,recovery-check,recovery-proof,cluster-upgrade,settings&since=7",
  );
});

function settings(revision: number, channel: string) {
  return {
    id: "s1",
    name: "cluster",
    revision,
    spec: { updates: { channel } },
    status: {},
  };
}

function SettingsProbe() {
  const status = useLiveStatus();
  const current = useSettings();
  const vms = useList("vm");
  return (
    <p>
      {status}: {current.data?.spec.updates?.channel} {vms.data?.map((v) => v.status.phase)}
    </p>
  );
}

it("reads the settings again on every connection and applies newer ones", async () => {
  let reads = 0;
  server.use(
    ...lists([], 7),
    http.get(apiUrl("/settings"), () => {
      reads += 1;
      return HttpResponse.json(settings(5, "stable"));
    }),
    watch.addEventListener("connection", ({ client }) => {
      client.send(
        JSON.stringify({ type: "put", kind: "settings", resource: settings(9, "testing") }),
      );
      // 가진 것보다 오래된 설정은 버린다.
      client.send(JSON.stringify({ type: "put", kind: "settings", resource: settings(4, "x") }));
      client.send(JSON.stringify({ type: "put", kind: "vm", resource: vm("web", 9, "running") }));
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <SettingsProbe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  // 마지막 이벤트(VM)까지 반영한 뒤에도 새 설정이 남는다.
  expect(await screen.findByText("live: testing running")).toBeInTheDocument();
  // 연결하면서 다시 읽었다.
  expect(reads).toBeGreaterThanOrEqual(2);
});

function SubscriptionProbe() {
  const status = useLiveStatus();
  const subscription = useSubscription();
  return (
    <p>
      {status}: {subscription.data?.state}
    </p>
  );
}

it("reads the subscription again when the settings change", async () => {
  let state = "none";
  let reads = 0;
  server.use(
    ...lists([], 7),
    http.get(apiUrl("/subscription"), () => {
      reads += 1;
      return HttpResponse.json({ state, used_nodes: 1 });
    }),
    watch.addEventListener("connection", ({ client }) => {
      // 다른 admin이 키를 넣었다. 이벤트의 설정에는 키가 없다.
      state = "active";
      client.send(
        JSON.stringify({ type: "put", kind: "settings", resource: settings(9, "stable") }),
      );
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <SubscriptionProbe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: active")).toBeInTheDocument();
  expect(reads).toBeGreaterThanOrEqual(2);
});

it("reads the subscription again when a node joins or leaves", async () => {
  const node = (id: string, revision: number) => ({ id, name: id, revision, spec: {}, status: {} });
  let state = "active";
  let send: ((event: object) => void) | undefined;
  server.use(
    http.get(apiUrl("/nodes"), () => HttpResponse.json({ revision: 7, items: [node("a", 3)] })),
    ...lists([], 7),
    http.get(apiUrl("/subscription"), () => HttpResponse.json({ state, used_nodes: 1 })),
    watch.addEventListener("connection", ({ client }) => {
      send = (event) => client.send(JSON.stringify(event));
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <SubscriptionProbe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: active")).toBeInTheDocument();
  // 새 노드가 합류해 한도를 넘었다.
  state = "over_limit";
  send!({ type: "put", kind: "node", resource: node("b", 9) });
  expect(await screen.findByText("live: over_limit")).toBeInTheDocument();
  // 그 노드가 떠났다.
  state = "active";
  send!({ type: "deleted", kind: "node", revision: 10, resource: node("b", 9) });
  expect(await screen.findByText("live: active")).toBeInTheDocument();
});

it("reads the lists again when the watch cannot continue", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let revision = 7;
  let connections = 0;
  server.use(
    http.get(apiUrl("/vms"), () =>
      HttpResponse.json({ revision, items: [vm("web", revision, `r${revision}`)] }),
    ),
    ...lists([], 7).slice(1),
    watch.addEventListener("connection", ({ client }) => {
      connections += 1;
      if (connections === 1) {
        revision = 20;
        client.send(JSON.stringify({ type: "error", code: "lagged" }));
      }
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <Probe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("offline: web=r7")).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  expect(await screen.findByText("live: web=r20")).toBeInTheDocument();
  expect(connections).toBe(2);
});

function renderLive() {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <Probe />
      </LiveProvider>
    </QueryClientProvider>,
  );
}

it("ignores unknown frames and reconnects after an unreadable one", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let connections = 0;
  server.use(
    ...lists([vm("web", 3, "stopped")], 7),
    watch.addEventListener("connection", ({ client }) => {
      connections += 1;
      if (connections === 1) {
        client.send(JSON.stringify({ type: "bookmark", revision: 8 }));
        client.send(JSON.stringify({ type: "put", kind: "vm", resource: vm("web", 9, "running") }));
        client.send("{not json");
      }
    }),
  );
  renderLive();
  // 모르는 프레임 뒤의 변경도 반영하고, 읽을 수 없는 프레임에서 끊는다.
  expect(await screen.findByText("offline: web=running")).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  expect(await screen.findByText("live: web=stopped")).toBeInTheDocument();
  expect(connections).toBe(2);
});

it("keeps backing off while the watch fails right away", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let connections = 0;
  let last: { close(): void } | undefined;
  server.use(
    ...lists([], 7),
    watch.addEventListener("connection", ({ client }) => {
      connections += 1;
      last = client;
      if (connections <= 2) {
        client.send(JSON.stringify({ type: "error", code: "lagged" }));
      }
    }),
  );
  renderLive();
  expect(await screen.findByText(/^offline/)).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  await vi.waitFor(() => expect(connections).toBe(2));
  // 곧바로 다시 끊겼으므로 이번에는 2초를 기다린다.
  await vi.advanceTimersByTimeAsync(1000);
  expect(connections).toBe(2);
  await vi.advanceTimersByTimeAsync(1000);
  await vi.waitFor(() => expect(connections).toBe(3));
  expect(await screen.findByText(/^live/)).toBeInTheDocument();

  // 30초 넘게 이어져 있다 끊기면 다시 1초부터 기다린다.
  await vi.advanceTimersByTimeAsync(31_000);
  last!.close();
  expect(await screen.findByText(/^offline/)).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  await vi.waitFor(() => expect(connections).toBe(4));
});

it("asks for heartbeats and reconnects when a beating watch goes silent", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const urls: string[] = [];
  server.use(
    ...lists([], 7),
    watch.addEventListener("connection", ({ client }) => {
      urls.push(client.url.toString());
      // 첫 연결만 하트비트를 한 번 보내고 조용해진다(잠든 노트북·NAT가 끊은 연결)
      if (urls.length === 1) {
        client.send(JSON.stringify({ type: "heartbeat" }));
      }
    }),
  );
  renderLive();
  expect(await screen.findByText(/^live/)).toBeInTheDocument();
  expect(urls[0]).toContain("&heartbeat=true");
  await vi.advanceTimersByTimeAsync(60_000);
  expect(urls).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(30_000);
  await vi.waitFor(() => expect(urls).toHaveLength(2));
  expect(await screen.findByText(/^live/)).toBeInTheDocument();
  // 하트비트를 보내지 않는 연결(옛 서버)은 조용해도 끊지 않는다.
  await vi.advanceTimersByTimeAsync(120_000);
  expect(urls).toHaveLength(2);
});

it("reconnects at once when the tab becomes visible again", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let connections = 0;
  server.use(
    ...lists([], 7),
    watch.addEventListener("connection", ({ client }) => {
      connections += 1;
      if (connections <= 4) {
        client.send(JSON.stringify({ type: "error", code: "lagged" }));
      }
    }),
  );
  renderLive();
  // 곧바로 끊기기를 되풀이해 기다림이 1·2·4초로 늘었다
  for (const wait of [1000, 2000, 4000]) {
    await vi.waitFor(() => expect(screen.getByText(/^offline/)).toBeInTheDocument());
    await vi.advanceTimersByTimeAsync(wait);
  }
  await vi.waitFor(() => expect(connections).toBe(4));
  expect(await screen.findByText(/^offline/)).toBeInTheDocument();
  // 8초를 기다리지 않고 보이자마자 다시 연결한다
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.waitFor(() => expect(connections).toBe(5));
  expect(await screen.findByText(/^live/)).toBeInTheDocument();
});

it("gives up on a connection attempt whose lists never answer", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let reads = 0;
  server.use(
    http.get(apiUrl("/vms"), async () => {
      reads += 1;
      if (reads === 1) {
        // 연결은 받았지만 답하지 않는 서버(시작 중이거나 끊긴 터널)
        await new Promise(() => {});
      }
      return HttpResponse.json({ revision: 7, items: [vm("web", 3, "running")] });
    }),
    ...lists([], 7).slice(1),
    watch.addEventListener("connection", () => {}),
  );
  renderLive();
  await vi.advanceTimersByTimeAsync(29_000);
  expect(screen.getByText(/^connecting/)).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  expect(await screen.findByText(/^offline/)).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1000);
  expect(await screen.findByText("live: web=running")).toBeInTheDocument();
  expect(reads).toBe(2);
});

it("gives up on a watch that never opens", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const Real = globalThis.WebSocket;
  let sockets = 0;
  // 첫 watch는 열리지도 닫히지도 않는다(답하지 않는 터널). 닫으면 브라우저처럼 close를 알린다.
  class Stalled extends EventTarget {
    readyState: number = Real.CONNECTING;
    onopen: (() => void) | null = null;
    onmessage: (() => void) | null = null;
    onclose: (() => void) | null = null;
    close() {
      this.readyState = Real.CLOSED;
      this.onclose?.();
    }
  }
  vi.stubGlobal(
    "WebSocket",
    Object.assign(
      function (url: string) {
        sockets += 1;
        return sockets === 1 ? new Stalled() : new Real(url);
      },
      { CONNECTING: Real.CONNECTING, OPEN: Real.OPEN, CLOSING: Real.CLOSING, CLOSED: Real.CLOSED },
    ),
  );
  try {
    server.use(
      ...lists([], 7),
      watch.addEventListener("connection", () => {}),
    );
    renderLive();
    await vi.waitFor(() => expect(sockets).toBe(1));
    await vi.advanceTimersByTimeAsync(30_000);
    expect(await screen.findByText(/^offline/)).toBeInTheDocument();
    await vi.advanceTimersByTimeAsync(1000);
    expect(await screen.findByText(/^live/)).toBeInTheDocument();
    expect(sockets).toBe(2);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("keeps lists cached when no screen shows them", async () => {
  vi.useFakeTimers();
  const queryClient = createQueryClient();
  const empty = async () => ({ revision: 1, items: [] });
  await queryClient.fetchQuery({ queryKey: listKey("vm"), queryFn: empty });
  await queryClient.fetchQuery({ queryKey: ["cluster"], queryFn: empty });
  await vi.advanceTimersByTimeAsync(10 * 60_000);
  // 목록은 watch가 계속 바꾸므로 남고, 다른 조회는 지워진다.
  expect(queryClient.getQueryData(listKey("vm"))).toBeDefined();
  expect(queryClient.getQueryData(["cluster"])).toBeUndefined();
});

it("reads and watches only what a folder user can read at the root", async () => {
  const urls: string[] = [];
  const read: string[] = [];
  server.use(
    ...lists([vm("web", 3, "stopped")], 7),
    // 루트 권한이 없는 폴더 사용자(계획 62): 노드·설정 등은 읽지 않는다(403이 연결을 막지 않게).
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
    http.get(apiUrl("/nodes"), () => {
      read.push("nodes");
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
    watch.addEventListener("connection", ({ client }) => {
      urls.push(client.url.toString());
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <Probe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: web=stopped")).toBeInTheDocument();
  expect(urls[0]).toContain(
    "kinds=vm,volume,storage-pool,task,network,snapshot,security-group,backup,vm-import,folder,router,floating-ip,load-balancer,network-migration,tls-certificate&since=7",
  );
  expect(read).toEqual([]);
});

it("drops the lists of kinds the user can no longer read", async () => {
  // 권한을 잃은 뒤 다시 연결하면(watch가 `permissions`로 닫힘) 읽을 수 없는 종류의 옛 목록을 버린다(리뷰 1).
  server.use(
    ...lists([vm("web", 3, "stopped")], 7),
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: {},
        contents: {},
        objects: [],
      }),
    ),
  );
  const queryClient = createQueryClient();
  queryClient.setQueryData(listKey("node"), { revision: 1, items: [{ id: "n1" }] });
  queryClient.setQueryData(SETTINGS_KEY, { revision: 1 });
  render(
    <QueryClientProvider client={queryClient}>
      <LiveProvider>
        <Probe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: web=stopped")).toBeInTheDocument();
  expect(queryClient.getQueryData(listKey("node"))).toBeUndefined();
  expect(queryClient.getQueryData(SETTINGS_KEY)).toBeUndefined();
  expect(queryClient.getQueryData(listKey("vm"))).toBeDefined();
});

it("reads view lists again (batched) when their watch events arrive (plan 67)", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let reads = 0;
  let send: ((data: string) => void) | undefined;
  server.use(
    ...lists([], 7),
    // 라우터 목록은 보기(서버가 게이트웨이 순위를 덧붙임)라 사건으로 고치지 않고 다시 읽는다.
    http.get(apiUrl("/routers"), () => {
      reads += 1;
      return HttpResponse.json({ revision: 7 + reads, items: [], routed: [] });
    }),
    watch.addEventListener("connection", ({ client }) => {
      send = (data) => client.send(data);
    }),
  );
  function Routers() {
    const routers = useRouters();
    return <p>routers read {routers.dataUpdatedAt > 0 ? "yes" : "no"}</p>;
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <Probe />
        <Routers />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live:")).toBeInTheDocument();
  await vi.advanceTimersByTimeAsync(1100);
  const before = reads;
  const router = { id: "r1", name: "r1", revision: 9, spec: {}, status: {} };
  send!(JSON.stringify({ type: "put", kind: "router", resource: router }));
  send!(JSON.stringify({ type: "put", kind: "floating-ip", resource: { ...router, id: "f1" } }));
  // 1초 모은 뒤 한 번만 다시 읽는다.
  await vi.advanceTimersByTimeAsync(500);
  expect(reads).toBe(before);
  await vi.advanceTimersByTimeAsync(600);
  await vi.waitFor(() => expect(reads).toBe(before + 1));
});

const NODE = "0190c0de-0000-7000-8000-000000000001";

function HistoryProbe() {
  const status = useLiveStatus();
  const history = useNodeHistory(NODE, "hour");
  return (
    <p>
      {status}: {history.data?.columns.cpu?.avg.join(",")}
    </p>
  );
}

it("streams metrics on the watch and appends them to the hour history", async () => {
  let reads = 0;
  const subscriptions: unknown[] = [];
  let send: ((event: object) => void) | undefined;
  const urls: string[] = [];
  server.use(
    ...lists([], 7),
    http.get(apiUrl(`/nodes/${NODE}/metrics/history`), () => {
      reads += 1;
      return HttpResponse.json({
        tier: "raw5s",
        step_ms: 5_000,
        start: 10_000,
        columns: { cpu: { avg: [1, 2, 3] } },
      });
    }),
    watch.addEventListener("connection", ({ client }) => {
      urls.push(client.url.toString());
      send = (event) => client.send(JSON.stringify(event));
      client.addEventListener("message", (event) => {
        subscriptions.push(JSON.parse(String(event.data)));
      });
    }),
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveProvider>
        <HistoryProbe />
      </LiveProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("live: 1,2,3")).toBeInTheDocument();
  expect(urls[0]).toContain("&heartbeat=true&metrics=true");
  await vi.waitFor(() =>
    expect(subscriptions.at(-1)).toEqual({
      type: "metrics-subscribe",
      targets: [{ kind: "node", id: NODE }],
    }),
  );
  const before = reads;
  send!({ type: "metrics", kind: "node", id: NODE, at: 25_000, values: { cpu: 4 } });
  // 첫 점은 더하고, 빈 구간을 메우려고 한 번 다시 읽는다(서버 답은 그대로라 다시 1,2,3).
  await vi.waitFor(() => expect(reads).toBe(before + 1));
  expect(await screen.findByText("live: 1,2,3")).toBeInTheDocument();
  send!({ type: "metrics", kind: "node", id: NODE, at: 25_000, values: { cpu: 4 } });
  expect(await screen.findByText("live: 2,3,4")).toBeInTheDocument();
  expect(reads).toBe(before + 1);
});
