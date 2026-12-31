// 팝업 크기 단계(계획 85 — 사용자: "화면은 큰데 팝업 사이즈는 작다"). 대화상자·서랍의 폭은 여기 한 곳에서만 정한다: 화면마다
// `max-w-…`를 따로 쓰지 않고 단계를 고른다(`sizes.test.ts`가 지킨다). 폭은 clamp(최소, 화면 비율, 최대)로 화면을 따라 커지고,
// 휴대폰(sm 미만)에서는 지금처럼 화면 폭을 채운다. 높이는 내용만큼(최대 90svh) — 본문이 스크롤하고 머리·단추 줄은 남는다.

/**
 * 대화상자 크기 단계.
 * - `sm` 확인·짧은 알림
 * - `md` 짧은 폼(칸 4개 이하) — 기본
 * - `lg` 칸 5~12개의 폼(넓어지면 단순한 칸은 두 줄로 나란히), 두 칸 내용
 * - `xl` 자료가 많은 것(표·차트·전후 비교·미리 보기·YAML·로그)
 * - `full` 마법사·콘솔
 */
export type DialogSize = "sm" | "md" | "lg" | "xl" | "full";

export const DIALOG_SIZE: Record<DialogSize, string> = {
  sm: "sm:max-w-[clamp(22rem,26vw,28rem)]",
  md: "sm:max-w-[clamp(26rem,34vw,36rem)]",
  lg: "sm:max-w-[clamp(36rem,50vw,56rem)]",
  // 스크린샷으로 맞춤: 70vw는 1920에서 1344px — 짧은 YAML·표에는 너무 넓었다
  xl: "sm:max-w-[clamp(48rem,62vw,84rem)]",
  full: "sm:max-w-[min(96vw,110rem)] sm:min-h-[80svh]",
};

/**
 * 옆 서랍 크기 단계(왼쪽·오른쪽 서랍만 — 아래에서 올라오는 서랍은 화면 폭이다).
 * 폭은 `--sheet-w`에 두고 `ui/sheet`가 쓴다: 오른쪽 서랍은 사용자가 끌어 바꾼 폭이 이것을 이긴다(`components/resize`).
 * - `sm` 메뉴·짧은 목록 / `md` 미리 보기·알림 / `lg` 폼(만들기·고치기) / `xl` 상세(표·탭) / `full` 큰 그림(인프라 지도)
 */
export type SheetSize = "sm" | "md" | "lg" | "xl" | "full";

export const SHEET_SIZE: Record<SheetSize, string> = {
  sm: "sm:[--sheet-w:clamp(18rem,22vw,24rem)]",
  md: "sm:[--sheet-w:clamp(24rem,30vw,32rem)]",
  lg: "sm:[--sheet-w:clamp(35rem,40vw,48rem)]",
  xl: "sm:[--sheet-w:clamp(40rem,55vw,72rem)]",
  full: "sm:[--sheet-w:min(92vw,100rem)]",
};
