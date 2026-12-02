// 대화 흐름(SSE) 읽기(계획 84 §8.1). `EventSource`는 응답 상태(403·404)를 알려 주지 않아 `fetch`로 읽는다: 다시 이을 때
// `Last-Event-ID`와 `?after=`를 함께 보내고, 서버가 흐름을 닫으면(권한 다시 보기) 부른 쪽이 다시 잇는다.
import { currentAuthEpoch, reportUnauthorized, toApiError } from "@/api/client";
import type { AiEvent, AiSeqEvent } from "@/assistant/api";

/** SSE 한 줄(과 이벤트 하나의 `data` 합)의 최대 글자 수 — 넘으면 흐름을 버린다 */
export const MAX_SSE_LINE = 1 << 20;

export interface SseMessage {
  id?: string;
  data: string;
}

/** 글 조각을 SSE 이벤트로(조각 경계는 아무 데나). 주석 줄(`:` — keep-alive)은 버린다. */
export function createSseParser() {
  let buffer = "";
  let id: string | undefined;
  let data: string[] = [];
  return {
    push(chunk: string): SseMessage[] {
      buffer += chunk;
      const out: SseMessage[] = [];
      for (;;) {
        const end = buffer.search(/\r\n|\n|\r/);
        if (end < 0) {
          break;
        }
        // 조각 끝의 `\r`은 다음 조각의 `\n`과 한 줄 끝일 수 있다
        if (buffer[end] === "\r" && end === buffer.length - 1) {
          break;
        }
        const line = buffer.slice(0, end);
        buffer = buffer.slice(end + (buffer.startsWith("\r\n", end) ? 2 : 1));
        if (line === "") {
          if (data.length > 0) {
            out.push({ ...(id !== undefined && { id }), data: data.join("\n") });
          }
          id = undefined;
          data = [];
          continue;
        }
        if (line.startsWith(":")) {
          continue;
        }
        const colon = line.indexOf(":");
        const field = colon < 0 ? line : line.slice(0, colon);
        const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
        if (field === "data") {
          data.push(value);
          if (data.reduce((n, d) => n + d.length, 0) > MAX_SSE_LINE) {
            throw new Error("SSE event too large");
          }
        } else if (field === "id") {
          id = value;
        }
      }
      if (buffer.length > MAX_SSE_LINE) {
        throw new Error("SSE line too large");
      }
      return out;
    },
  };
}

/** SSE 이벤트 하나를 번호 붙은 흐름 이벤트로(꼴이 아니면 null) */
export function toSeqEvent(message: SseMessage): AiSeqEvent | null {
  const seq = Number(message.id);
  if (!Number.isSafeInteger(seq) || seq < 0) {
    return null;
  }
  try {
    const event = JSON.parse(message.data) as AiEvent;
    return typeof event === "object" && event !== null && typeof event.type === "string"
      ? { seq, event }
      : null;
  } catch {
    return null;
  }
}

/**
 * 대화 흐름을 `after` 뒤부터 읽어 이벤트마다 `onEvent`를 부른다. `onEvent`가 참을 돌려주면(차례 끝) 흐름을 닫고 끝낸다.
 * 서버가 닫아도 끝난다(부른 쪽이 다시 잇는다). 응답이 오류면 `ApiError`를 던진다.
 */
export async function readStream(
  conversation: string,
  after: number,
  onEvent: (event: AiSeqEvent) => boolean,
  signal: AbortSignal,
): Promise<void> {
  const sentAt = currentAuthEpoch();
  const response = await fetch(
    `${window.location.origin}/api/v1/ai/conversations/${encodeURIComponent(conversation)}/stream?after=${after}`,
    {
      headers: { Accept: "text/event-stream", "Last-Event-ID": String(after) },
      credentials: "same-origin",
      cache: "no-store",
      signal,
    },
  );
  if (!response.ok) {
    if (response.status === 401) {
      reportUnauthorized(sentAt);
    }
    throw toApiError(response.status, await response.json().catch(() => null));
  }
  if (!response.body) {
    return;
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const parser = createSseParser();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) {
        return;
      }
      for (const message of parser.push(decoder.decode(value, { stream: true }))) {
        const event = toSeqEvent(message);
        if (event && onEvent(event)) {
          return;
        }
      }
    }
  } finally {
    void reader.cancel().catch(() => {});
  }
}
