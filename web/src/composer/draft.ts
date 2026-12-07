// 초안 넘기기(만들기 개편 설계 §9): 도우미·비슷하게·프리셋·첫 걸음 링크가 만들기 흐름에 값을 건네는 길. 값은 `sessionStorage`에
// 10분 두고 `?create=1&draft=<id>`가 한 번 받아 간다. 비밀(비밀번호·토큰·키)은 쓰지 않는다 — 받는 쪽 칸이 비어 "다시 입력"을 보인다.

const PREFIX = "composer:draft:";
/** 초안이 사는 시간 */
export const DRAFT_TTL_MS = 10 * 60 * 1000;

/** 이름이 이렇게 생긴 칸은 비밀로 보고 쓰지 않는다(`ssh_keys`처럼 공개 키 목록은 남는다). */
const SECRET =
  /(^|_|-)(password|passwd|passphrase|secret|token|hmac|private_key|privkey|secret_key|access_key|client_secret|bind_password|credentials?)($|_|-)/i;

interface Stored {
  kind: string;
  at: number;
  values: unknown;
}

/** 비밀로 보이는 키(`extra` 이름 포함)를 깊이 뺀 사본 */
export function withoutSecrets<T>(values: T, extra: readonly string[] = []): T {
  const strip = (value: unknown): unknown => {
    if (Array.isArray(value)) {
      return value.map(strip);
    }
    if (value && typeof value === "object") {
      return Object.fromEntries(
        Object.entries(value)
          .filter(([key]) => !SECRET.test(key) && !extra.includes(key))
          .map(([key, v]) => [key, strip(v)]),
      );
    }
    return value;
  };
  return strip(values) as T;
}

function sweep(now: number) {
  try {
    for (let i = sessionStorage.length - 1; i >= 0; i--) {
      const key = sessionStorage.key(i);
      if (!key?.startsWith(PREFIX)) {
        continue;
      }
      const at = (JSON.parse(sessionStorage.getItem(key) ?? "null") as Stored | null)?.at;
      if (typeof at !== "number" || now - at > DRAFT_TTL_MS) {
        sessionStorage.removeItem(key);
      }
    }
  } catch {
    // 깨진 값·저장소 없음: 둔다
  }
}

/**
 * 흐름 `kind`의 초안을 두고 id를 돌려준다(`?create=1&draft=<id>`에 싣는다). 비밀 칸과 `secrets`에 든 이름의 칸은 뺀다.
 * 저장할 수 없으면(사생활 모드·꽉 참) null — 부르는 쪽은 초안 없이 연다.
 */
export function putDraft(
  kind: string,
  values: unknown,
  { secrets = [], now = Date.now() }: { secrets?: readonly string[]; now?: number } = {},
): string | null {
  sweep(now);
  const id = Math.random().toString(36).slice(2, 10);
  const stored: Stored = { kind, at: now, values: withoutSecrets(values, secrets) };
  try {
    sessionStorage.setItem(PREFIX + id, JSON.stringify(stored));
    return id;
  } catch {
    return null;
  }
}

/** 초안을 한 번 받아 간다(받으면 지운다). 다른 흐름의 것·10분 지난 것·없는 것은 null. */
export function takeDraft<T = unknown>(kind: string, id: string, now = Date.now()): T | null {
  try {
    const raw = sessionStorage.getItem(PREFIX + id);
    if (raw === null) {
      return null;
    }
    const stored = JSON.parse(raw) as Stored;
    if (stored.kind !== kind) {
      return null;
    }
    sessionStorage.removeItem(PREFIX + id);
    return now - stored.at > DRAFT_TTL_MS ? null : (stored.values as T);
  } catch {
    return null;
  }
}

/** 도우미가 만들기 초안을 낼 수 있는지(서버 기능 — CX-12). 없으면 "말로 만들기"·"도우미로 채우기"·"작성기에서 열기"가 없다. */
export const AI_CREATE_DRAFT = "ai-create-draft";

/** 도우미 초안(만들기 요청 꼴 — CX-12)의 초안 종류: 흐름의 값 초안과 섞이지 않게 앞머리를 붙인다. */
export const assistantDraftKind = (kind: string) => `ai:${kind}`;

/** 받아 간 도우미 초안(id마다): 작성기가 다시 붙어도(개발 모드 두 번 그리기·목록을 다시 읽는 동안 비었다 다시 그림) 같은 값을 받는다 */
const takenAssistant = new Map<string, unknown>();

/** 흐름 `kind`의 도우미 초안을 받는다(`takeDraft` — 같은 id는 처음 받은 값을 다시 준다). */
export function takeAssistantDraft(kind: string, id: string): unknown {
  if (!takenAssistant.has(id)) {
    takenAssistant.set(id, takeDraft(assistantDraftKind(kind), id));
  }
  return takenAssistant.get(id) ?? null;
}
