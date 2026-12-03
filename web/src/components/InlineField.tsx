import { cn } from "cn";

/**
 * 이름이 칸 안에 든 입력 하나(계획 85 규칙 "거르기 줄: 한 줄·이름은 칸 안" — 용량 계획·인프라 지도): 테 하나 안에 옅은 이름표와 고르는 칸·입력. 이름표는
 * 진짜 `<label>`이라 읽어 주기·시험의 이름이 그대로다. 줄에 여럿을 나란히 두고 좁으면 다음 줄로 넘긴다.
 */
export function InlineField({
  id,
  label,
  className,
  children,
}: {
  id: string;
  label: string;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      data-slot="inline-field"
      className={cn(
        "flex min-w-0 items-center rounded-lg border border-input bg-transparent shadow-xs focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50 dark:bg-input/30",
        // 안의 칸은 테·그림자·포커스 테 없이(바깥 테가 맡는다)
        "[&_[data-slot=native-select]]:h-[calc(var(--control-h)-2px)] [&_[data-slot=native-select]]:border-0 [&_[data-slot=native-select]]:bg-transparent [&_[data-slot=native-select]]:pl-1.5 [&_[data-slot=native-select]]:shadow-none [&_[data-slot=native-select]]:focus-visible:ring-0 [&_[data-slot=native-select]]:aria-expanded:ring-0",
        "[&_[data-slot=input]]:h-[calc(var(--control-h)-2px)] [&_[data-slot=input]]:border-0 [&_[data-slot=input]]:bg-transparent [&_[data-slot=input]]:pl-1.5 [&_[data-slot=input]]:focus-visible:ring-0 dark:[&_[data-slot=input]]:bg-transparent",
        className,
      )}
    >
      <label
        htmlFor={id}
        className="shrink-0 pl-2.5 text-xs whitespace-nowrap text-muted-foreground"
      >
        {label}
      </label>
      {children}
    </div>
  );
}
