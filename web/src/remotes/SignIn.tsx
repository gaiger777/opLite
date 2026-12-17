// 원격 연결의 토큰 받는 법(계획 122): "API 토큰 붙여 넣기" 또는 "아이디·암호로 토큰 받기". 둘째는 이 클러스터 서버가 고정한 CA로
// 원격에 로그인해(OTP가 있으면 함께) 이 클러스터 이름의 토큰(`remote-<이름>`, 자동 교체)을 만들어 돌려준다(`POST /remotes/token`).
// 암호·OTP는 그 요청에만 쓰고 저장하지 않는다 — 보낸 뒤 칸을 비운다. 새 연결 카드와 고치기 대화상자가 함께 쓴다.
import { useTranslation } from "react-i18next";

import {
  defaultExpiry,
  type Expiry,
  ExpiryField,
  expiryBody,
  expiryProblem,
} from "@/accounts/expiry";
import { api, call } from "@/api/client";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

export type SignInMode = "token" | "password";

export interface SignIn {
  mode: SignInMode;
  username: string;
  password: string;
  otp: string;
  expiry: Expiry;
}

export const EMPTY_SIGN_IN: SignIn = {
  mode: "token",
  username: "",
  password: "",
  otp: "",
  expiry: defaultExpiry(),
};

/** 아이디·암호 칸의 첫 문제(번역 키) — 없으면 null */
export function signInProblem(s: SignIn): string | null {
  if (s.mode !== "password") {
    return null;
  }
  if (s.username.trim() === "") {
    return "remotes.signIn.errors.username";
  }
  if (s.password === "") {
    return "remotes.signIn.errors.password";
  }
  if (s.otp !== "" && !/^\d{6}$/.test(s.otp.trim())) {
    return "remotes.signIn.errors.otp";
  }
  return expiryProblem(s.expiry);
}

/** `POST /remotes/token` 본문 */
export function signInRequest(s: SignIn, probe: { url: string; ca_fingerprint: string }) {
  return {
    url: probe.url,
    ca_fingerprint: probe.ca_fingerprint,
    username: s.username.trim(),
    password: s.password,
    ...(s.otp.trim() !== "" && { otp: s.otp.trim() }),
    ...expiryBody(s.expiry),
  };
}

/** 원격에 로그인해 토큰을 받는다(서버가 받아 돌려줌 — 저장하지 않는다) */
export async function fetchRemoteToken(
  s: SignIn,
  probe: { url: string; ca_fingerprint: string },
): Promise<string> {
  const got = await call(api.POST("/remotes/token", { body: signInRequest(s, probe) }));
  return got.token;
}

export function SignInModeSwitch({
  value,
  onChange,
}: {
  value: SignInMode;
  onChange(mode: SignInMode): void;
}) {
  const { t } = useTranslation();
  return (
    <ToggleGroup
      type="single"
      variant="outline"
      spacing={0}
      value={value}
      aria-label={t("remotes.signIn.mode")}
      onValueChange={(v) => {
        if (v === "token" || v === "password") {
          onChange(v);
        }
      }}
    >
      <ToggleGroupItem value="token">{t("remotes.signIn.token")}</ToggleGroupItem>
      <ToggleGroupItem value="password">{t("remotes.signIn.password")}</ToggleGroupItem>
    </ToggleGroup>
  );
}

/** 아이디·암호·OTP·만료 칸(`mode === "password"`일 때) */
export function SignInFields({
  value,
  onChange,
  errors = {},
}: {
  value: SignIn;
  onChange(patch: Partial<SignIn>): void;
  errors?: Partial<Record<"username" | "password" | "otp", string>>;
}) {
  const { t } = useTranslation();
  return (
    <>
      <Field
        id="remote-username"
        label={t("remotes.signIn.username")}
        help={t("remotes.signIn.usernameHelp")}
        error={errors.username}
      >
        {(a11y) => (
          <Input
            id="remote-username"
            autoComplete="off"
            spellCheck={false}
            value={value.username}
            onChange={(e) => onChange({ username: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="remote-password"
        label={t("remotes.signIn.passwordLabel")}
        help={t("remotes.signIn.passwordHelp")}
        error={errors.password}
      >
        {(a11y) => (
          <Input
            id="remote-password"
            type="password"
            // 이 클러스터의 암호로 저장·자동 채움하지 않게
            autoComplete="new-password"
            value={value.password}
            onChange={(e) => onChange({ password: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="remote-otp"
        label={t("remotes.signIn.otp")}
        help={t("remotes.signIn.otpHelp")}
        error={errors.otp}
      >
        {(a11y) => (
          <Input
            id="remote-otp"
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={6}
            className="w-32"
            value={value.otp}
            onChange={(e) => onChange({ otp: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <ExpiryField
        id="remote-token-expiry"
        value={value.expiry}
        onChange={(expiry) => onChange({ expiry })}
      />
    </>
  );
}
