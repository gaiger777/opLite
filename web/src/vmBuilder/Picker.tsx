// 고르기 창(VM 만들기 — 가운데 구성도에서 눌러 고름): 공통 창(`composer/Picker`)을 빌더의 열림(`BuilderApi.selected === id` —
// 한 번에 하나)에 잇는다. 고르면 창이 닫히고 바뀐 칸이 잠깐 밝아진다(`BuilderApi.choose`).
import type { ComponentProps } from "react";

import { Picker as Popup } from "@/composer/Picker";
import { useBuilder } from "@/vmBuilder/context";

/** 칸 `id`의 고르기 창. `titleId`는 제목의 id(OS 고르기처럼 밖에서 초점을 주는 제목). */
export function Picker({
  id,
  ...rest
}: { id: string } & Omit<ComponentProps<typeof Popup>, "open" | "onOpenChange">) {
  const b = useBuilder();
  const set = (o: boolean) => {
    if (o) {
      b.select(id);
    } else if (b.selected === id) {
      b.select(null);
    }
  };
  return <Popup open={b.selected === id} onOpenChange={set} sheetClassName="vb-sheet" {...rest} />;
}
