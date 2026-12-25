// 개인 설정(언어, 테마, 표의 칸, 대시보드 배치). 비밀값은 두지 않는다. 화면은 이 브라우저의 사본을 곧바로 읽고 쓰며, 사본은
// `prefsSync.ts`가 클러스터에 둔 사용자의 설정과 맞춘다(계획 161). 저장소를 쓸 수 없는 브라우저(사생활 보호 창 등)에서도 화면은
// 그대로 동작해야 하므로 실패는 무시한다.

/** 서버의 설정이 이 브라우저의 사본에 들어왔다(`window`의 이벤트). 로그인 전에 읽은 것(테마 등)을 다시 읽을 때다. */
export const PREFS_LOADED = "opl:prefs";

let beforeChange: (key: string) => boolean = () => true;

/** 화면이 설정을 바꾸기 바로 전에 부를 것(`prefsSync.ts`). 거짓이면 사본에 두지 않는다. */
export function setPrefListener(listener: (key: string) => boolean) {
  beforeChange = listener;
}

export function readPref(key: string): string | null {
  try {
    return window.localStorage.getItem(`opl.${key}`);
  } catch {
    return null;
  }
}

/** 사본만 바꾼다(`null`이면 지운다). 서버에 보낼 변경이 아니다. */
export function storePref(key: string, value: string | null) {
  try {
    if (value === null) {
      window.localStorage.removeItem(`opl.${key}`);
    } else {
      window.localStorage.setItem(`opl.${key}`, value);
    }
  } catch {
    // 저장하지 못해도 이번 화면에는 반영됐다.
  }
}

/** `prefix`로 시작하는 키 */
export function prefKeys(prefix: string): string[] {
  try {
    return Object.keys(window.localStorage)
      .filter((k) => k.startsWith(`opl.${prefix}`))
      .map((k) => k.slice("opl.".length));
  } catch {
    return [];
  }
}

export function writePref(key: string, value: string) {
  if (readPref(key) !== value && beforeChange(key)) {
    storePref(key, value);
  }
}

export function removePref(key: string) {
  if (readPref(key) !== null && beforeChange(key)) {
    storePref(key, null);
  }
}

/**
 * 사용자별 설정 `{user}.{key}`(한 브라우저를 여럿이 써도 남의 검색·보기가 넘어가지 않게). 없으면 예전의 공용 키
 * `{key}`를 한 번 옮긴다: 이 사용자 키로 쓰고 공용 키는 지운다.
 */
export function readUserPref(user: string, key: string): string | null {
  const own = readPref(`${user}.${key}`);
  if (own !== null) {
    return own;
  }
  const old = readPref(key);
  if (old !== null) {
    writePref(`${user}.${key}`, old);
    removePref(key);
  }
  return old;
}

export function writeUserPref(user: string, key: string, value: string) {
  writePref(`${user}.${key}`, value);
}
