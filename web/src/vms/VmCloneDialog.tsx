// VM 복제(만들기 개편 CX-9): VM 메뉴·상세 머리·팔레트의 "복제"가 연다. 내용은 빠른 카드(`templates/create/CloneCard.tsx` — 조각과
// 문구는 처음 열 때 받는다, VM 목록이 첫 화면이라)를 대화상자에 둔다. 원본은 지금 상태(켜져 있어도 된다)나 `ready` 스냅샷이다.
import { lazy, type RefObject, Suspense } from "react";
import { useTranslation } from "react-i18next";

import type { Vm, Volume } from "@/api/types";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";

const CloneCard = lazy(() => import("@/templates/create/load").then((m) => m.loadCloneCard()));

/**
 * 서버의 `vm_node`처럼 복제 Task가 돌 노드: 고정한 노드, 놓인 노드, 첫 디스크 볼륨의 노드, 요청을 받는
 * 노드(접속한 노드) 순. 볼륨 목록이나 접속한 노드를 아직 몰라 정할 수 없으면 undefined.
 */
export function cloneNode(
  vm: Vm,
  volumes: readonly Volume[] | undefined,
  here: string | undefined,
): string | undefined {
  const placed = vm.spec.node ?? vm.status.node;
  if (placed) {
    return placed;
  }
  const first = vm.spec.disks?.[0]?.volume;
  if (first !== undefined) {
    if (volumes === undefined) {
      return undefined;
    }
    const node = volumes.find((v) => v.name === first)?.status.node;
    if (node) {
      return node;
    }
  }
  return here;
}

/** VM 복제 대화상자(빠른 카드). 열 때만 그린다. */
export function VmCloneDialog({
  vm,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        aria-describedby={undefined}
        onCloseAutoFocus={(e) => {
          if (returnFocus?.current) {
            e.preventDefault();
            returnFocus.current.focus();
          }
        }}
      >
        <DialogTitle className="sr-only">{t("clone.title", { name: vm.name })}</DialogTitle>
        <Suspense fallback={null}>
          <CloneCard vm={vm} onClose={onClose} />
        </Suspense>
      </DialogContent>
    </Dialog>
  );
}
