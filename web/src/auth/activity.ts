// 사용자 활동(계획 127 — 유휴 세션 끊기): 키·포인터·휠·터치 입력의 마지막 시각. 캡처 단계에서 들어 콘솔 화면(noVNC가
// 이벤트 전파를 막는다)의 입력도 활동이다. 입력이 1분 넘게 없으면 API 요청에 `Orbivisor-Idle: 1`을 달아 서버가 자동 새로
// 고침을 활동으로 치지 않게 한다. 마지막 입력 시각은 localStorage로 탭끼리 나눈다 — 쓰지 않는 탭이 다른 탭에서 일하는
// 사용자를 로그아웃시키지 않게(세션은 브라우저에 하나다).

/** 이만큼 입력이 없으면 보내는 요청을 자동 새로 고침으로 본다(ms) */
export const IDLE_AFTER_MS = 60_000;

/** 서버가 활동으로 치지 않는 요청의 머리글(서버 `auth::IDLE_HEADER`) */
export const IDLE_HEADER = "Orbivisor-Idle";

const EVENTS = ["keydown", "pointerdown", "pointermove", "wheel", "touchstart"] as const;

/** 탭끼리 나누는 마지막 입력 시각의 localStorage 키 */
const SHARED_KEY = "orbivisor.lastActivity";
/** 나누는 값을 이보다 자주 쓰지 않는다(ms — 포인터 움직임마다 쓰지 않게) */
const SHARE_EVERY_MS = 5_000;

let lastInput = Date.now();
let shared = 0;

/** 지금 입력이 있었다 */
export function markActive(now = Date.now()) {
  lastInput = now;
  if (Math.abs(now - shared) >= SHARE_EVERY_MS) {
    shared = now;
    try {
      localStorage.setItem(SHARED_KEY, String(now));
    } catch {
      // 저장소를 못 쓰면 이 탭의 값만 쓴다.
    }
  }
}

/** 마지막 입력 시각(ms) — 이 탭과 다른 탭 가운데 늦은 것 */
export function lastActivity(): number {
  let other = 0;
  try {
    other = Number(localStorage.getItem(SHARED_KEY)) || 0;
  } catch {
    // 위와 같다.
  }
  return Math.max(lastInput, other);
}

/** 입력이 `IDLE_AFTER_MS`보다 오래 없었다 */
export function isIdle(now = Date.now()): boolean {
  return now - lastActivity() > IDLE_AFTER_MS;
}

if (typeof window !== "undefined") {
  for (const name of EVENTS) {
    window.addEventListener(name, () => markActive(), { capture: true, passive: true });
  }
}
