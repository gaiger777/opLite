import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { Badge } from "@/components/ui/badge";

/** 켜진 VM의 디스크를 찍은 시점의 일관성(계획 160). 기록이 없으면(꺼진 VM·옛 기록) 그리지 않는다. */
export function ConsistencyBadge({
  value,
}: {
  value: components["schemas"]["Consistency"] | undefined;
}) {
  const { t } = useTranslation();
  if (!value) {
    return null;
  }
  const hint = t(`consistency.hint.${value}`);
  return (
    <Badge variant="outline" className="ml-2" title={hint}>
      {t(`consistency.${value}`)}
      <span className="sr-only">{hint}</span>
    </Badge>
  );
}
