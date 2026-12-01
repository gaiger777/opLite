import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";

/** 일괄 막대의 "폴더로 옮기기…"(가능 n / 불가 m). 끌어 놓기의 키보드·휴대폰 대안이다. */
export function MoveButton<T>({
  items,
  allowed,
  onClick,
}: {
  items: T[];
  allowed(item: T): boolean;
  onClick(): void;
}) {
  const { t } = useTranslation();
  const able = items.filter(allowed).length;
  return (
    <Button
      size="sm"
      variant="outline"
      disabled={able === 0}
      aria-label={t("folders.moveButton", { able, blocked: items.length - able })}
      onClick={onClick}
    >
      {t("folders.moveTo")}
      <span aria-hidden className="text-xs tabular-nums opacity-70">
        {able}/{items.length}
      </span>
    </Button>
  );
}
