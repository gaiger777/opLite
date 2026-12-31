// 사용자·권한 › 그룹(계획 62 설계 §13 웹): 로컬 그룹과 외부 그룹 연결.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, Trash2, Users } from "lucide-react";
import { lazy, Suspense, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useUsers } from "@/accounts/UsersPage";
import { api, ApiError, call } from "@/api/client";
import type { ExternalGroupRef, Group } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useCreateParam } from "@/lib/createParam";
import { useGroups } from "@/permissions/grants";
import { checkGroup, type GroupValues, groupSpec } from "@/permissions/groupForm";

// 만들기 빠른 카드(만들기 개편 CX-5) — 작성기 조각과 문구는 처음 열 때 받는다.
const QuickGroup = lazy(() => import("@/accounts/create/load").then((m) => m.quickGroup()));

/** 설정 › 그룹: 로컬 멤버와 연결한 디렉터리 그룹(LDAP·OIDC 영역의 그룹 이름) */
export function GroupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const queryClient = useQueryClient();
  const groups = useGroups(admin);
  const users = useUsers(admin);
  // 고치기, 또는 빠른 카드의 "자세히…"(같은 값을 들고 대화상자로)
  const [editing, setEditing] = useState<Group | { draft: GroupValues } | null>(null);
  // 빠른 카드(만들기 개편 CX-5): 한 번 펼치면 남겨 둔다(접어도 값이 남게). 넘겨받은 초안이 오면 새로 그린다(`key`).
  const [creating, setCreating] = useState(false);
  const [card, setCard] = useState<{ key: number; draft?: string } | null>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const create = (draft?: string) => {
    setCard((c) => (draft || !c ? { key: (c?.key ?? 0) + 1, draft } : c));
    setCreating(true);
  };
  useCreateParam(({ draft }) => create(draft), admin);
  const [removing, setRemoving] = useState<Group | null>(null);
  const userName = useMemo(() => new Map(users.data?.map((u) => [u.id, u.name])), [users.data]);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["groups"] });

  const groupState = useTableState("groups");
  const groupColumns: Column<Group>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (g) => g.name,
      className: "font-medium",
      cell: (g) => (
        <span className="flex flex-col">
          <span>{g.name}</span>
          {g.spec.description && (
            <span className="text-xs font-normal text-muted-foreground">{g.spec.description}</span>
          )}
        </span>
      ),
    },
    {
      id: "members",
      header: t("groupEditor.members"),
      className: "max-w-80 whitespace-normal",
      value: (g) => g.spec.members?.length ?? 0,
      cell: (g) =>
        (g.spec.members ?? []).map((id) => userName.get(id) ?? id.slice(-8)).join(", ") || "—",
    },
    {
      id: "external",
      header: t("groupEditor.external"),
      priority: 2,
      className: "whitespace-normal",
      cell: (g) => (g.spec.external ?? []).map((e) => `${e.realm}: ${e.group}`).join(", ") || "—",
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (g) => (
        <RowActions
          name={g.name}
          primary={{ id: "edit", label: t("table.edit"), onSelect: () => setEditing(g) }}
          items={[
            {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: () => setRemoving(g),
            },
          ]}
        />
      ),
    },
  ];

  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/groups" />
        <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="groups-title"
        nav="/settings/groups"
        intro={t("help.groups.intro")}
        actions={
          <Button ref={opener} aria-expanded={creating} onClick={() => create()}>
            <Plus />
            {t("groupEditor.createTitle")}
          </Button>
        }
      />
      {card && (
        <Suspense fallback={null}>
          <QuickGroup
            key={card.key}
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                setTimeout(() => opener.current?.focus());
              }
            }}
            users={users.data ?? []}
            draft={card.draft}
            onMore={(draft) => {
              setCreating(false);
              setEditing({ draft });
            }}
            onDone={changed}
          />
        </Suspense>
      )}
      <DataTable
        id="groups"
        labelledBy="groups-title"
        rows={groups.data ?? []}
        columns={groupColumns}
        rowId={(g) => g.id}
        rowName={(g) => g.name}
        query={groups}
        state={groupState}
        search={(g) => `${g.name} ${g.spec.description ?? ""}`}
        pageSize="fit"
        empty={t("groupEditor.empty")}
        emptyState={
          <EmptyState
            icon={Users}
            title={t("groupEditor.empty")}
            description={t("help.groups.empty")}
            help="groups.page"
          />
        }
      />
      {editing && (
        <GroupDialog
          group={"draft" in editing ? null : editing}
          draft={"draft" in editing ? editing.draft : undefined}
          onClose={() => setEditing(null)}
          onDone={changed}
        />
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("groupEditor.deleteTitle", { name: removing?.name ?? "" })}
        description={t("groupEditor.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          // `group_in_use`는 HA 그룹과 같은 코드라 여기서 문구를 고른다.
          await call(
            api.DELETE("/groups/{key}", { params: { path: { key: removing!.id } } }),
          ).catch((e: unknown) => {
            throw e instanceof ApiError && e.code === "group_in_use"
              ? new Error(t("groupEditor.inUse", { message: e.message }))
              : e;
          });
          toast.success(t("groupEditor.deleted", { name: removing!.name }));
          await changed();
        }}
      />
    </div>
  );
}

function GroupDialog({
  group,
  draft,
  onClose,
  onDone,
}: {
  group: Group | null;
  /** 만들기: 빠른 카드의 "자세히…"가 넘긴 값 */
  draft?: GroupValues;
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const users = useUsers();
  const realms = useQuery({
    queryKey: ["realms"],
    queryFn: () => call(api.GET("/realms")),
    select: (list) => list.items,
  });
  const [name, setName] = useState(group?.name ?? draft?.name ?? "");
  const [description, setDescription] = useState(
    group?.spec.description ?? draft?.description ?? "",
  );
  const [members, setMembers] = useState<ReadonlySet<string>>(
    () => new Set(group?.spec.members ?? draft?.members ?? []),
  );
  const [external, setExternal] = useState<ExternalGroupRef[]>(
    group?.spec.external ?? draft?.external ?? [],
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 지운 영역(목록을 읽은 뒤에만 안다). 선택 칸에 "(지워짐)"으로 보이고 저장을 막는다(리뷰 2).
  const deleted = (realm: string) =>
    realm !== "" && realms.isSuccess && !realms.data.some((r) => r.name === realm);

  async function submit() {
    const values = { name, description, members: [...members], external };
    const found = checkGroup(values, { creating: !group, deleted });
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = groupSpec(values);
    if (group) {
      await call(
        api.PUT("/groups/{key}", {
          params: { path: { key: group.id }, header: { "If-Match": group.revision } },
          body: { labels: group.labels, spec },
        }),
      );
    } else {
      await call(api.POST("/groups", { body: { name, spec } }));
    }
    toast.success(t("groupEditor.saved", { name }));
    await onDone();
  }

  return (
    <FormDialog
      size="lg"
      title={
        group ? t("groupEditor.editTitle", { name: group.name }) : t("groupEditor.createTitle")
      }
      submitLabel={group ? t("common.save") : t("common.create")}

      onClose={onClose}
      onSubmit={submit}
    >
      {!group && (
        <Field
          id="group-name"
          label={t("common.name")}
          error={errors.name}
          help={t("help.groups.name")}
        >
          {(a11y) => (
            <Input
              id="group-name"
              autoComplete="off"
              value={name}
              onChange={(e) => setName(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Field
        id="group-description"
        label={t("roleEditor.description")}
        help={t("help.groups.description")}
      >
        {(a11y) => (
          <Input
            id="group-description"
            autoComplete="off"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1 text-sm font-medium">{t("groupEditor.members")}</legend>
        <div className="flex max-h-40 flex-col gap-1.5 overflow-y-auto">
          {(users.data ?? []).map((u) => (
            <div key={u.id} className="flex items-center gap-2">
              <Checkbox
                id={`member-${u.id}`}
                checked={members.has(u.id)}
                onCheckedChange={(v) =>
                  setMembers((prev) => {
                    const next = new Set(prev);
                    if (v === true) {
                      next.add(u.id);
                    } else {
                      next.delete(u.id);
                    }
                    return next;
                  })
                }
              />
              <Label htmlFor={`member-${u.id}`}>{u.name}</Label>
            </div>
          ))}
        </div>
      </fieldset>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("groupEditor.external")}</legend>
        <p className="text-xs text-muted-foreground">{t("groupEditor.externalHint")}</p>
        {errors.external && (
          <p role="alert" className="text-xs text-destructive">
            {t(errors.external)}
          </p>
        )}
        {external.map((e, i) => (
          <div key={i} className="flex items-center gap-2">
            <NativeSelect
              aria-label={t("groupEditor.realm")}
              value={e.realm}
              onChange={(ev) =>
                setExternal(
                  external.map((x, j) => (j === i ? { ...x, realm: ev.target.value } : x)),
                )
              }
            >
              <NativeSelectOption value="">{t("groupEditor.realm")}</NativeSelectOption>
              {deleted(e.realm) && (
                <NativeSelectOption value={e.realm}>
                  {t("common.deletedName", { name: e.realm })}
                </NativeSelectOption>
              )}
              {(realms.data ?? []).map((r) => (
                <NativeSelectOption key={r.name} value={r.name}>
                  {r.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <Input
              aria-label={t("groupEditor.groupName")}
              placeholder="cn=team-a,ou=groups,dc=example,dc=com"
              value={e.group}
              onChange={(ev) =>
                setExternal(
                  external.map((x, j) => (j === i ? { ...x, group: ev.target.value } : x)),
                )
              }
            />
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("groupEditor.removeExternal")}
              onClick={() => setExternal(external.filter((_, j) => j !== i))}
            >
              <Trash2 />
            </Button>
          </div>
        ))}
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setExternal([...external, { realm: "", group: "" }])}
          >
            <Plus />
            {t("groupEditor.addExternal")}
          </Button>
        </div>
      </fieldset>
    </FormDialog>
  );
}
