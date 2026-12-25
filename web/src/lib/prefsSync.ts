// 화면 설정 맞추기(계획 161): 클러스터에 둔 사용자의 설정과 이 브라우저의 사본(`prefs.ts`)을 맞춘다. 로그인할 때 서버의 것을 받아
// 사본에 넣고, 화면이 바꾼 이름만 모아서 보낸다. 보내지 못한 변경은 사본에 적어 두었다가(`sync.<사용자>`) 다음에 보낸다 — 서버가 닿지
// 않거나 옛 판이 섞인 클러스터(409)에서도 화면은 앞처럼 브라우저의 사본으로 돈다.
import { api, ApiError, call } from "@/api/client";
import type { components } from "@/api/schema";
import { PREFS_LOADED, prefKeys, readPref, setPrefListener, storePref } from "@/lib/prefs";

/** 로그인 전에도 읽어 사용자 id 없이 두는 이름. 사본은 마지막에 로그인한 사용자(`OWNER_KEY`)의 것이다. */
const COMMON: readonly string[] = [
  "theme",
  "density",
  "language",
  "guides",
  "topology.mode",
  "seen.failedTasks",
  "seen.alerts",
];

/** 서버의 상한(`orbivisor_types::user_prefs`, 바이트). 넘는 것은 이 브라우저에만 둔다. */
const MAX_NAME = 200;
const MAX_VALUE = 16 * 1024;
const FLUSH_MS = 1000;
const READ_TIMEOUT_MS = 2000;
const WRITE_TIMEOUT_MS = 5000;

/** 공용 이름의 사본의 주인(User id) */
const OWNER_KEY = "sync";
const stateKey = (id: string) => `sync.${id}`;

interface SyncState {
  /** 서버의 설정을 한 번이라도 받았다. 그 뒤로 서버에 없는 이름은 다른 곳에서 지운 것이다. */
  synced: boolean;
  /**
   * 아직 서버에 넣지 못한 이름 → 바꾸기 전에 알던 서버의 값(없었으면 `null`). 다음 로그인 때 서버의 값이 이것과 다르면 그새 다른
   * 곳에서 바꾼 것이라 서버를 따른다.
   */
  dirty: Record<string, string | null>;
}

type Preferences = components["schemas"]["Preferences"];

/** 지금 로그인한 사용자 */
let user: string | null = null;
/** 로그인하기 전에(로그인 화면에서) 고른 이름. 방금 고른 것이라 서버의 것보다 앞선다. */
const chosen = new Set<string>();
let timer: ReturnType<typeof setTimeout> | undefined;
let sending: Promise<void> = Promise.resolve();
/** 시작한 보내기의 수와 아직 답을 받지 못한 수 */
let started = 0;
let active = 0;

function readState(id: string): SyncState {
  try {
    const v = JSON.parse(readPref(stateKey(id)) ?? "null") as Partial<SyncState> | null;
    return { synced: v?.synced === true, dirty: { ...v?.dirty } };
  } catch {
    return { synced: false, dirty: {} };
  }
}

const writeState = (id: string, state: SyncState) => storePref(stateKey(id), JSON.stringify(state));

const keyOf = (id: string, name: string) => (COMMON.includes(name) ? name : `${id}.${name}`);

const bytes = (text: string) => new TextEncoder().encode(text).length;

const fits = (name: string, value: string | null) =>
  bytes(name) <= MAX_NAME && bytes(value ?? "") <= MAX_VALUE;

setPrefListener((key) => {
  if (user === null) {
    if (COMMON.includes(key)) {
      chosen.add(key);
    }
    return true;
  }
  const common = COMMON.includes(key);
  // 다른 탭이 다른 사용자로 로그인했다. 이 탭이 그 사용자의 테마·언어를 바꾸지 않게 한다.
  if (common && readPref(OWNER_KEY) !== user) {
    return false;
  }
  const own = `${user}.`;
  const name = common ? key : key.startsWith(own) ? key.slice(own.length) : null;
  if (name !== null) {
    const state = readState(user);
    if (!Object.hasOwn(state.dirty, name)) {
      writeState(user, { ...state, dirty: { ...state.dirty, [name]: readPref(key) } });
    }
    schedule();
  }
  return true;
});

function schedule() {
  clearTimeout(timer);
  timer = setTimeout(() => void flushPrefs(), FLUSH_MS);
}

/** 서버에 둔 내 설정. 받지 못하면 `null`(이 브라우저의 사본으로 돈다). */
export async function fetchPrefs(): Promise<Preferences | null> {
  try {
    const signal = AbortSignal.timeout(READ_TIMEOUT_MS);
    return await call(api.GET("/auth/preferences", { signal }));
  } catch {
    return null;
  }
}

/** 사용자 `id`가 로그인했다: 서버의 설정을 사본에 넣는다. 화면을 그리기 전에 부른다. */
export function applyPrefs(id: string, server: Preferences | null) {
  const owner = readPref(OWNER_KEY);
  const state = readState(id);
  const picked = [...chosen];
  chosen.clear();
  // 앞 사용자의 테마·언어는 물려받지 않는다. 주인을 모르는 사본(계획 161 전)은 이 사용자의 것으로 본다.
  if (owner !== null && owner !== id) {
    for (const name of COMMON) {
      delete state.dirty[name];
      if (!picked.includes(name)) {
        storePref(name, null);
      }
    }
  }
  storePref(OWNER_KEY, id);
  // 요청 사이에 다른 탭이 다른 사용자로 로그인했으면 남의 설정이다.
  if (server?.user === id) {
    merge(id, state, server.values, picked);
    state.synced = true;
  } else {
    for (const name of picked) {
      state.dirty[name] ??= null;
    }
  }
  writeState(id, state);
  user = id;
  if (Object.keys(state.dirty).length > 0) {
    schedule();
  }
  window.dispatchEvent(new Event(PREFS_LOADED));
}

/** 서버의 값과 사본을 합친다: 사본에 값을 넣고 `state.dirty`에 보낼 이름만 남긴다. */
function merge(id: string, state: SyncState, values: Preferences["values"], picked: string[]) {
  const names = new Set([
    ...Object.keys(values),
    ...COMMON,
    ...prefKeys(`${id}.`).map((key) => key.slice(id.length + 1)),
    ...Object.keys(state.dirty),
  ]);
  const dirty: SyncState["dirty"] = {};
  for (const name of names) {
    const key = keyOf(id, name);
    const local = readPref(key);
    const remote = Object.hasOwn(values, name) ? values[name]! : null;
    const mine =
      picked.includes(name) ||
      // 서버에 없던 설정은 처음 맞출 때 올린다.
      (!state.synced && remote === null) ||
      (Object.hasOwn(state.dirty, name) && state.dirty[name] === remote);
    if (local === remote) {
      continue;
    }
    if (mine) {
      dirty[name] = remote;
    } else {
      storePref(key, remote);
    }
  }
  state.dirty = dirty;
}

async function send(keepalive: boolean) {
  const id = user;
  if (id === null) {
    return;
  }
  const values = Object.fromEntries(
    Object.keys(readState(id).dirty)
      .map((name) => [name, readPref(keyOf(id, name))] as const)
      .filter(([name, value]) => fits(name, value)),
  );
  const names = Object.keys(values);
  // 그새 다른 탭이 다른 사용자로 로그인했으면 공용 이름은 그 사용자의 것이다.
  if (names.length === 0 || readPref(OWNER_KEY) !== id) {
    return;
  }
  const seq = ++started;
  const alone = active === 0;
  active += 1;
  const patch = async (part: Record<string, string | null>) => {
    const signal = AbortSignal.timeout(WRITE_TIMEOUT_MS);
    const body = { user: id, values: part };
    await call(api.PATCH("/auth/preferences", { body, signal, keepalive }));
    // 겹친 보내기는 어느 것이 나중에 닿았는지 모른다. 적어 둔 채 다시 보낸다.
    if (alone && seq === started) {
      settle(id, part);
    } else {
      schedule();
    }
  };
  try {
    await patch(values);
  } catch (e) {
    // 모두 더해 상한을 넘으면 하나씩 보내 들어가는 것은 넣는다(줄이는 변경도 있다).
    if (e instanceof ApiError && e.code === "preferences_too_large" && names.length > 1) {
      for (const name of names) {
        await patch({ [name]: values[name]! }).catch(() => {});
      }
    }
    // 적어 둔 이름은 다음 변경이나 다음 로그인 때 다시 보낸다.
  } finally {
    active -= 1;
  }
}

/** 서버에 넣은 `sent`를 적어 둔 것에서 뺀다. 보내는 동안 또 바뀐 것은 남긴다. */
function settle(id: string, sent: Record<string, string | null>) {
  const state = readState(id);
  for (const [name, value] of Object.entries(sent)) {
    if (readPref(keyOf(id, name)) === value) {
      delete state.dirty[name];
    } else {
      state.dirty[name] = value;
    }
  }
  writeState(id, state);
}

/** 모아 둔 변경을 보낸다. 앞의 보내기가 끝난 뒤에 보내 옛 값이 나중에 닿지 않게 한다. */
export function flushPrefs(): Promise<void> {
  clearTimeout(timer);
  sending = sending.then(() => send(false));
  return sending;
}

/** 로그아웃했거나 세션이 끝났다. 사본은 그대로 둔다(로그인 화면의 테마·언어). */
export function stopPrefs() {
  clearTimeout(timer);
  user = null;
}

// 창을 닫거나 다른 탭으로 가면 기다리지 않고 보낸다.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") {
    clearTimeout(timer);
    void send(true);
  }
});
