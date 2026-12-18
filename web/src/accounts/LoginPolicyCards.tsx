// 로그인 정책 카드(계획 127): 관리 › 보안의 "비밀번호"(길이·문자 종류·재사용 막기·사용 기간·잠금 문턱·잠금 시간),
// "세션"(유휴 시간 끊기), "로그인 경고문"(글·동의 받기·노드 SSH와 콘솔에도). 저장 막대가 `PATCH /settings`의
// `passwords`·`sessions`(통째)·`login_notice`(통째, 비우면 `null`)로 보낸다. 로컬 사용자에게만 걸린다(LDAP·OIDC는 그 IdP).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type PasswordPolicy = components["schemas"]["PasswordPolicy"];
type SessionPolicy = components["schemas"]["SessionPolicy"];
type LoginNotice = components["schemas"]["LoginNotice"];

/** 서버 `PasswordPolicy::default`와 같다 */
export const PASSWORD_DEFAULTS: PasswordPolicy = {
  min_length: 10,
  min_classes: 2,
  history: 5,
  max_age_days: 90,
  lockout_threshold: 5,
  lockout_minutes: 30,
};

/** 서버 `PasswordPolicy::check`·`SessionPolicy::check`와 같은 범위: [최소, 최대], `zero`면 0도 받는다 */
const RANGES = {
  min_length: [8, 128, false],
  min_classes: [1, 4, false],
  history: [0, 24, true],
  max_age_days: [1, 3650, true],
  lockout_threshold: [3, 100, true],
  lockout_minutes: [1, 1440, true],
  idle_minutes: [5, 1440, true],
} as const;

type RangeKey = keyof typeof RANGES;

export function validNumber(key: RangeKey, text: string): boolean {
  const [min, max, zero] = RANGES[key];
  if (!/^\d+$/.test(text)) {
    return false;
  }
  const n = Number(text);
  return (zero && n === 0) || (n >= min && n <= max);
}

/** 숫자 한 칸을 "바꾸기"로 펴는 줄 */
function NumberRow({
  id,
  range,
  text,
  setText,
  saved,
  shown,
  open,
  onOpenChange,
}: {
  id: string;
  range: RangeKey;
  text: string;
  setText(v: string): void;
  /** 기본값(기본이면 "기본" 표) */
  saved: number;
  /** 오른쪽 값 글 */
  shown: string;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const busy = useSettingsBusy();
  const k = (key: string) => t(`loginPolicy.${id}.${key}`);
  const ok = validNumber(range, text);
  return (
    <SettingRow
      id={`login-${id}`}
      name={k("name")}
      description={k("short")}
      value={shown}
      badge={text === String(saved) ? "default" : undefined}
      canChange
      open={open}
      onOpenChange={onOpenChange}
    >
      <Field
        id={`login-${id}-input`}
        label={k("name")}
        help={k("help")}
        error={ok ? undefined : "loginPolicy.badNumber"}
      >
        {(a11y) => (
          <Input
            id={`login-${id}-input`}
            inputMode="numeric"
            className="w-28"
            value={text}
            disabled={busy}
            onChange={(e) => setText(e.target.value.trim())}
            {...a11y}
          />
        )}
      </Field>
    </SettingRow>
  );
}

const PASSWORD_KEYS = [
  "min_length",
  "min_classes",
  "history",
  "max_age_days",
  "lockout_threshold",
  "lockout_minutes",
] as const;

type PasswordKey = (typeof PASSWORD_KEYS)[number];

/** 줄 id(번역 키)와 값 글 */
const PASSWORD_ROWS: Record<PasswordKey, string> = {
  min_length: "minLength",
  min_classes: "minClasses",
  history: "history",
  max_age_days: "maxAge",
  lockout_threshold: "lockout",
  lockout_minutes: "lockoutMinutes",
};

export function PasswordPolicyCard({ saved }: { saved: PasswordPolicy | null }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const base = saved ?? PASSWORD_DEFAULTS;
  const initial = () =>
    Object.fromEntries(PASSWORD_KEYS.map((k) => [k, String(base[k])])) as Record<
      PasswordKey,
      string
    >;
  const [values, setValues] = useState(initial);
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const title = t("loginPolicy.passwords");
  const changes = PASSWORD_KEYS.filter((k) => values[k] !== String(base[k])).map((k) =>
    t(`loginPolicy.${PASSWORD_ROWS[k]}.name`),
  );

  useSaveUnit({
    id: "passwords",
    order: 3,
    title,
    changes,
    validate: () => PASSWORD_KEYS.every((k) => validNumber(k, values[k])),
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          passwords: Object.fromEntries(
            PASSWORD_KEYS.map((k) => [k, Number(values[k])]),
          ) as PasswordPolicy,
        });
        setOpen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setValues(initial());
      setError(null);
    },
  });

  const shown = (k: PasswordKey): string => {
    const n = Number(values[k]);
    switch (k) {
      case "min_length":
        return t("loginPolicy.chars", { count: n });
      case "min_classes":
        return t("loginPolicy.kinds", { count: n });
      case "history":
        return n === 0 ? t("loginPolicy.off") : t("loginPolicy.recent", { count: n });
      case "max_age_days":
        return n === 0 ? t("loginPolicy.off") : t("loginPolicy.days", { count: n });
      case "lockout_threshold":
        return n === 0 ? t("loginPolicy.off") : t("loginPolicy.times", { count: n });
      case "lockout_minutes":
        return n === 0 ? t("loginPolicy.untilUnlock") : t("loginPolicy.minutes", { count: n });
    }
  };

  return (
    <SettingsCard
      id="passwords"
      title={title}
      sub={t("loginPolicy.localOnly")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      {PASSWORD_KEYS.map((k) => (
        <NumberRow
          key={k}
          id={PASSWORD_ROWS[k]}
          range={k}
          text={values[k]}
          setText={(v) => setValues((prev) => ({ ...prev, [k]: v }))}
          saved={PASSWORD_DEFAULTS[k]}
          shown={shown(k)}
          open={open === k}
          onOpenChange={(next) => setOpen(next ? k : null)}
        />
      ))}
    </SettingsCard>
  );
}

export function SessionPolicyCard({ saved }: { saved: SessionPolicy | null }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const base = String((saved ?? { idle_minutes: 30 }).idle_minutes);
  const [idle, setIdle] = useState(base);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const title = t("loginPolicy.sessions");

  useSaveUnit({
    id: "sessions",
    order: 4,
    title,
    changes: idle !== base ? [t("loginPolicy.idle.name")] : [],
    validate: () => validNumber("idle_minutes", idle),
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          sessions: { idle_minutes: Number(idle) },
        });
        setOpen(false);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setIdle(base);
      setError(null);
    },
  });

  const n = Number(idle);
  return (
    <SettingsCard
      id="sessions"
      title={title}
      sub={t("loginPolicy.sessionsSub")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <NumberRow
        id="idle"
        range="idle_minutes"
        text={idle}
        setText={setIdle}
        saved={30}
        shown={n === 0 ? t("loginPolicy.off") : t("loginPolicy.minutes", { count: n })}
        open={open}
        onOpenChange={setOpen}
      />
    </SettingsCard>
  );
}

/** 서버 `MAX_LOGIN_NOTICE` */
export const MAX_NOTICE = 2000;

export function LoginNoticeCard({ saved }: { saved: LoginNotice | null }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const busy = useSettingsBusy();
  const [text, setText] = useState(saved?.text ?? "");
  const [ack, setAck] = useState(saved?.require_ack ?? false);
  const [nodes, setNodes] = useState(saved?.nodes ?? false);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const title = t("loginPolicy.notice.title");
  const tooLong = [...text].length > MAX_NOTICE;
  const changes = [
    text !== (saved?.text ?? "") && t("loginPolicy.notice.text"),
    ack !== (saved?.require_ack ?? false) && t("loginPolicy.notice.ack"),
    nodes !== (saved?.nodes ?? false) && t("loginPolicy.notice.nodes"),
  ].filter((c): c is string => !!c);

  useSaveUnit({
    id: "login-notice",
    order: 5,
    title,
    changes,
    validate: () => !tooLong,
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          login_notice: text.trim() === "" ? null : { text, require_ack: ack, nodes },
        });
        setOpen(false);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setText(saved?.text ?? "");
      setAck(saved?.require_ack ?? false);
      setNodes(saved?.nodes ?? false);
      setError(null);
    },
  });

  const on = text.trim() !== "";
  return (
    <SettingsCard
      id="login-notice"
      title={title}
      sub={t("loginPolicy.notice.sub")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="login-notice-text"
        name={t("loginPolicy.notice.text")}
        description={t("loginPolicy.notice.textShort")}
        value={
          on ? t("loginPolicy.notice.chars", { count: [...text].length }) : t("loginPolicy.off")
        }
        badge={on ? undefined : "default"}
        canChange
        open={open}
        onOpenChange={setOpen}
      >
        <Field
          id="login-notice-input"
          label={t("loginPolicy.notice.text")}
          help={t("loginPolicy.notice.textHelp")}
          error={tooLong ? "loginPolicy.notice.tooLong" : undefined}
        >
          {(a11y) => (
            <textarea
              id="login-notice-input"
              rows={6}
              className="w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-50"
              value={text}
              disabled={busy}
              onChange={(e) => setText(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      {on && (
        <SettingRow
          id="login-notice-ack"
          name={t("loginPolicy.notice.ack")}
          description={t("loginPolicy.notice.ackShort")}
          control={
            <div className="flex items-center gap-2">
              <Checkbox
                id="login-notice-ack-check"
                checked={ack}
                disabled={busy}
                onCheckedChange={(v) => setAck(v === true)}
              />
              <Label htmlFor="login-notice-ack-check" className="sr-only">
                {t("loginPolicy.notice.ack")}
              </Label>
            </div>
          }
        />
      )}
      {on && (
        <SettingRow
          id="login-notice-nodes"
          name={t("loginPolicy.notice.nodes")}
          description={t("loginPolicy.notice.nodesShort")}
          control={
            <div className="flex items-center gap-2">
              <Checkbox
                id="login-notice-nodes-check"
                checked={nodes}
                disabled={busy}
                onCheckedChange={(v) => setNodes(v === true)}
              />
              <Label htmlFor="login-notice-nodes-check" className="sr-only">
                {t("loginPolicy.notice.nodes")}
              </Label>
            </div>
          }
        />
      )}
    </SettingsCard>
  );
}
