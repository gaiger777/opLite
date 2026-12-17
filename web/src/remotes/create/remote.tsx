// 원격 클러스터 빠른 카드(만들기 개편 CX-8, 설계 §10 줄 35 — Q): URL과 API 토큰 두 칸, 이름은 "자동" 칩(URL의 호스트에서). URL을 치고
// 잠깐 멈추면 서버가 CA를 받아 오고(`POST /remotes/probe` — 늦춤, 낡은 답은 버림) 지문과 확인 상자가 카드 안에 보인다. 토큰은 다른
// 클러스터의 API 토큰 화면에서 만들어 붙여 넣거나(칸 아래 안내), "아이디·암호로 토큰 받기"(계획 122)로 서버가 원격에 로그인해 받는다
// (`POST /remotes/token` — 암호·OTP는 그 요청에만). 요청은 옛 대화상자 그대로(`POST /remotes` — 서버가 정규화한 URL·지문·토큰).
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { QuickCreate } from "@/composer/QuickCreate";
import { toName, uniqueName } from "@/composer/suggest";
import { errorMessage } from "@/i18n/errors";
import { ConfirmChip, FIELDS } from "@/remotes/create/common";
import { RemoteTokenLink } from "@/remotes/RemoteTokenLink";
import {
  EMPTY_SIGN_IN,
  fetchRemoteToken,
  type SignIn,
  SignInFields,
  SignInModeSwitch,
  signInProblem,
} from "@/remotes/SignIn";
import { validName } from "@/vms/form";

/** URL을 치다 멈춘 뒤 CA를 받으러 가기까지(ms) */
export const PROBE_DELAY_MS = 600;

/** 서버가 받아 온 CA: 정규화한 URL과 지문, 그리고 받으러 간 글(그 글이 바뀌면 낡음) */
interface Probe {
  url: string;
  ca_fingerprint: string;
  for: string;
}

export interface RemoteForm {
  name: string;
  /** 이름을 작성기가 지었는지(URL에서 — 사람이 고치면 거짓) */
  nameAuto: boolean;
  url: string;
  token: string;
  confirmed: boolean;
  probe: Probe | null;
  probing: boolean;
  probeError: string | null;
  /** "다시 받기"를 누른 수(같은 URL을 다시 묻는다) */
  attempt: number;
  /** 토큰 받는 법(계획 122) — 없으면 붙여 넣기 */
  signIn?: SignIn;
}

/** URL의 호스트 첫 낱말(`https://dr.example:8006` → `dr`), IP·빈 것이면 `remote` */
export function remoteNameOf(url: string, taken: readonly string[]): string {
  const host = url
    .trim()
    .replace(/^[a-z]+:\/\//i, "")
    .split(/[/:?#]/)[0]!;
  const label = /^[\d.]*$/.test(host) || host.startsWith("[") ? "" : host.split(".")[0]!;
  return uniqueName(toName(label) || "remote", taken);
}

const fresh = (v: RemoteForm) => (v.probe && v.probe.for === v.url.trim() ? v.probe : null);

/** 옛 대화상자가 보내던 `POST /remotes` 본문 그대로 */
export function remoteRequest(v: RemoteForm, probe: Pick<Probe, "url" | "ca_fingerprint">) {
  return {
    name: v.name,
    url: probe.url,
    ca_fingerprint: probe.ca_fingerprint,
    ...(v.token.trim() !== "" && { token: v.token.trim() }),
  };
}

/** 옛 대화상자의 검사 차례(URL → 이름 → CA → 지문 확인 → 토큰) — 첫 오류의 번역 키 */
export function remoteError(v: RemoteForm): string | null {
  if (v.url.trim() === "") {
    return "connCreate.remote.errors.url";
  }
  if (!validName(v.name)) {
    return "forms.name";
  }
  if (!fresh(v)) {
    return v.probing ? "connCreate.remote.probing" : "remotes.errors.probeFirst";
  }
  if (!v.confirmed) {
    return "remotes.errors.confirm";
  }
  if (v.signIn?.mode === "password") {
    return signInProblem(v.signIn);
  }
  if (v.token.trim() === "") {
    return "connCreate.remote.errors.token";
  }
  return null;
}

/** URL이 바뀌고 잠깐 멈추면 CA를 받는다(낡은 답은 버림) */
function CaProbe({ v, set }: { v: RemoteForm; set(patch: Partial<RemoteForm>): void }) {
  const { t } = useTranslation();
  const latest = useRef(set);
  useEffect(() => {
    latest.current = set;
  });
  const url = v.url.trim();
  useEffect(() => {
    if (url === "") {
      return;
    }
    let gone = false;
    const timer = setTimeout(() => {
      latest.current({ probing: true, probeError: null });
      call(api.POST("/remotes/probe", { body: { url } })).then(
        (found) => {
          if (!gone) {
            latest.current({ probe: { ...found, for: url }, probing: false, confirmed: false });
          }
        },
        (err: unknown) => {
          if (!gone) {
            latest.current({ probing: false, probeError: errorMessage(t, err) });
          }
        },
      );
    }, PROBE_DELAY_MS);
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [url, v.attempt, t]);
  return null;
}

export function QuickRemote({
  open,
  onOpenChange,
  taken,
  onDone,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 있는 원격 이름 */
  taken: readonly string[];
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const made = useRef<string[]>([]);
  const all = () => [...taken, ...made.current];
  return (
    <QuickCreate<RemoteForm>
      title={t("remotes.addTitle")}
      openLabel={t("remotes.add")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({
        name: "",
        nameAuto: true,
        url: "",
        token: "",
        confirmed: false,
        probe: null,
        probing: false,
        probeError: null,
        attempt: 0,
        signIn: EMPTY_SIGN_IN,
      })}
      fields={(v, set) => {
        const probe = fresh(v);
        const signIn = v.signIn ?? EMPTY_SIGN_IN;
        return (
          <div className={FIELDS}>
            <CaProbe v={v} set={set} />
            <Field
              id="remote-url"
              label={t("remotes.url")}
              error={v.probeError && !v.probing ? "remotes.errors.probe" : undefined}
              errorValues={v.probeError ? { error: v.probeError } : undefined}
              help={t("connCreate.remote.urlHint")}
            >
              {(a11y) => (
                <Input
                  id="remote-url"
                  autoComplete="off"
                  spellCheck={false}
                  placeholder="https://"
                  value={v.url}
                  onChange={(e) =>
                    set({
                      url: e.target.value,
                      confirmed: false,
                      probeError: null,
                      ...(v.nameAuto && {
                        name: e.target.value.trim() ? remoteNameOf(e.target.value, all()) : "",
                      }),
                    })
                  }
                  {...a11y}
                />
              )}
            </Field>
            <div className="col-span-full">
              <SignInModeSwitch
                value={signIn.mode}
                onChange={(mode) => set({ signIn: { ...signIn, mode } })}
              />
            </div>
            {signIn.mode === "password" ? (
              <SignInFields
                value={signIn}
                onChange={(patch) => set({ signIn: { ...signIn, ...patch } })}
              />
            ) : (
              <div className="flex flex-col gap-1.5">
                <Field
                  id="remote-token"
                  label={t("remotes.token")}
                  help={t("connCreate.remote.tokenHint")}
                  info="remotes.token"
                >
                  {(a11y) => (
                    <Input
                      id="remote-token"
                      type="password"
                      autoComplete="off"
                      spellCheck={false}
                      value={v.token}
                      onChange={(e) => set({ token: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
                {probe && <RemoteTokenLink url={probe.url} />}
              </div>
            )}
            {v.probing && (
              <p role="status" className="col-span-full text-xs text-muted-foreground">
                {t("connCreate.remote.probing")}
              </p>
            )}
            {v.probeError && !v.probing && (
              <div className="col-span-full">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => set({ attempt: v.attempt + 1, probeError: null })}
                >
                  {t("connCreate.remote.probeAgain")}
                </Button>
              </div>
            )}
            {probe && (
              <div className="flex col-span-full flex-col gap-2 rounded-md border bg-muted/30 p-2.5">
                <dl className="flex flex-col gap-1">
                  <dt className="text-sm leading-none font-medium">{t("remotes.fingerprint")}</dt>
                  <dd>
                    <code className="block text-xs break-all">{probe.ca_fingerprint}</code>
                  </dd>
                  {probe.url !== v.url.trim() && (
                    <dd className="text-xs text-muted-foreground">
                      {t("connCreate.remote.normalized", { url: probe.url })}
                    </dd>
                  )}
                </dl>
                <ConfirmChip
                  id="remote-confirm"
                  checked={v.confirmed}
                  onChange={(confirmed) => set({ confirmed })}
                >
                  {t("remotes.confirmFingerprint")}
                </ConfirmChip>
              </div>
            )}
          </div>
        );
      }}
      chips={(v, set) => [
        {
          id: "name",
          label: t("common.name"),
          value: v.name || "—",
          why: v.nameAuto && v.name ? t("connCreate.remote.why.name") : undefined,
          field: (
            <Field id="remote-name" label={t("common.name")} help={t("connCreate.remote.nameHelp")}>
              {(a11y) => (
                <Input
                  id="remote-name"
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value, nameAuto: false })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const error = remoteError(v);
        return error && t(error);
      }}
      onCreate={async (v) => {
        const probe = fresh(v)!;
        // 아이디·암호: 서버가 원격에서 토큰을 받아 온다. 성공하면 카드는 비워진다(암호가 화면 상태에 남지 않음).
        const token =
          v.signIn?.mode === "password" ? await fetchRemoteToken(v.signIn, probe) : v.token;
        const body = remoteRequest({ ...v, token }, probe);
        await call(api.POST("/remotes", { body }));
        made.current.push(v.name);
        toast.success(t("connCreate.remote.created", { name: v.name }));
        await onDone();
        return t("connCreate.remote.created", { name: v.name });
      }}
    />
  );
}
