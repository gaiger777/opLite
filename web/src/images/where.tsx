// 이미지가 어디에 있는지 한 줄(계획 116 — 설계 §2): 공유 풀이면 모든 노드가 바로 쓰고, 로컬 풀이면 그 노드에만 있어 이 이미지로 만든
// VM도 그 노드에서 만들어진다(다른 노드로는 만든 뒤 옮기기). 올리기 카드와 이미지 목록이 함께 쓴다.
import { Info } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { StoragePool } from "@/api/types";
import { isShared } from "@/storage/pools";

export function WhereNote({ pool, node }: { pool: StoragePool | undefined; node?: string }) {
  const { t } = useTranslation();
  if (!pool) {
    return null;
  }
  const shared = isShared(pool);
  return (
    <p
      data-where={shared ? "shared" : "local"}
      className={
        shared
          ? "flex items-start gap-1.5 text-xs text-muted-foreground"
          : "flex items-start gap-1.5 rounded-md bg-warning-soft px-2 py-1.5 text-xs text-warning-fg"
      }
    >
      <Info aria-hidden className="mt-0.5 size-3.5 shrink-0" />
      {shared
        ? t("imageLib.where.shared", { pool: pool.name })
        : node
          ? t("imageLib.where.localOn", { pool: pool.name, node })
          : t("imageLib.where.local", { pool: pool.name })}
    </p>
  );
}
