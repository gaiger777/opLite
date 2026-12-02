import { cn } from "cn";
import { useId, type ReactNode } from "react";

/**
 * 화면 안 구획 하나(계획 85 진단 C13·§4.7): 제목 + 한 줄 설명 + 오른쪽 동작, 그 아래 내용. 한 화면의 구획은 모두 이것으로
 * 그린다 — 카드·맨 글자·제목 + 표를 섞지 않는다. `card`면 내용을 테두리 상자에 담는다(값 나열·폼), 표는 그대로 둔다.
 * 제목 수준은 화면 머리(h1) 아래 `h2`가 기본이고, 서랍·구획 안의 구획이면 `level={3}`.
 */
export function Section({
  title,
  description,
  actions,
  level = 2,
  card = false,
  className,
  children,
}: {
  title: string;
  description?: ReactNode;
  /** 제목 줄 오른쪽 동작(단추 한두 개) */
  actions?: ReactNode;
  level?: 2 | 3;
  card?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const id = useId();
  const Heading = level === 2 ? "h2" : "h3";
  return (
    <section
      aria-labelledby={id}
      data-slot="section"
      className={cn("flex min-w-0 flex-col gap-2", className)}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <div className="flex min-w-0 flex-col">
          <Heading id={id} className={cn("font-semibold", level === 2 ? "text-[15px]" : "text-sm")}>
            {title}
          </Heading>
          {description && <p className="text-[13px] text-muted-foreground">{description}</p>}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
      {card ? <div className="rounded-lg border bg-card p-4">{children}</div> : children}
    </section>
  );
}
