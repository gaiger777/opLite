/* eslint-disable no-control-regex -- 제어 문자가 든 주소를 버리는 식이다 */
// 근거 링크 검사(계획 84 §5.6): 화면이 만드는 링크는 서버가 지은 근거 `href`뿐이고, 그것도 **같은 출처의 상대 경로**일 때만이다.
// 모델의 글에서 나온 주소는 어디에도 링크가 되지 않는다.

/**
 * 근거 `href`가 앱 안의 경로면 그 경로(`/vms/web?tab=metrics`)를, 아니면 null을 준다. `/`로 시작하는 경로만 받는다 —
 * 스킴(`javascript:`·`https:`)·프로토콜 상대(`//host`)·역슬래시·제어 문자·API 경로는 버린다.
 */
// 역슬래시·빈칸·제어 문자
const UNSAFE = /[\\\u0000-\u0020\u007f]/;

export function safeHref(href: unknown): string | null {
  if (typeof href !== "string" || href.length === 0 || href.length > 2048) {
    return null;
  }
  if (!href.startsWith("/") || href.startsWith("//") || UNSAFE.test(href)) {
    return null;
  }
  let url: URL;
  try {
    url = new URL(href, window.location.origin);
  } catch {
    return null;
  }
  if (url.origin !== window.location.origin || url.username || url.password) {
    return null;
  }
  // 풀고 난 경로가 `//host`가 되는 것(`/.//evil.example/x`·`/a/..//evil.example`·`/%2e//evil.example`)과 역슬래시·
  // 인코딩한 구분자(`%5c`·`%2f`)가 든 것은 버린다(리뷰 2 I6): 라우터에 넘긴 경로가 프로토콜 상대 주소로 읽혀 바깥으로
  // 나갈 수 있다. 근거 경로의 조각(이름·id)에는 그런 글자가 없다.
  if (
    url.pathname.includes("//") ||
    url.pathname.includes("\\") ||
    /%(5c|2f)/i.test(url.pathname)
  ) {
    return null;
  }
  // 화면 경로만: API·내려받기 주소로는 보내지 않는다
  if (url.pathname === "/api" || url.pathname.startsWith("/api/")) {
    return null;
  }
  return `${url.pathname}${url.search}${url.hash}`;
}
