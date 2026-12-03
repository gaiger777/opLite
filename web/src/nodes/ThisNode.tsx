import { useTranslation } from "react-i18next";

/**
 * 브라우저가 접속한 노드의 표시 "(현재 접속)" — 노드 이름이 보이는 곳(목록·상세 머리)마다 같은 글과 풍선(2026-12-03 사용자).
 */
export function ThisNode() {
  const { t } = useTranslation();
  return (
    <span
      className="text-xs whitespace-nowrap text-muted-foreground"
      title={t("nodes.thisNodeHint")}
    >
      {t("nodes.thisNode")}
    </span>
  );
}
