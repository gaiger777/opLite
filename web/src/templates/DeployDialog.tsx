// 템플릿 배포(만들기 개편 CX-9): 템플릿 목록의 "배포"·VM 메뉴·VM 빌더의 템플릿 바탕이 연다. 내용은 작성기 서랍
// (`templates/create/DeployCreate.tsx` — VM 패널 묶음을 쓴다)이고 조각과 문구는 처음 열 때 받는다.
import { lazy, type RefObject, Suspense } from "react";

import type { Vm } from "@/api/types";

const DeployCreate = lazy(() =>
  import("@/templates/create/load").then((m) => m.loadDeployCreate()),
);

export function DeployDialog({
  template,
  onClose,
  returnFocus,
}: {
  template: Vm;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  return (
    <Suspense fallback={null}>
      <DeployCreate
        template={template}
        onClose={() => {
          onClose();
          returnFocus?.current?.focus();
        }}
      />
    </Suspense>
  );
}
