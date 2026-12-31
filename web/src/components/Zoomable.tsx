import { ZoomIn } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { cn } from "cn";

/**
 * 작은 설명 그림: 그림 어디를 눌러도 같은 그림을 두 배 크기로 연다(글도 함께 커진다). 버튼은 그림을 감싸지 않고 위에 덮는다 —
 * 그림의 설명(`role="img"`)이 버튼 이름에 가리지 않게.
 */
export function Zoomable({
  title,
  description,
  large,
  className,
  children,
}: {
  /** 확대 창의 제목 */
  title: string;
  /** 제목 아래의 설명 */
  description: string;
  /** 확대 창에 그릴 그림. 창의 폭을 채우게(`w-full`) 준다. */
  large: React.ReactNode;
  className?: string;
  children: React.ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div className={cn("relative", className)}>
      {children}
      <Dialog>
        <DialogTrigger
          aria-label={t("common.enlarge", { name: title })}
          title={t("common.enlargeHint")}
          className="group/zoom absolute inset-0 cursor-zoom-in rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <ZoomIn
            aria-hidden
            className="absolute -top-1.5 -right-1.5 size-5 rounded-full border bg-background p-0.5 text-muted-foreground group-hover/zoom:border-brand group-hover/zoom:text-foreground"
          />
        </DialogTrigger>
        <DialogContent size="xl">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>{description}</DialogDescription>
          </DialogHeader>
          <div className="flex justify-center py-2 sm:[zoom:2]">{large}</div>
        </DialogContent>
      </Dialog>
    </div>
  );
}
