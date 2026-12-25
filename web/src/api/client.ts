import createClient, { type Middleware } from "openapi-fetch";
import { createContext, useContext } from "react";

import type { components, paths } from "@/api/schema";
import { IDLE_HEADER, isIdle } from "@/auth/activity";

/** API가 돌려준 오류(`ErrorBody`). 서버에 닿지 못하면 `NetworkError`다. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly details?: unknown,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

/** 요청이 서버에 닿지 못했다(fetch 실패). 다른 `TypeError`(코드 버그)와 구분한다. */
export class NetworkError extends Error {
  constructor(cause: unknown) {
    super(cause instanceof Error ? cause.message : String(cause), { cause });
    this.name = "NetworkError";
  }
}

let onUnauthorized: (sentAt: number, code?: string) => void = () => {};
let authEpoch = () => 0;

/**
 * 로그인 밖의 요청이 401을 받으면(세션 만료, opld 재시작, 비밀번호 변경) 부른다. 요청을 보낼 때의
 * 인증 세대(`epoch`)를 넘기므로, 그 뒤에 다시 로그인했으면 오래된 요청의 401을 무시할 수 있다. `code`는 오류
 * 본문의 코드다(`second_factor_required`면 로그인 둘째 단계로 돌아간다, 계획 62).
 */
export function setUnauthorizedHandler(
  handler: (sentAt: number, code?: string) => void,
  epoch: () => number,
) {
  onUnauthorized = handler;
  authEpoch = epoch;
}

/** 지금의 인증 세대. fetch를 거치지 않는 요청(업로드)이 보낼 때 기록한다. */
export function currentAuthEpoch(): number {
  return authEpoch();
}

/** fetch를 거치지 않는 요청이 401을 받았다. `sentAt`은 보낼 때의 `currentAuthEpoch()`다. */
export function reportUnauthorized(sentAt: number) {
  onUnauthorized(sentAt);
}

const sentAt = new WeakMap<Request, number>();

/** 401이 세션 끝이 아닌 경로: 로그인과 그 둘째 단계(틀린 비밀번호·코드) */
const LOGIN_PATHS = ["/auth/login", "/auth/login/second-factor"];

let lastWrite = -Infinity;

/** 사용자가 방금 한 일로 칠 요청인지. 화면 설정 저장(계획 161)은 뒤에서 저절로 나간다. */
const isOwnWrite = ({ method, url }: Request) =>
  method !== "GET" && method !== "HEAD" && !url.endsWith("/auth/preferences");

/**
 * 이 브라우저가 마지막으로 바꾸는 요청(GET이 아닌 것)을 보내거나 그 답을 받은 때(ms). 실시간 표가 "이 사용자가 방금 한 일"로
 * 온 줄 바뀜을 기다리게 하지 않는 데 쓴다(`data-table/calm.ts`).
 */
export function lastOwnWrite(): number {
  return lastWrite;
}

const unauthorized: Middleware = {
  onRequest({ request }) {
    if (isOwnWrite(request)) {
      lastWrite = Date.now();
    }
    // 사용자가 1분 넘게 입력하지 않았으면 자동 새로 고침이다 — 서버가 유휴 시간을 그대로 센다(계획 127).
    if (isIdle()) {
      request.headers.set(IDLE_HEADER, "1");
    }
    sentAt.set(request, authEpoch());
  },
  async onResponse({ request, response }) {
    if (isOwnWrite(request)) {
      lastWrite = Date.now();
    }
    const path = new URL(request.url).pathname;
    if (response.status === 401 && !LOGIN_PATHS.some((p) => path.endsWith(p))) {
      const body: unknown = await response
        .clone()
        .json()
        .catch(() => null);
      const code = isErrorBody(body) ? body.code : undefined;
      onUnauthorized(sentAt.get(request) ?? authEpoch(), code);
    }
  },
};

// 취소한 요청은 그대로 둔다. 취소 이유(`abort(reason)`)가 AbortError가 아닐 수도 있어 신호로 본다.
const network: Middleware = {
  onError({ request, error }) {
    if (request.signal.aborted) {
      return;
    }
    return new NetworkError(error);
  },
};

/**
 * `baseUrl`로 가는 API 클라이언트. 세션 쿠키는 브라우저가 붙인다. 원격 클러스터 들어가기(계획 90-4 — `api/scope.tsx`)는
 * 이 클러스터의 중계 주소로 같은 클라이언트를 만든다.
 */
export function createApiClient(baseUrl: string) {
  const client = createClient<paths>({
    baseUrl,
    // 부를 때마다 전역 fetch를 찾는다(테스트의 MSW가 나중에 바꾼다).
    fetch: (request) => globalThis.fetch(request),
  });
  client.use(unauthorized, network);
  return client;
}

export type ApiClient = ReturnType<typeof createApiClient>;

/** 같은 출처의 `/api/v1` */
export const api = createApiClient(`${window.location.origin}/api/v1`);

/**
 * API 범위(계획 90-4 — 설계 §7.3): 원격 클러스터 들어가기 화면은 이 클러스터의 중계(`/api/v1/remotes/<원격>/api`)로 같은
 * 화면을 그린다(공급자는 `api/scope.tsx`). 범위 밖(지금의 모든 화면)은 전역 `api` 그대로라 요청이 바이트까지 같다. 범위를
 * 읽는 훅은 화면 조각마다 이미 받는 이 모듈에 둔다 — 따로 모듈이면 늦게 받는 조각들이 그것을 가져와 첫 화면 묶음이 갈라진다.
 */
export const ScopeContext = createContext<{ remote: string; client: ApiClient } | null>(null);

/** 지금 범위의 API 클라이언트(범위 밖이면 전역 `api`) */
export function useApi(): ApiClient {
  return useContext(ScopeContext)?.client ?? api;
}

/** 지금 범위의 원격 이름(범위 밖이면 `null`) */
export function useApiScope(): string | null {
  return useContext(ScopeContext)?.remote ?? null;
}

/** 원격 `remote`의 API 바탕 경로(출처 뒤) */
export function remoteApiPath(remote: string) {
  return `/api/v1/remotes/${encodeURIComponent(remote)}/api`;
}

/** API WebSocket 주소(`path`는 `/watch?…`처럼 `/api/v1` 뒤). 원격 범위면 중계 주소다. */
export function wsUrl(path: string, remote: string | null = null) {
  const scheme = window.location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${window.location.host}${remote ? remoteApiPath(remote) : "/api/v1"}${path}`;
}

type ErrorBody = components["schemas"]["ErrorBody"];

function isErrorBody(body: unknown): body is ErrorBody {
  return (
    typeof body === "object" &&
    body !== null &&
    typeof (body as Partial<ErrorBody>).code === "string" &&
    typeof (body as Partial<ErrorBody>).message === "string"
  );
}

export function toApiError(status: number, body: unknown): ApiError {
  if (isErrorBody(body)) {
    return new ApiError(status, body.code, body.message, body.details);
  }
  // 프록시가 opld에 닿지 못하면 HTML 페이지로 답한다.
  const code = status === 502 || status === 503 || status === 504 ? "network" : "internal";
  return new ApiError(status, code, `HTTP ${status}`);
}

/** openapi-fetch의 결과에서 데이터를 꺼낸다. 오류 응답이면 `ApiError`를 던진다. */
export async function call<T>(
  request: Promise<{ data?: T; error?: unknown; response: Response }>,
): Promise<T> {
  let result;
  try {
    result = await request;
  } catch (error) {
    // 본문을 읽다 연결이 끊기면 fetch가 `onError` 밖에서 TypeError를 던진다.
    throw error instanceof TypeError ? new NetworkError(error) : error;
  }
  const { data, error, response } = result;
  if (!response.ok) {
    throw toApiError(response.status, error);
  }
  return data as T;
}
