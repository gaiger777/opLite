/**
 * 원본 하나의 마법사 단계 부품이 받는 것(계획 80 §5). `onStep`은 원본의 단계 표(`sources.ts`의 `steps`)에서 지금 단계의
 * 번호를 알리고(위 단계 표시), `onBack`은 첫 단계에서 "뒤로"를 누르면 원본 고르기로 돌아간다.
 */
export interface FlowProps {
  onBack(): void;
  onStep(index: number): void;
}
