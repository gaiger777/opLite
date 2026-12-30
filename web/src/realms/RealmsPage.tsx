import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Building2, Plus } from "lucide-react";
import { lazy, Suspense, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { focusBack } from "@/components/focusBack";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import {
  formOf,
  type RealmForm,
  type RealmTestResult,
  type RealmView,
  similarForm,
} from "@/realms/realms";

type Dialogs =
  { kind: "create"; seed?: RealmForm } | { kind: "edit" | "test" | "scim"; realm: RealmView };

// 만들기·고치기 작성기(만들기 개편 CX-5) — 작성기 조각과 문구는 처음 열 때 받는다.
const RealmComposer = lazy(() => import("@/accounts/create/load").then((m) => m.realmComposer()));
const ScimDialog = lazy(() => import("@/accounts/create/load").then((m) => m.scimDialog()));

/**
 * 인증 영역: 목록과 LDAP·OIDC·SAML 영역 만들기·고치기·지우기·시험. admin만 다룬다. 서비스 계정 비밀번호가 있어
 * watch로 받지 않으므로 화면을 열 때와 바꾼 뒤에 다시 읽는다.
 */
export function RealmsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.can("read", "realm");
  const queryClient = useQueryClient();
  const realms = useQuery({
    queryKey: ["realms"],
    queryFn: () => call(api.GET("/realms")),
    select: (list) => [...list.items].sort((a, b) => a.name.localeCompare(b.name)),
    enabled: admin,
  });
  const [dialog, setDialog] = useState<Dialogs | null>(null);
  const [deleting, setDeleting] = useState<RealmView | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const close = () => setDialog(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["realms"] });
  const state = useTableState("realms");
  // 비슷하게 만들기 — 같은 설정, 이름은 겹치지 않게, 비밀은 비움
  const similar = (realm: RealmView) =>
    similarForm(
      formOf(realm),
      (realms.data ?? []).map((r) => r.name),
    );
  // `?create=1`(만들기 판), `&from=<이름>`(비슷하게 만들기)
  useCreateParam(
    ({ from }) => {
      const source = realms.data?.find((r) => r.name === from);
      setDialog({ kind: "create", seed: source && similar(source) });
    },
    admin,
    realms.isSuccess,
  );

  // 메뉴에 없지만 주소로 직접 들어올 수 있다. 관리자가 아니면 읽지 않고 안내한다.
  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/realms" help="realms" intro={t("help.realms.intro")} />
        <p className="text-sm text-muted-foreground">{t("realms.adminOnly")}</p>
      </div>
    );
  }

  const list = realms.data ?? [];
  const columns: Column<RealmView>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (realm) => realm.name,
      className: "font-medium",
      cell: (realm) => realm.name,
    },
    {
      id: "display",
      header: t("realms.display"),
      value: (realm) => realm.display ?? "",
      cell: (realm) => realm.display ?? "—",
    },
    {
      id: "kind",
      header: t("realms.kind"),
      value: (realm) => realm.backend.kind,
      cell: (realm) => t(`realms.kinds.${realm.backend.kind}`),
    },
    {
      id: "url",
      header: t("realms.url"),
      priority: 2,
      className: "max-w-80 truncate font-mono text-xs",
      cell: (realm) => {
        const b = realm.backend;
        const url = b.kind === "ldap" ? b.url : b.kind === "oidc" ? b.issuer : b.sso_url;
        return <span title={url}>{url}</span>;
      },
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (realm) => (
        <RowActions
          name={realm.name}
          primary={{
            id: "test",
            label: t("realms.test"),
            onSelect: (el) => {
              opener.current = el;
              setDialog({ kind: "test", realm });
            },
          }}
          similar={(el) => {
            opener.current = el;
            setDialog({ kind: "create", seed: similar(realm) });
          }}
          items={[
            // SCIM(계획 193)은 IdP가 로그인을 맡는 영역에만 있다.
            realm.backend.kind !== "ldap" && {
              id: "scim",
              label: t("realms.scim"),
              onSelect: (el) => {
                opener.current = el;
                setDialog({ kind: "scim", realm });
              },
            },
            {
              id: "edit",
              label: t("table.edit"),
              onSelect: (el) => {
                opener.current = el;
                setDialog({ kind: "edit", realm });
              },
            },
            {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => {
                opener.current = el;
                setDeleting(realm);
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
        id="realms-title"
        nav="/settings/realms"
        help="realms"
        intro={t("help.realms.intro")}
        actions={
          <Button
            disabled={!realms.isSuccess}
            onClick={(e) => {
              opener.current = e.currentTarget;
              setDialog({ kind: "create" });
            }}
          >
            <Plus />
            {t("help.realms.create")}
          </Button>
        }
      />
      <DataTable
        id="realms"
        labelledBy="realms-title"
        rows={list}
        columns={columns}
        rowId={(realm) => realm.id}
        rowName={(realm) => realm.name}
        query={realms}
        state={state}
        search={(realm) => `${realm.name} ${realm.display ?? ""}`}
        pageSize="fit"
        empty={t("realms.empty")}
        emptyState={
          <EmptyState
            icon={Building2}
            title={t("realms.empty")}
            description={t("help.realms.empty")}
            help="realms.page"
          />
        }
      />
      {(dialog?.kind === "create" || dialog?.kind === "edit") && (
        <Suspense fallback={null}>
          <RealmComposer
            realm={dialog.kind === "edit" ? dialog.realm : null}
            seed={dialog.kind === "create" ? dialog.seed : undefined}
            taken={list.map((r) => r.name)}
            onClose={() => {
              close();
              // 작성기 서랍은 연 단추를 모른다 — 단추가 아직 있으면 그리로
              setTimeout(() => {
                if (opener.current?.isConnected) {
                  opener.current.focus();
                }
              });
            }}
            onDone={changed}
          />
        </Suspense>
      )}
      {dialog?.kind === "test" && (
        <TestDialog realm={dialog.realm} returnFocus={opener} onClose={close} />
      )}
      {dialog?.kind === "scim" && (
        <Suspense fallback={null}>
          <ScimDialog
            realm={dialog.realm.name}
            returnFocus={opener}
            onClose={close}
            onChanged={changed}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener}
        title={t("realms.deleteTitle", { name: deleting?.name })}
        description={t("realms.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const realm = deleting!;
          await call(api.DELETE("/realms/{key}", { params: { path: { key: realm.name } } }));
          toast.success(t("realms.deleted", { name: realm.name }));
          await changed();
        }}
      />
    </div>
  );
}

/**
 * 영역 시험: LDAP은 디렉터리 사용자로 단계마다, OIDC는 입력 없이 IdP의 discovery와 키를, SAML은 IdP 인증서를 확인한다. 사용자·세션을
 * 만들지 않는다. 결과를 보이도록 시험한 뒤에도 열어 둔다.
 */
function TestDialog({
  realm,
  returnFocus,
  onClose,
}: {
  realm: RealmView;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<RealmTestResult | null>(null);
  const { kind } = realm.backend;
  const sso = kind !== "ldap";

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      setResult(
        await call(
          api.POST("/realms/{key}/actions/test", {
            params: { path: { key: realm.name } },
            ...(!sso && { body: { username, password } }),
          }),
        ),
      );
    } catch (err) {
      setResult(null);
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent size="lg" onCloseAutoFocus={(e) => focusBack(e, returnFocus)}>
        <form onSubmit={(e) => void submit(e)} className="flex min-w-0 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("realms.testTitle", { name: realm.name })}</DialogTitle>
            <DialogDescription>
              {t(
                {
                  ldap: "realms.testDescription",
                  oidc: "realms.oidcTestDescription",
                  saml: "realms.samlTestDescription",
                }[kind],
              )}
            </DialogDescription>
          </DialogHeader>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          {!sso && (
            <fieldset disabled={busy} className="grid gap-4 sm:grid-cols-2">
              <Field
                id="realm-test-username"
                label={t("login.username")}
                help={t("help.realms.testUser")}
              >
                {(a11y) => (
                  <Input
                    id="realm-test-username"
                    autoComplete="off"
                    required
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                    {...a11y}
                  />
                )}
              </Field>
              <Field
                id="realm-test-password"
                label={t("login.password")}
                help={t("help.realms.testPassword")}
              >
                {(a11y) => (
                  <Input
                    id="realm-test-password"
                    type="password"
                    autoComplete="off"
                    value={password}
                    onChange={(e) => setPassword(e.target.value)}
                    {...a11y}
                  />
                )}
              </Field>
            </fieldset>
          )}
          {result && <TestResult result={result} sso={sso} />}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t("common.done")}
            </Button>
            <Button type="submit" disabled={busy || (!sso && !username)}>
              {t("realms.test")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** 단계 표. LDAP이면 찾은 DN·그룹·정해질 역할도 보인다(OIDC·SAML은 사용자가 없다). */
function TestResult({ result, sso }: { result: RealmTestResult; sso: boolean }) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <Table aria-label={t("realms.steps")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("realms.step")}</TableHead>
            <TableHead>{t("realms.result")}</TableHead>
            <TableHead>{t("realms.message")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {result.steps.map((step) => (
            <TableRow key={step.name}>
              <TableCell>
                {t(`realms.stepNames.${step.name}`, { defaultValue: step.name })}
              </TableCell>
              <TableCell className={step.ok ? "" : "text-destructive"}>
                {t(step.ok ? "realms.ok" : "realms.failed")}
              </TableCell>
              <TableCell className="whitespace-normal break-words">{step.message}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      {!sso && (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
          <dt className="text-muted-foreground">{t("realms.dn")}</dt>
          <dd className={result.dn ? "font-mono text-xs break-all" : undefined}>
            {result.dn ?? "—"}
          </dd>
          <dt className="text-muted-foreground">{t("realms.groupsFound")}</dt>
          <dd>
            {result.groups.length === 0 ? (
              "—"
            ) : (
              <ul className="font-mono text-xs break-all">
                {result.groups.map((g) => (
                  <li key={g}>{g}</li>
                ))}
              </ul>
            )}
          </dd>
          <dt className="text-muted-foreground">{t("users.role")}</dt>
          <dd>{result.role ? t(`roles.${result.role}`) : t("realms.noRole")}</dd>
        </dl>
      )}
    </div>
  );
}
