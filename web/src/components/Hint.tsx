import { type ReactElement, type ReactNode, useId } from "react";

import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

/** 설명이 있는 상태 글의 표시: 점선 밑줄과 도움말 커서 */
export const HINT_TEXT = "underline decoration-dotted underline-offset-4";

/**
 * 상태의 까닭을 보이는 툴팁. `children`은 받은 속성(초점·설명 id)을 붙인 요소 하나를 그린다. 올리거나 초점을 두면 보이고, 화면
 * 읽기에는 늘 있다. 조건을 채우지 못한 상태(안 함·불가·대기·꺼짐·실패…)는 무엇 때문인지와 할 일을 여기 적는다.
 */
export function Hint({
  hint,
  children,
}: {
  hint: ReactNode;
  children: (props: { tabIndex: 0; "aria-describedby": string }) => ReactElement;
}) {
  const id = useId();
  return (
    <>
      <Tooltip>
        <TooltipTrigger asChild>{children({ tabIndex: 0, "aria-describedby": id })}</TooltipTrigger>
        <TooltipContent className="max-w-80 whitespace-normal">{hint}</TooltipContent>
      </Tooltip>
      <span id={id} hidden>
        {hint}
      </span>
    </>
  );
}

/** 칩이 아닌 상태 글("사용 불가", "—")과 그 까닭 */
export function HintText({ hint, children }: { hint: ReactNode; children: ReactNode }) {
  return (
    <Hint hint={hint}>
      {(props) => (
        <span
          {...props}
          className={`cursor-help rounded-sm text-xs whitespace-nowrap text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring ${HINT_TEXT}`}
        >
          {children}
        </span>
      )}
    </Hint>
  );
}
