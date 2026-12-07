// 최근에 만든 것(만들기 판의 "비슷하게" — 설계 §8). 브라우저 `prefs`에 사용자마다 다섯까지 둔다(`{user}.created`). 최근 본 것·즐겨찾기
// (`lib/recent.ts`)와 같은 저장 규약이지만 따로 둔다 — 그 모듈은 첫 화면 묶음에 있어 늦은 조각이 부르면 첫 화면 조각이 쪼개진다.
import { readPref, writePref } from "@/lib/prefs";

/** 최근에 만든 것 하나. `kind`는 만들기 흐름 종류(`composer/catalog.ts`의 id), `key`는 `?from=`에 싣는 값. */
export interface CreatedRef {
  kind: string;
  key: string;
  name: string;
}

export const MAX_CREATED = 5;

const key = (user: string) => `${user}.created`;

function valid(value: unknown): value is CreatedRef {
  return (
    typeof value === "object" &&
    value !== null &&
    "kind" in value &&
    typeof value.kind === "string" &&
    "key" in value &&
    typeof value.key === "string" &&
    "name" in value &&
    typeof value.name === "string"
  );
}

export function readCreated(user: string): CreatedRef[] {
  try {
    const value: unknown = JSON.parse(readPref(key(user)) ?? "[]");
    return Array.isArray(value) ? value.filter(valid).slice(0, MAX_CREATED) : [];
  } catch {
    return [];
  }
}

/** 만든 것을 맨 앞에 넣는다(같은 종류·키는 앞으로 옮긴다). 다섯까지 둔다. 만들기 흐름이 만든 뒤 부른다. */
export function pushCreated(user: string, ref: CreatedRef) {
  const next = [
    ref,
    ...readCreated(user).filter((r) => r.kind !== ref.kind || r.key !== ref.key),
  ].slice(0, MAX_CREATED);
  writePref(key(user), JSON.stringify(next));
}
