// 스토리지 작성기의 작은 폼(설계 §4.3 꼴 3): 창 안에 값을 들고 있다가 "적용"·Enter에 그 창 칸들을 검사해 맞으면 넣는다(틀리면 칸
// 아래에 까닭을 보이고 창은 열린 채 — 까닭은 다음 "적용"까지 남는다, 옛 폼의 "만들기"처럼). Esc로 닫으면 버려진다. 칸 오류는 흐름의
// 검사(칸 → 번역 키)를 그대로 쓴다.
import { type ReactNode, useState } from "react";

import { PickerForm } from "@/composer/Choices";

export function LocalForm<V>({
  v,
  choose,
  check,
  children,
}: {
  v: V;
  choose(next: V): void;
  /** 이 창 칸들의 오류(칸 → 번역 키) */
  check(next: V): Record<string, string>;
  /** `clear`: 이 바꿈으로 맞지 않게 된 앞 오류(칸) */
  children(
    local: V,
    set: (patch: Partial<V>, clear?: readonly string[]) => void,
    errors: Record<string, string>,
    /** "적용"을 누르지 않고 검사한 오류를 칸에 보인다(LUN 찾기) */
    show: (errors: Record<string, string>) => void,
  ): ReactNode;
}) {
  const [local, setLocal] = useState(v);
  const [errors, setErrors] = useState<Record<string, string>>({});
  return (
    <PickerForm
      onApply={() => {
        const found = check(local);
        setErrors(found);
        if (Object.keys(found).length > 0) {
          // 그려진 뒤 첫 틀린 칸으로
          setTimeout(() =>
            document
              .querySelector<HTMLElement>(
                ".cx-pop [aria-invalid=true], .cx-sheet [aria-invalid=true]",
              )
              ?.focus(),
          );
          return;
        }
        choose(local);
      }}
    >
      {children(
        local,
        (patch, clear = []) => {
          setLocal((l) => ({ ...l, ...patch }));
          if (clear.length > 0) {
            setErrors((e) =>
              Object.fromEntries(Object.entries(e).filter(([k]) => !clear.includes(k))),
            );
          }
        },
        errors,
        setErrors,
      )}
    </PickerForm>
  );
}

/** 칸 → 오류에서 몇 칸만 */
export const only = (errors: Record<string, string>, fields: readonly string[]) =>
  Object.fromEntries(Object.entries(errors).filter(([k]) => fields.includes(k)));
