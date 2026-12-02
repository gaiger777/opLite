// 자원 줄의 높이(대시보드 2차 리뷰 1): 카드와, 카드 조각을 받는 동안의 빈 칸(`DashboardPage`의 Suspense 자리)이 **같은 상수**를
// 쓴다 — 조각이 도착할 때 아래 위젯이 밀리지 않게. 카드의 최소 높이는 숫자 사실이 두 줄일 때(스토리지 — 전체 용량·할당·사용·할당
// 대비 사용)의 높이다: 휴대폰(지금 값·막대·사실 넷이 한 줄씩) 10.6rem, 그 위(차트 포함) 23.5rem. 늦게 받는 조각이 아니라 첫
// 묶음에 든다(문자열뿐이다).

/** 카드 하나의 최소 높이 */
export const RESOURCE_CARD_MIN = "min-h-[10.6rem] md:min-h-[23.5rem]";

/**
 * 줄 전체의 높이: 휴대폰·좁은 화면은 2×2(카드 둘 + 틈 — 휴대폰 틈 0.5rem, 그 위 0.75rem), 넓은 화면(xl~)은 한 줄.
 * `ResourcesWidget`의 격자(`grid-cols-2 gap-2 md:gap-3 xl:grid-cols-4`)와 짝이다.
 */
export const RESOURCE_ROW_HOLD =
  "h-[calc(2*10.6rem+0.5rem)] md:h-[calc(2*23.5rem+0.75rem)] xl:h-[23.5rem]";
