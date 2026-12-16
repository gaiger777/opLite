/**
 * 벽시계 시험의 예산(계획 111-1). `pnpm test`는 작업자 여럿이 CPU를 나눠 같은 일의 시간이 몇 배로 흔들리므로(맵 시험·경로
 * 시험이 전체 묶음에서만 간헐 실패) 넉넉한 값으로 보고, 이 Mac 기록의 엄격한 예산은 `pnpm test:perf`(`PERF=1`, 파일 하나씩
 * 차례로)에서만 본다. CI도 넉넉한 값이다.
 */
export function budget(strict: number, loose: number): number {
  return import.meta.env.PERF && !import.meta.env.CI ? strict : loose;
}

/**
 * 늦게 받는 화면 조각을 기다리는 한도. 첫 import는 vite가 그 자리에서 변환하므로 바쁜 작업자에서는 몇 초가 걸린다.
 */
export const LAZY_PAGE_MS = 15_000;
