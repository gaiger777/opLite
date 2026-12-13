// 지표 스트림(계획 100-4): watch 연결에 실려 오는 `metrics` 메시지를 차트 훅에 나눠 준다. 서버는 `crates/orbivisor-api/src/metrics_stream.rs`.
import { createContext } from "react";

import type { components } from "@/api/schema";

type HistoryReply = components["schemas"]["HistoryReply"];

export interface MetricsTarget {
  kind: "node" | "vm";
  id: string;
}

/** watch 연결로 오는 지표 메시지 */
export type MetricsMessage =
  | {
      type: "metrics";
      kind: "node" | "vm";
      id: string;
      at: number;
      /** 기록 칸 이름 → 값(차트 열과 같은 이름) */
      values: Record<string, number | null>;
    }
  | { type: "metrics-denied"; reason: string; targets: MetricsTarget[] }
  | { type: "metrics-gap" };

/** 구독자가 받는 것: 새 점(`first`면 이 연결에서 그 대상의 첫 점), 또는 틱을 놓침(`gap` — 한 번 다시 읽는다) */
export type MetricsEvent =
  | { type: "sample"; at: number; values: Record<string, number | null>; first: boolean }
  | { type: "gap" };

/** 구독 묶음이 바뀌면 이만큼 모아 한 번 보낸다 */
export const SUBSCRIBE_BATCH_MS = 100;

interface Entry {
  target: MetricsTarget;
  listeners: Set<(event: MetricsEvent) => void>;
  /** 이 연결에서 점을 받았다(구독이 확인됨) */
  confirmed: boolean;
  /** 서버가 거절했다(폴링으로 둔다) */
  denied: boolean;
}

const keyOf = (t: MetricsTarget) => `${t.kind}:${t.id}`;

/**
 * 구독 모으기. 차트 훅이 대상마다 구독하고(참조 수), 연결(`attach`)마다 전체 묶음을 `metrics-subscribe`로 보낸다. 대상이 "스트림 중"
 * (`streaming`)인 것은 이 연결에서 그 대상의 점을 받은 뒤부터 끊기거나 거절될 때까지다.
 */
export class MetricsHub {
  private entries = new Map<string, Entry>();
  private send: ((text: string) => void) | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private watchers = new Set<() => void>();

  subscribe(target: MetricsTarget, listener: (event: MetricsEvent) => void): () => void {
    const key = keyOf(target);
    let entry = this.entries.get(key);
    if (!entry) {
      entry = { target, listeners: new Set(), confirmed: false, denied: false };
      this.entries.set(key, entry);
      this.schedule();
    }
    entry.listeners.add(listener);
    return () => {
      const current = this.entries.get(key);
      if (!current) {
        return;
      }
      current.listeners.delete(listener);
      if (current.listeners.size === 0) {
        this.entries.delete(key);
        this.schedule();
        this.notify();
      }
    };
  }

  /** 새 연결이 열렸다: 지금 묶음을 바로 보낸다. */
  attach(send: (text: string) => void) {
    this.send = send;
    this.reset();
    clearTimeout(this.timer);
    this.timer = undefined;
    this.flush();
  }

  /** 연결이 끊겼다: 모두 폴링으로 */
  detach() {
    this.send = null;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.reset();
  }

  handle(message: MetricsMessage) {
    switch (message.type) {
      case "metrics": {
        const entry = this.entries.get(keyOf(message));
        if (!entry || entry.denied) {
          return;
        }
        const first = !entry.confirmed;
        entry.confirmed = true;
        if (first) {
          this.notify();
        }
        for (const listener of entry.listeners) {
          listener({ type: "sample", at: message.at, values: message.values, first });
        }
        return;
      }
      case "metrics-denied":
        for (const target of message.targets) {
          const entry = this.entries.get(keyOf(target));
          if (entry) {
            entry.denied = true;
            entry.confirmed = false;
          }
        }
        this.notify();
        return;
      case "metrics-gap":
        for (const entry of this.entries.values()) {
          for (const listener of entry.listeners) {
            listener({ type: "gap" });
          }
        }
        return;
    }
  }

  streaming(target: MetricsTarget): boolean {
    const entry = this.entries.get(keyOf(target));
    return entry !== undefined && entry.confirmed && !entry.denied;
  }

  /** `streaming`이 바뀔 수 있을 때 부른다(`useSyncExternalStore`) */
  watch = (onChange: () => void) => {
    this.watchers.add(onChange);
    return () => {
      this.watchers.delete(onChange);
    };
  };

  private reset() {
    for (const entry of this.entries.values()) {
      entry.confirmed = false;
      entry.denied = false;
    }
    this.notify();
  }

  private notify() {
    for (const onChange of this.watchers) {
      onChange();
    }
  }

  private schedule() {
    if (this.send === null || this.timer !== undefined) {
      return;
    }
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.flush();
    }, SUBSCRIBE_BATCH_MS);
  }

  private flush() {
    if (this.send === null) {
      return;
    }
    const targets = [...this.entries.values()].map((e) => e.target);
    this.send(JSON.stringify({ type: "metrics-subscribe", targets }));
  }
}

/** 이 클러스터의 watch 연결이 주는 모으기(원격 범위·`LiveProvider` 밖이면 없다 — 폴링만) */
export const MetricsContext = createContext<MetricsHub | null>(null);

/**
 * 1시간 기록 끝에 점 하나를 더한다. 점은 칸 `floor(at / step) * step`에 들어가고, 마지막 칸보다 앞이면 버리고(겹침), 몇 칸 건너뛰면 그 사이를
 * 비운다. 열에 없는 칸은 비운다. 늘어난 만큼 앞을 잘라 범위 길이를 지킨다. 요약(`stats`·`pct`)은 다음 다시 읽기까지 그대로다.
 */
export function appendPoint(
  series: HistoryReply,
  at: number,
  values: Record<string, number | null>,
): HistoryReply {
  const step = series.step_ms;
  const length = Math.max(0, ...Object.values(series.columns).map((c) => c.avg.length));
  const next = series.start + length * step;
  const slot = Math.floor(at / step) * step;
  const skipped = (slot - next) / step;
  if (step <= 0 || length === 0 || slot < next || skipped >= length) {
    return series;
  }
  const push = (column: (number | null)[], value: number | null) => [
    ...column,
    ...Array<null>(skipped).fill(null),
    value,
  ];
  const drop = skipped + 1;
  const columns: HistoryReply["columns"] = {};
  for (const [field, cf] of Object.entries(series.columns)) {
    const value = values[field] ?? null;
    columns[field] = {
      ...cf,
      avg: push(cf.avg, value).slice(drop),
      ...(cf.max && cf.max.length > 0 ? { max: push(cf.max, value).slice(drop) } : {}),
      ...(cf.min && cf.min.length > 0 ? { min: push(cf.min, value).slice(drop) } : {}),
    };
  }
  return { ...series, start: series.start + drop * step, columns };
}
