import { cn } from "cn";

/**
 * 작은 설명 그림: 마우스를 올리면 그 자리에서 조금 커진다(사용자 2027-01-01 — 큰 창으로 여는 확대는 지나치게 컸다).
 * 배율과 커지는 방향은 `className`의 `hover:scale-*`·`origin-*`로 바꾼다.
 */
export function Zoomable({
  className,
  children,
}: {
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      className={cn(
        "relative rounded-md transition-transform hover:z-10 hover:scale-110 hover:bg-background hover:shadow-md motion-reduce:transition-none",
        className,
      )}
    >
      {children}
    </div>
  );
}
