import * as React from "react"
import { cn } from "cn"
import { Label as LabelPrimitive } from "radix-ui"

// 이만큼 짧은 글 이름표("만든 뒤 시작")는 옆 칸에 밀려도 두 줄로 나누지 않는다. 긴 것은 좁은 대화상자에서 넘치지 않게 둔다.
const SHORT_LABEL = 10

function Label({
  className,
  ...props
}: React.ComponentProps<typeof LabelPrimitive.Root>) {
  const short =
    typeof props.children === "string" && props.children.length <= SHORT_LABEL
  return (
    <LabelPrimitive.Root
      data-slot="label"
      className={cn(
        "flex items-center gap-2 text-sm leading-none font-medium select-none group-data-[disabled=true]:pointer-events-none group-data-[disabled=true]:opacity-50 peer-disabled:cursor-not-allowed peer-disabled:opacity-50",
        short && "shrink-0 whitespace-nowrap",
        className
      )}
      {...props}
    />
  )
}

export { Label }
