import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";

/** 정책을 읽지 못했을 때(옛 서버)의 최소 글자 수 */
export const MIN_PASSWORD_LEN = 8;

export type PasswordPolicy = components["schemas"]["PasswordPolicy"];

/** 비밀번호의 문자 종류 수: 영대문자·영소문자·숫자·그 밖(서버 `password_classes`와 같다) */
export function passwordClasses(password: string): number {
  const classes = new Set<number>();
  for (const c of password) {
    classes.add(/[A-Z]/.test(c) ? 0 : /[a-z]/.test(c) ? 1 : /[0-9]/.test(c) ? 2 : 3);
  }
  return classes.size;
}

/**
 * 새 비밀번호와 확인 입력의 오류(번역 키). 정책(계획 127)이 있으면 길이·문자 종류를 그대로 보고(재사용은 서버만 안다), 없으면
 * 글자 수만 본다.
 */
export function passwordErrors(
  password: string,
  confirm: string,
  policy?: PasswordPolicy,
): Record<string, string> {
  const errors: Record<string, string> = {};
  const length = [...password].length;
  if (policy) {
    if (length < policy.min_length || passwordClasses(password) < policy.min_classes) {
      errors.password = "accounts.errors.weak";
    }
  } else if (length < MIN_PASSWORD_LEN) {
    errors.password = "accounts.errors.password";
  }
  if (!errors.password && password !== confirm) {
    errors.confirm = "accounts.errors.mismatch";
  }
  return errors;
}

/** 비밀번호 정책(로그인한 누구나 읽는다). 읽지 못하면(옛 서버) undefined다. */
export function usePasswordPolicy(): PasswordPolicy | undefined {
  return useQuery({
    queryKey: ["password-policy"],
    queryFn: () => call(api.GET("/auth/password-policy")),
    staleTime: 60_000,
    retry: false,
  }).data;
}
