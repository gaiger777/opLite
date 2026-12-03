import { useEffect, useState } from "react";

/** `value`가 `ms` 동안 바뀌지 않으면 그 값(처음 값은 곧바로) — 치는 동안 글자마다 거르거나 묻지 않게 */
export function useDebounced<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}
