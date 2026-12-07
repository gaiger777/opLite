// VM 서버 미리 확인(계획 71 설계 §8.4): 공통 훅(`composer/useServerCheck`)에 `POST /vm-checks`를 준다. 403은 "이 폴더에 만들
// 권한 없음", 그 밖(볼 수 없는 폴더의 404 등)은 "확인 못 함"과 서버의 까닭이다.
import { api, call } from "@/api/client";
import { type ServerCheck as Check, useServerCheck as useCheck } from "@/composer/useServerCheck";
import type { VmCheck, VmCheckRequest } from "@/vmBuilder/model/requests";

export { CHECK_DELAY_MS } from "@/composer/useServerCheck";

export type ServerCheck = Check<VmCheck>;

const run = (body: VmCheckRequest, signal: AbortSignal) =>
  call(api.POST("/vm-checks", { body, signal }));

/**
 * `body`가 null이거나 `enabled`가 거짓이면 묻지 않는다(브라우저 오류·템플릿 바탕). `supported`가 거짓이면(어느 노드에
 * 기능 `vm-check`가 없음) 묻지 않고 "업그레이드 뒤"다. `held`면 묻지 않고 "기다림"이다(서버가 아직 지울 것을 들고 있음).
 */
export function useServerCheck(
  body: VmCheckRequest | null,
  enabled: boolean,
  supported = true,
  held = false,
): ServerCheck {
  return useCheck({ body, run, enabled, supported, held });
}
