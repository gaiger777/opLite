import { lazy, type ReactNode, Suspense } from "react";
import { useTranslation } from "react-i18next";

import type en from "@/stateHints/i18n/en.json";

type Paths<T, P extends string = ""> = {
  [K in keyof T & string]: T[K] extends string ? `${P}${K}` : Paths<T[K], `${P}${K}.`>;
}[keyof T & string];

/** 글이 있는 설명의 키. 상태 값으로 키를 만들면(`` `fleet.${state}` ``) 글이 빠진 상태를 `tsc`가 알린다. */
export type HintKey = Paths<(typeof en)["stateHints"]>;

interface Props {
  name: HintKey;
  values?: Record<string, string>;
}

function Text({ name, values }: Props): ReactNode {
  const { t } = useTranslation();
  return t(`stateHints.${name}`, values);
}

// 글을 받지 못해도 화면은 그대로 둔다(설명만 비어 있다).
const LateText = lazy(() =>
  import("@/stateHints/strings")
    .then((m) => m.loadStateHintStrings())
    .then(
      () => ({ default: Text }),
      () => ({ default: () => null }),
    ),
);

/**
 * 조건을 채우지 못한 상태(안 함·불가·대기·꺼짐·실패·모름…)의 까닭과 할 일 한두 문장. `StatusChip`·`HintText`의 `hint`에 준다:
 * `hint={state !== "ready" && stateHint("store.failed")}`. 바로 옆에 까닭과 할 일이 이미 보이면 쓰지 않는다.
 */
export function stateHint(name: HintKey, values?: Record<string, string>): ReactNode {
  return (
    <Suspense fallback={null}>
      <LateText name={name} values={values} />
    </Suspense>
  );
}
