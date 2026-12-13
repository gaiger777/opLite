import { useQueryClient } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useState } from "react";

import { MetricsContext, MetricsHub } from "@/api/metricsStream";

import {
  applyEvent,
  fetchList,
  KINDS,
  type List,
  listKey,
  REFRESH_BATCH_MS,
  REFRESH_ON,
  SETTINGS_KEY,
  SETTINGS_KIND,
  SUBSCRIPTION_KEY,
  VIEW_KINDS,
  type ViewKind,
  type WatchEvent,
} from "@/api/live";
import { useApi, useApiScope, wsUrl } from "@/api/client";
import type { Settings, WatchKind } from "@/api/types";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { Permissions } from "@/auth/permissions";
import { fetchPermissions, PERMISSIONS_KEY, scopedRole } from "@/auth/usePermissions";

export type LiveStatus = "connecting" | "live" | "offline";

const LiveContext = createContext<LiveStatus>("connecting");

const FIRST_RETRY_MS = 1000;
const MAX_RETRY_MS = 30_000;
/** 이만큼 이어져 있다 끊기면 다시 1초부터 기다린다. 곧바로 끊기면(lagged 등) 계속 늘린다. */
const STABLE_MS = 30_000;
/**
 * 한 번의 연결(권한·목록 읽기부터 watch가 열리기까지)을 기다리는 한도. 연결은 받고 답하지 않는 서버(시작 중이거나 메모리가
 * 모자라 멈춘 데몬, 끊긴 터널)에서 영영 기다리지 않고 버린 뒤 다시 시도한다.
 */
const CONNECT_TIMEOUT_MS = 30_000;
/**
 * 서버가 하트비트(30초마다, `heartbeat=true`)를 보내는 연결에서 이만큼 아무것도 받지 못하면 끊긴 것으로 보고 다시 연결한다.
 * 잠든 노트북·NAT·중계가 조용히 끊은 연결은 브라우저가 알아채지 못해 영영 "이어짐"으로 남기 때문이다.
 */
const SILENCE_MS = 75_000;
/** 조용함을 보는 간격 */
const WATCHDOG_MS = 15_000;

/**
 * 로그인한 동안 목록을 모두 읽고, 그중 가장 작은 revision부터 watch를 하나 열어 변경을 캐시에 반영한다.
 * 이어 받을 수 없으면(오류, reset, 연결 끊김, 권한 바뀜 `permissions`) 목록을 다시 읽고 새로 연다. 연결마다 내
 * 권한(`/permissions/mine`)을 먼저 다시 읽고, 루트에서 읽어야 하는 종류(노드·설정 등)는 읽을 수 있을 때만
 * 받는다(폴더 사용자는 403을 받는다). 원격 범위(계획 90-4)면 중계로 목록을 읽고 중계 watch를 연다 — 보기 목록 종류는
 * 중계가 admin에게만 열어 주므로 받지 않는다.
 */
export function LiveProvider({ children }: { children: React.ReactNode }) {
  const queryClient = useQueryClient();
  const [status, setStatus] = useState<LiveStatus>("connecting");
  const client = useApi();
  const remote = useApiScope();
  const hubRole = useOptionalPrincipal()?.role ?? "admin";
  const role = scopedRole(hubRole, remote);
  // 원격 범위에서 admin이 아니면 원격 권한을 묻지 않는다(중계가 막는다)
  const askPermissions = remote === null || hubRole === "admin";
  // 지표 스트림(계획 100-4)은 이 클러스터의 watch에만 싣는다(원격 중계 너머의 옛 서버는 모르는 쿼리를 거절한다).
  const [metrics] = useState(() => new MetricsHub());

  useEffect(() => {
    let socket: WebSocket | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let deadline: ReturnType<typeof setTimeout> | undefined;
    let delay = FIRST_RETRY_MS;
    let stopped = false;
    // 다시 연결을 기다리는 중(타이머가 걸림)
    let waiting = false;
    // 지금 연결에서 마지막으로 받은 때와, 그 연결이 하트비트를 보내는지(받아 본 적이 있는지)
    let lastHeard = 0;
    let beats = false;
    // 보기 목록(계획 67)의 다시 읽기를 1초 모은다.
    const stale = new Map<string, readonly string[]>();
    let batch: ReturnType<typeof setTimeout> | undefined;
    const refresh = (keys: readonly (readonly string[])[] | undefined) => {
      for (const key of keys ?? []) {
        stale.set(key.join("/"), key);
      }
      if (batch === undefined && stale.size > 0) {
        batch = setTimeout(() => {
          batch = undefined;
          const keys = [...stale.values()];
          stale.clear();
          for (const queryKey of keys) {
            void queryClient.invalidateQueries({ queryKey });
          }
        }, REFRESH_BATCH_MS);
      }
    };

    const retry = () => {
      if (stopped) {
        return;
      }
      setStatus("offline");
      metrics.detach();
      waiting = true;
      timer = setTimeout(() => {
        waiting = false;
        void connect();
      }, delay);
      delay = Math.min(delay * 2, MAX_RETRY_MS);
    };

    // 하트비트가 끊긴 연결은 닫기 인사를 기다리지 않고 버린다(죽은 연결의 close는 한참 걸린다).
    const checkSilence = () => {
      const ws = socket;
      if (ws?.readyState === WebSocket.OPEN && beats && Date.now() - lastHeard > SILENCE_MS) {
        ws.onclose = null;
        ws.onmessage = null;
        socket = null;
        ws.close();
        retry();
      }
    };
    const watchdog = setInterval(checkSilence, WATCHDOG_MS);
    // 탭이 다시 보이거나 망이 돌아오면 기다리지 않고 바로 다시 연결한다(숨은 탭은 타이머가 늦고, 기다림이 30초까지 늘어 있다).
    const wake = () => {
      if (stopped || document.visibilityState === "hidden") {
        return;
      }
      checkSilence();
      if (waiting) {
        clearTimeout(timer);
        waiting = false;
        delay = FIRST_RETRY_MS;
        void connect();
      }
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("online", wake);

    async function connect() {
      // 기한이 지나면 아직 읽는 요청을 끊고(같은 키로 다음 시도가 멈춘 요청에 붙지 않게) 이 시도를 버린다.
      const attempt = new AbortController();
      const timedOut = new Promise<never>((_, reject) => {
        attempt.signal.addEventListener("abort", () => reject(new Error("connect timeout")));
      });
      timedOut.catch(() => {});
      const within = <T,>(promise: Promise<T>) => Promise.race([promise, timedOut]);
      clearTimeout(deadline);
      deadline = setTimeout(() => {
        if (socket === null) {
          attempt.abort();
          for (const queryKey of [PERMISSIONS_KEY, SETTINGS_KEY, SUBSCRIPTION_KEY]) {
            void queryClient.cancelQueries({ queryKey });
          }
          for (const kind of KINDS) {
            void queryClient.cancelQueries({ queryKey: listKey(kind) });
          }
        } else if (socket.readyState === WebSocket.CONNECTING) {
          socket.close();
        }
      }, CONNECT_TIMEOUT_MS);
      let since: number;
      let kinds: WatchKind[];
      let views: ViewKind[];
      let settings: boolean;
      try {
        const perms = askPermissions
          ? await within(
              queryClient
                .fetchQuery({
                  queryKey: PERMISSIONS_KEY,
                  queryFn: ({ signal }) => fetchPermissions(client, signal),
                  retry: false,
                })
                .then(
                  (mine) => new Permissions(mine),
                  // 받지 못하면 전역 역할로 본다(서버가 막는 것은 그대로다).
                  () => Permissions.fromRole(role),
                ),
            )
          : Permissions.fromRole(role);
        kinds = KINDS.filter((kind) => perms.lists(kind));
        views = remote === null ? VIEW_KINDS.filter((kind) => perms.reads(kind)) : [];
        settings = perms.reads("settings");
        // 더는 읽을 수 없는 종류(권한을 잃었다)의 옛 목록은 버린다. 남겨 두면 다시 바뀌지 않는 목록이 보인다.
        for (const kind of KINDS) {
          if (!kinds.includes(kind)) {
            queryClient.removeQueries({ queryKey: listKey(kind) });
          }
        }
        if (!settings) {
          queryClient.removeQueries({ queryKey: SETTINGS_KEY });
          queryClient.removeQueries({ queryKey: SUBSCRIPTION_KEY });
        }
        const lists = await within(
          Promise.all(
            kinds.map((kind) =>
              // 다시 시도는 여기의 backoff만 한다.
              queryClient.fetchQuery({
                queryKey: listKey(kind),
                queryFn: ({ signal }) => fetchList(kind, client, signal),
                retry: false,
              }),
            ),
          ),
        );
        since = Math.min(...lists.map((list) => list.revision));
        // 설정과 구독 상태는 목록이 없으므로 watch를 열기 전에 다시 읽는다(보는 화면이 있을 때만). 보기 목록도 끊긴 사이의
        // 사건을 놓쳤을 수 있다.
        await within(queryClient.invalidateQueries({ queryKey: SETTINGS_KEY }));
        await within(queryClient.invalidateQueries({ queryKey: SUBSCRIPTION_KEY }));
        for (const kind of views) {
          refresh(REFRESH_ON[kind]);
        }
      } catch {
        clearTimeout(deadline);
        retry();
        return;
      }
      if (stopped) {
        clearTimeout(deadline);
        return;
      }
      const ws = new WebSocket(
        wsUrl(
          // 하트비트와 지표는 이 클러스터에만 묻는다(원격 중계 너머의 옛 서버는 모르는 쿼리를 거절한다).
          `/watch?kinds=${[...kinds, ...views, ...(settings ? [SETTINGS_KIND] : [])].join(",")}&since=${since}${remote === null ? "&heartbeat=true&metrics=true" : ""}`,
          remote,
        ),
      );
      socket = ws;
      let openedAt: number | undefined;
      lastHeard = Date.now();
      beats = false;
      ws.onopen = () => {
        clearTimeout(deadline);
        openedAt = Date.now();
        lastHeard = openedAt;
        setStatus("live");
        if (remote === null) {
          metrics.attach((text) => ws.send(text));
        }
      };
      ws.onmessage = (message) => {
        lastHeard = Date.now();
        let event: WatchEvent | null;
        try {
          event = JSON.parse(String(message.data)) as WatchEvent | null;
        } catch {
          // 읽을 수 없는 프레임이면 무엇을 놓쳤는지 모른다. 닫히면 다시 읽는다.
          ws.close();
          return;
        }
        switch (event?.type) {
          case "put":
          case "deleted":
            // 보기 목록(계획 67)은 사건으로 고치지 않고 그 질의를 다시 읽는다.
            if ((VIEW_KINDS as readonly string[]).includes(event.kind)) {
              refresh(REFRESH_ON[event.kind as ViewKind]);
              break;
            }
            // 설정은 지우지 않는다. 읽은 것보다 새것일 때만 바꾼다.
            if (event.kind === SETTINGS_KIND) {
              const resource = event.resource as Settings;
              if (event.type === "put") {
                queryClient.setQueryData<Settings>(SETTINGS_KEY, (current) =>
                  current && current.revision >= resource.revision ? current : resource,
                );
                // 구독 키가 바뀌었을 수 있다(이벤트에는 키가 없으므로 상태를 다시 읽는다).
                void queryClient.invalidateQueries({ queryKey: SUBSCRIPTION_KEY });
              }
              break;
            }
            // 노드가 합류하거나 떠나면 구독의 노드 수가 바뀐다.
            if (
              event.kind === "node" &&
              (event.type === "deleted" ||
                !queryClient
                  .getQueryData<List<{ id: string }>>(listKey("node"))
                  ?.items.some((node) => node.id === event.resource.id))
            ) {
              void queryClient.invalidateQueries({ queryKey: SUBSCRIPTION_KEY });
            }
            queryClient.setQueryData<List<{ id: string; revision: number }>>(
              listKey(event.kind as WatchKind),
              (list) => list && applyEvent(list, event),
            );
            refresh(REFRESH_ON[event.kind as WatchKind]);
            // 폴더가 생기거나 옮겨지면 폴더별 권한 표가 바뀐다(계획 62). 내 권한이 바뀌면 서버가 연결을
            // `permissions`로 닫지만, 새 폴더의 칸은 여기서 다시 읽는다.
            if (event.kind === "folder") {
              void queryClient.invalidateQueries({ queryKey: PERMISSIONS_KEY });
            }
            break;
          case "heartbeat":
            beats = true;
            break;
          case "metrics":
          case "metrics-denied":
          case "metrics-gap":
            metrics.handle(event);
            break;
          case "reset":
          case "error":
            // 이어 받을 수 없다. 닫히면 다시 읽는다.
            ws.close();
            break;
          // 모르는 종류는 무시한다(서버가 새 종류를 더해도 끊지 않는다).
          default:
            break;
        }
      };
      ws.onclose = () => {
        if (socket === ws) {
          clearTimeout(deadline);
          socket = null;
          if (openedAt !== undefined && Date.now() - openedAt > STABLE_MS) {
            delay = FIRST_RETRY_MS;
          }
          retry();
        }
      };
    }

    void connect();
    return () => {
      stopped = true;
      clearTimeout(timer);
      clearInterval(watchdog);
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("online", wake);
      clearTimeout(deadline);
      clearTimeout(batch);
      metrics.detach();
      socket?.close();
      socket = null;
    };
  }, [queryClient, role, client, remote, askPermissions, metrics]);

  return (
    <LiveContext value={status}>
      <MetricsContext value={remote === null ? metrics : null}>{children}</MetricsContext>
    </LiveContext>
  );
}

/** 실시간 연결 상태 */
export function useLiveStatus(): LiveStatus {
  return useContext(LiveContext);
}
