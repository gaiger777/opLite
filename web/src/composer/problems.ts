// 작성기의 문제(만들기 개편 설계 §4.4 — VM 빌더의 `Problem` 그대로 옮김): 흐름의 순수 함수 `problems(v, ctx)`가 돌려주고,
// 패널·rail이 같은 목록을 보인다. `error`는 만들기를 막고(누르면 첫 문제로), `warn`은 알리기만 한다.

export interface Problem {
  /** 패널(칸) id, 또는 흐름이 정한 그 밖의 자리(VM: `name`·`quota`·`spec`) */
  at: string;
  /** 번역 키(브라우저) 또는 서버 오류 `code` */
  key: string;
  values?: Record<string, string | number>;
  /** 서버가 준 설명(서버 문제만) */
  message?: string;
  level: "error" | "warn";
  source: "browser" | "server";
  /** 고칠 칸(브라우저 문제 — 작성기는 그 패널의 고르기 창을 열고 이 id의 칸에 초점) */
  field?: string;
}

/** 가장 나쁜 수준(패널 테두리) — 문제가 없으면 없음 */
export function worst(list: readonly Problem[]): Problem["level"] | undefined {
  return list.some((p) => p.level === "error") ? "error" : list.length > 0 ? "warn" : undefined;
}

/** 만들기를 막는 첫 문제 */
export function blocking(list: readonly Problem[]): Problem | null {
  return list.find((p) => p.level === "error") ?? null;
}

/** 문제의 자리(id `id`인 요소)를 보이게 하고 초점을 준다. */
export function focusProblem(id: string): void {
  const el = document.getElementById(id);
  el?.scrollIntoView?.({ block: "nearest" });
  el?.focus();
}
