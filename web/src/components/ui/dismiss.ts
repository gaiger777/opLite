import * as React from "react"

/**
 * 띄운 것(메뉴·팝오버·고르는 목록)이 닫힐 때 포커스를 트리거로 돌릴지 가린다(2026-12-02 사용자 — 고르는 칸을 열었다가 빈 곳을
 * 눌러 닫았는데 파란 포커스 테가 남았다). 마우스로 **바깥을 눌러** 닫았으면 포커스를 돌리지 않는다 — 사용자는 다른 곳을
 * 눌렀고, 돌려 놓은 포커스에 브라우저가 테를 그린다. 키보드(Esc·고르기)나 항목을 눌러 닫았으면 Radix대로 트리거로 돌린다
 * (키보드 사용자는 테가 보여야 한다). 돌려주는 두 처리기를 `Content`에 준다.
 */
export function useDismissFocus<
  Outside extends { defaultPrevented: boolean },
  Close extends { preventDefault(): void },
>(handlers: { onPointerDownOutside?(e: Outside): void; onCloseAutoFocus?(e: Close): void }) {
  const outside = React.useRef(false)
  return {
    onPointerDownOutside: (e: Outside) => {
      handlers.onPointerDownOutside?.(e)
      outside.current = !e.defaultPrevented
    },
    onCloseAutoFocus: (e: Close) => {
      handlers.onCloseAutoFocus?.(e)
      if (outside.current) {
        e.preventDefault()
      }
      outside.current = false
    },
  }
}
