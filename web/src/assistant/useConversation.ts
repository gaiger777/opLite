// 대화 하나의 상태: 기록을 읽고(`GET …/{id}`), 차례가 도는 동안만 흐름(SSE)을 열어 줄이기(`reducer.ts`)에 먹인다. 흐름이
// `turn_end` 없이 닫히면(서버가 권한을 다시 보며 닫는다·연결이 끊김) 마지막 `seq` 뒤부터 다시 잇고, 403·404면 멈추고 알린다.
import { useCallback, useEffect, useRef, useState } from "react";

import { api, ApiError, call } from "@/api/client";
import type { AiProposal, AiSeqEvent } from "@/assistant/api";
import { type ConversationState, EMPTY, reduce, reduceAll, withCard } from "@/assistant/reducer";
import { readStream } from "@/assistant/sse";

/** 흐름이 잇달아 실패할 때 다시 잇는 횟수 */
export const RECONNECTS = 6;

/** 다시 잇기 전에 기다리는 시간(ms) — 시험이 줄인다 */
export const timing = { backoff: (attempt: number) => Math.min(500 * 2 ** attempt, 8000) };

export interface Conversation {
  state: ConversationState;
  /** 기록을 읽는 중 */
  loading: boolean;
  /** 기록을 읽지 못했거나 흐름을 더 볼 수 없다(403·404·잇달아 실패) */
  error: unknown;
  /** 내용 없이 메타만(admin이 남의 대화를 볼 때) */
  metaOnly: boolean;
  /** 주인의 사용자 이름(기록을 읽은 뒤) */
  owner: string | null;
  /** 흐름이 끊겨 다시 잇는 중 */
  reconnecting: boolean;
  /** 방금 보낸 질문의 차례를 따라간다(202 뒤) */
  follow(): void;
  /** 승인·거절의 답으로 온 새 카드 */
  setCard(proposal: AiProposal): void;
}

interface Box {
  id: string | null;
  state: ConversationState;
  loading: boolean;
  error: unknown;
  metaOnly: boolean;
  owner: string | null;
  reconnecting: boolean;
}

const fresh = (id: string | null): Box => ({
  id,
  state: EMPTY,
  loading: id !== null,
  error: null,
  metaOnly: false,
  owner: null,
  reconnecting: false,
});

export function useConversation(id: string | null): Conversation {
  // 상태는 대화 id와 함께 든다: 대화를 바꾸면 앞 대화의 것은 버려진다(늦게 온 답이 새 대화에 섞이지 않는다)
  const [box, setBox] = useState<Box>(() => fresh(id));
  const shown = box.id === id ? box : fresh(id);
  const ref = useRef<ConversationState>(EMPTY);
  const [run, setRun] = useState<{ id: string; n: number } | null>(null);
  const patch = useCallback(
    (of: string | null, change: Partial<Box>) =>
      setBox((old) => ({ ...(old.id === of ? old : fresh(of)), ...change })),
    [],
  );

  useEffect(() => {
    ref.current = EMPTY;
    if (id === null) {
      return;
    }
    const abort = new AbortController();
    void (async () => {
      try {
        const view = await call(
          api.GET("/ai/conversations/{id}", { params: { path: { id } }, signal: abort.signal }),
        );
        if (abort.signal.aborted) {
          return;
        }
        ref.current = { ...reduceAll(view.events), running: view.running };
        patch(id, {
          state: ref.current,
          metaOnly: view.meta_only === true,
          owner: view.meta.owner,
          loading: false,
        });
        if (view.running) {
          setRun((r) => ({ id, n: (r?.n ?? 0) + 1 }));
        }
      } catch (err) {
        if (!abort.signal.aborted) {
          patch(id, { error: err, loading: false });
        }
      }
    })();
    return () => abort.abort();
  }, [id, patch]);

  useEffect(() => {
    // 기록을 읽은 그 대화의 흐름만 연다(대화를 바꾼 직후에는 기록이 먼저다)
    if (id === null || run?.id !== id) {
      return;
    }
    const abort = new AbortController();
    const { signal } = abort;
    const put = (next: ConversationState, change: Partial<Box> = {}) => {
      ref.current = next;
      patch(id, { state: next, ...change });
    };
    const stop = (error: unknown) =>
      put({ ...ref.current, running: false }, { reconnecting: false, error });
    void (async () => {
      let failures = 0;
      while (!signal.aborted) {
        try {
          await readStream(
            id,
            ref.current.lastSeq,
            (event: AiSeqEvent) => {
              failures = 0;
              put(reduce(ref.current, event), { reconnecting: false });
              return event.event.type === "turn_end";
            },
            signal,
          );
        } catch (err) {
          if (signal.aborted) {
            return;
          }
          // 권한을 잃었거나(403) 대화가 없어졌다(404) — 다시 잇지 않는다. 401은 로그인으로 보낸다.
          if (err instanceof ApiError && [401, 403, 404].includes(err.status)) {
            stop(err);
            return;
          }
        }
        if (signal.aborted) {
          return;
        }
        if (!ref.current.running) {
          patch(id, { reconnecting: false });
          return;
        }
        // `turn_end` 없이 닫혔다: 마지막 `seq` 뒤부터 다시 잇는다
        failures += 1;
        if (failures > RECONNECTS) {
          stop(new ApiError(0, "ai_stream_lost", "the answer stream was lost"));
          return;
        }
        patch(id, { reconnecting: true });
        await new Promise((resolve) => setTimeout(resolve, timing.backoff(failures - 1)));
      }
    })();
    return () => abort.abort();
  }, [id, run, patch]);

  const follow = useCallback(() => {
    if (id === null) {
      return;
    }
    ref.current = { ...ref.current, running: true };
    patch(id, { state: ref.current, error: null });
    setRun((r) => ({ id, n: (r?.n ?? 0) + 1 }));
  }, [id, patch]);
  const setCard = useCallback(
    (proposal: AiProposal) => {
      ref.current = withCard(ref.current, proposal);
      patch(id, { state: ref.current });
    },
    [id, patch],
  );
  return {
    state: shown.state,
    loading: shown.loading,
    error: shown.error,
    metaOnly: shown.metaOnly,
    owner: shown.owner,
    reconnecting: shown.reconnecting,
    follow,
    setCard,
  };
}
