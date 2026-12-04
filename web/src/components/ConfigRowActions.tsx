import type { ConfigTarget } from "@/declarative/ConfigMenu";
import { useConfigMenu } from "@/declarative/ConfigMenu";
import { type RowAction, RowActions } from "@/components/RowActions";

/**
 * 행 동작(`RowActions` — 주 동작 + ⋯)에 변경 기록·YAML 항목(`useConfigMenu`)을 더한 것. 상세 화면이 없는 종류(라우터·유동 IP·
 * 부하 분산기·볼륨·보안 그룹 …)의 목록 줄에 둔다.
 */
export function ConfigRowActions({
  target,
  primary,
  items,
}: {
  target: ConfigTarget;
  primary?: RowAction | null | false;
  items: readonly (RowAction | null | false | undefined)[];
}) {
  const config = useConfigMenu(target);
  return (
    <>
      <RowActions name={target.name} primary={primary} items={items} menu={config.items} />
      {config.host}
    </>
  );
}
