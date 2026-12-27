// 미리 보기 단추는 창을 열 때 받는다(부품과 문구 — 목록 화면의 조각을 키우지 않게).
import { lazy, Suspense } from "react";

import type { RehearseProps } from "@/rehearsal/RehearseButton";

const Button = lazy(async () => {
  const [m] = await Promise.all([
    import("@/rehearsal/RehearseButton"),
    import("@/rehearsal/strings").then((s) => s.loadRehearsalStrings()),
    // 옮기지 못하는 까닭의 문구
    import("@/capacity/strings").then((s) => s.loadCapacityStrings()),
  ]);
  return { default: m.RehearseButton };
});

export function Rehearse(props: RehearseProps) {
  return (
    <Suspense fallback={null}>
      <Button {...props} />
    </Suspense>
  );
}
