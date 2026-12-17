import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { lazy, Suspense, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { RemoteTokenLink } from "@/remotes/RemoteTokenLink";
import {
  EMPTY_SIGN_IN,
  fetchRemoteToken,
  type SignIn,
  SignInFields,
  SignInModeSwitch,
  signInProblem,
} from "@/remotes/SignIn";
import { type RemoteView, useRemotes } from "@/remotes/remotes";
import { TokenChip, TokenWarning } from "@/remotes/tokenState";

// 더하기 빠른 카드(만들기 개편 CX-8) — 조각과 문구는 처음 펼칠 때 받는다.
const QuickRemote = lazy(() => import("@/remotes/create/load").then((m) => m.loadQuickRemote()));

/**
 * 관리 › 전체 클러스터 › 연결(admin, 계획 90 — 예전 복제·재해 복구 › 원격 클러스터): 주소·CA 지문·토큰을 더하고 고치고
 * 지운다. 상태 카드와 원격 VM은 복제·재해 복구의 원격 복제 탭(`RemotesPage`)에 있다.
 */
export function RemotesManagePage() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const remotes = useRemotes();
  const [editing, setEditing] = useState<RemoteView | null>(null);
  // 빠른 카드: 한 번 펼치면 남겨 둔다(접어도 값이 남게) — 없음은 아직 펼친 적 없음
  const [adding, setAdding] = useState<boolean | null>(null);
  const [deleting, setDeleting] = useState<RemoteView | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["remotes"] });
  const state = useTableState("remotes");
  const navigate = useNavigate();
  const list = remotes.data ?? [];
  const add = (el?: HTMLElement) => {
    if (el) {
      opener.current = el;
    }
    setAdding(true);
  };
  useCreateParam(() => add(), true);
  const reach = [t("remotes.reachable"), t("remotes.unreachable")];
  const columns: Column<RemoteView>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (remote) => remote.name,
      className: "font-medium",
      cell: (remote) => (
        <Link
          to={`/remotes/${encodeURIComponent(remote.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {remote.name}
        </Link>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (remote) => (remote.status.reachable ? 0 : 1),
      cell: (remote) => (
        <span className="inline-flex flex-wrap items-center gap-1.5">
          <ChipSlot labels={reach}>
            <StatusChip tone={remote.status.reachable ? "success" : "danger"}>
              {t(remote.status.reachable ? "remotes.reachable" : "remotes.unreachable")}
            </StatusChip>
          </ChipSlot>
          <TokenChip remote={remote} />
        </span>
      ),
    },
    {
      id: "url",
      header: t("remotes.url"),
      className: "max-w-96 truncate font-mono text-xs",
      cell: (remote) => <span title={remote.url}>{remote.url}</span>,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (remote) => (
        <RowActions
          name={remote.name}
          items={[
            {
              id: "edit",
              label: t("table.edit"),
              onSelect: (el) => {
                opener.current = el;
                setEditing(remote);
              },
            },
            {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => {
                opener.current = el;
                setDeleting(remote);
                setDeleteOpen(true);
              },
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="remotes-title"
        nav="/fleet/connections"
        help="remotes"
        description={t("remotes.manageHint")}
        intro={t("remotes.manageHint")}
        actions={
          // 목록이 비었으면 추가 단추는 빈 화면 가운데 하나만 둔다
          !remotes.isPending &&
          !(remotes.isSuccess && list.length === 0) && (
            <Button aria-expanded={adding === true} onClick={(e) => add(e.currentTarget)}>
              <Plus />
              {t("remotes.addTitle")}
            </Button>
          )
        }
      />
      {adding !== null && (
        <Suspense fallback={null}>
          <QuickRemote
            open={adding}
            onOpenChange={(open) => {
              setAdding(open);
              if (!open) {
                setTimeout(() => opener.current?.isConnected && opener.current.focus());
              }
            }}
            taken={list.map((r) => r.name)}
            onDone={changed}
          />
        </Suspense>
      )}
      <DataTable
        id="remotes"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(remote) => void navigate(`/remotes/${encodeURIComponent(remote.name)}`)}
        labelledBy="remotes-title"
        rows={list}
        columns={columns}
        rowId={(remote) => remote.id}
        rowName={(remote) => remote.name}
        query={remotes}
        state={state}
        search={(remote) => `${remote.name} ${remote.url}`}
        pageSize="fit"
        empty={t("remotes.empty")}
        emptyState={
          <EmptyState
            title={t("remotes.empty")}
            description={t("help.remotes.empty")}
            diagram="replicationDr"
            help="remotes.page"
            action={
              <Button onClick={(e) => add(e.currentTarget)}>
                <Plus />
                {t("remotes.addTitle")}
              </Button>
            }
          />
        }
      />
      {editing && (
        <RemoteDialog
          remote={editing}
          returnFocus={opener}
          onClose={() => setEditing(null)}
          onDone={changed}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener}
        title={t("remotes.deleteTitle", { name: deleting?.name })}
        description={t("remotes.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const remote = deleting!;
          await call(api.DELETE("/remotes/{key}", { params: { path: { key: remote.name } } }));
          toast.success(t("remotes.deleted", { name: remote.name }));
          await changed();
        }}
      />
    </div>
  );
}

/** 서버가 CA를 받아 돌려준 정규화한 URL과 지문 */
interface Probe {
  url: string;
  ca_fingerprint: string;
}

/**
 * 원격 고치기(더하기는 빠른 카드 — `remotes/create/remote.tsx`). 브라우저는 다른 출처의 CA를 읽지 못하므로 서버(`/remotes/probe`)가
 * 받아 온 지문을 보이고 사람이 원격 클러스터에서 확인하게 한다. 저장된 URL·지문으로 시작하고,
 * URL이 바뀌면 CA를 다시 받는다. 토큰은 비우면 저장된 것을 두되, URL이나 지문이 바뀌면 다시 받는다(서버 규칙). 토큰은 붙여
 * 넣거나 아이디·암호로 받는다(계획 122 — 만료·거절된 토큰 고치기). 토큰이 곧 끝나면 그 까닭을 위에 보인다.
 */
function RemoteDialog({
  remote,
  returnFocus,
  onClose,
  onDone,
}: {
  remote: RemoteView;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onDone(): Promise<void>;
}) {
  const { t } = useTranslation();
  const [url, setUrl] = useState(remote.url);
  const [probe, setProbe] = useState<Probe | null>({
    url: remote.url,
    ca_fingerprint: remote.ca_fingerprint,
  });
  const [probing, setProbing] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [token, setToken] = useState("");
  const [signIn, setSignIn] = useState<SignIn>(EMPTY_SIGN_IN);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [probeError, setProbeError] = useState<string | null>(null);
  // 저장된 URL·지문 그대로면 이미 확인한 것이다.
  const same =
    probe !== null && probe.url === remote.url && probe.ca_fingerprint === remote.ca_fingerprint;

  async function getCa() {
    setProbing(true);
    setProbeError(null);
    setErrors((e) => ({ ...e, url: "" }));
    try {
      const found = await call(api.POST("/remotes/probe", { body: { url } }));
      setProbe(found);
      setUrl(found.url);
      setConfirmed(false);
    } catch (err) {
      setProbeError(errorMessage(t, err));
    } finally {
      setProbing(false);
    }
  }

  async function submit() {
    const found: Record<string, string> = {};
    if (!probe) {
      found.url = "remotes.errors.probeFirst";
    } else if (!same && !confirmed) {
      found.confirm = "remotes.errors.confirm";
    }
    const password = signIn.mode === "password";
    const signInError = signInProblem(signIn);
    if (signInError) {
      // 만료 칸은 제 오류를 스스로 보인다.
      const field = (["username", "password", "otp"] as const).find((f) =>
        signInError.includes(`.${f}`),
      );
      found[field ?? "expiry"] = signInError;
    } else if (!password && token.trim() === "" && !same) {
      found.token = "remotes.errors.tokenAgain";
    }
    setErrors(found);
    if (Object.keys(found).length > 0 || !probe) {
      return false;
    }
    let fresh = token.trim();
    if (password) {
      try {
        fresh = await fetchRemoteToken(signIn, probe);
      } finally {
        // 암호·OTP는 한 번만 쓴다.
        setSignIn((s) => ({ ...s, password: "", otp: "" }));
      }
    }
    const body = {
      url: probe.url,
      ca_fingerprint: probe.ca_fingerprint,
      ...(fresh !== "" && { token: fresh }),
    };
    // 상태를 모을 때마다 revision이 바뀌므로 If-Match 없이 보낸다(서버가 지금 것에 쓴다).
    await call(api.PUT("/remotes/{key}", { params: { path: { key: remote.name } }, body }));
    toast.success(t("remotes.saved", { name: remote.name }));
    await onDone();
  }

  return (
    <FormDialog
      title={t("remotes.editTitle", { name: remote.name })}
      description={t("remotes.addDescription")}
      submitLabel={t("common.save")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="remote-url"
        label={t("remotes.url")}
        error={probeError ? "remotes.errors.probe" : errors.url}
        errorValues={probeError ? { error: probeError } : undefined}
        help={t("remotes.urlHint")}
      >
        {(a11y) => (
          <div className="flex gap-2">
            <Input
              id="remote-url"
              autoComplete="off"
              spellCheck={false}
              placeholder="https://"
              value={url}
              onChange={(e) => {
                setUrl(e.target.value);
                // 받은 지문은 그 URL의 것이다.
                setProbe(null);
                setConfirmed(false);
                setProbeError(null);
              }}
              {...a11y}
            />
            <Button
              type="button"
              variant="outline"
              disabled={probing || url.trim() === ""}
              onClick={() => void getCa()}
            >
              {t("remotes.getCa")}
            </Button>
          </div>
        )}
      </Field>
      {probe && (
        <div className="flex flex-col gap-2">
          <dl className="flex flex-col gap-2">
            <dt className="text-sm leading-none font-medium">{t("remotes.fingerprint")}</dt>
            <dd>
              <code className="block rounded-md bg-muted px-2 py-1 text-xs break-all">
                {probe.ca_fingerprint}
              </code>
            </dd>
          </dl>
          {!same && (
            <div className="flex items-start gap-2">
              <Checkbox
                id="remote-confirm"
                checked={confirmed}
                aria-invalid={errors.confirm ? true : undefined}
                aria-describedby={errors.confirm ? "remote-confirm-error" : undefined}
                onCheckedChange={(on) => setConfirmed(on === true)}
              />
              <Label htmlFor="remote-confirm" className="leading-snug font-normal">
                {t("remotes.confirmFingerprint")}
              </Label>
            </div>
          )}
          {errors.confirm && (
            <p id="remote-confirm-error" className="text-xs text-destructive">
              {t(errors.confirm)}
            </p>
          )}
        </div>
      )}
      <TokenWarning remote={remote} />
      <SignInModeSwitch
        value={signIn.mode}
        onChange={(mode) => setSignIn((s) => ({ ...s, mode }))}
      />
      {signIn.mode === "password" ? (
        <SignInFields
          value={signIn}
          errors={errors}
          onChange={(patch) => setSignIn((s) => ({ ...s, ...patch }))}
        />
      ) : (
        <>
          <Field
            id="remote-token"
            label={t("remotes.token")}
            error={errors.token}
            help={t("remotes.tokenSaved")}
            info="remotes.token"
          >
            {(a11y) => (
              <Input
                id="remote-token"
                type="password"
                autoComplete="off"
                spellCheck={false}
                value={token}
                onChange={(e) => setToken(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          {probe && <RemoteTokenLink url={probe.url} />}
        </>
      )}
    </FormDialog>
  );
}
