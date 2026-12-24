// 역할 작성기 서랍(만들기 개편 CX-5, 설계 §10 줄 17·§4.8): 만들기와 고치기가 같은 작성기다. 패널은 이름·설명, "역할에서 복사"(내장
// 역할을 시작점으로 — 프리셋), 권한 영역(접두사)마다 하나 — 누르면 그 영역의 권한을 찾아 여럿 고르는 창. 요청은 지금 대화상자
// 그대로(권한은 `PRIVILEGES` 차례 + 이 웹이 모르는 권한은 끝에 그대로 — `POST /access-roles`·`PUT …` + `If-Match`).
import { useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { AccessRole } from "@/api/types";
import { PRIVILEGES, type Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { validName } from "@/vms/form";

export interface RoleValues {
  name: string;
  description: string;
  /** 고른 권한(이 웹이 아는 것) */
  privileges: string[];
  /** 이 웹이 모르는 권한(새 서버가 더한 것) — 고를 칸이 없으니 그대로 둔다 */
  unknown: string[];
  /** 복사해 온 역할 이름 */
  from: string | null;
}

interface RoleWorld {
  roles: readonly AccessRole[];
}

type RoleRequest =
  | { name: string; privileges: string[]; description: string }
  | { privileges: string[]; description: string };

const RESERVED = ["admin", "operator", "auditor", "viewer", "none"];

/** 권한 영역(접두사)별 — `system`·`vm`·`backup`… */
export const PRIVILEGE_AREAS: { id: string; privileges: Privilege[] }[] = (() => {
  const areas = new Map<string, Privilege[]>();
  for (const p of PRIVILEGES) {
    const head = p.split(".")[0]!;
    areas.set(head, [...(areas.get(head) ?? []), p]);
  }
  return [...areas].map(([id, privileges]) => ({ id, privileges }));
})();

const known = (p: string) => (PRIVILEGES as readonly string[]).includes(p);

export function roleValues(role: AccessRole | null): RoleValues {
  return {
    name: role?.name ?? "",
    description: role?.description ?? "",
    privileges: (role?.privileges ?? []).filter(known),
    unknown: (role?.privileges ?? []).filter((p) => !known(p)),
    from: null,
  };
}

/** 보내는 권한: 이 웹의 차례대로, 모르는 것은 끝에 */
export function rolePrivileges(v: RoleValues): string[] {
  const chosen = new Set(v.privileges);
  return [...PRIVILEGES.filter((p) => chosen.has(p)), ...v.unknown];
}

/** 지금 대화상자의 요청 본문 그대로 */
export function roleRequest(v: RoleValues, editing: boolean): RoleRequest {
  const privileges = rolePrivileges(v);
  return editing
    ? { privileges, description: v.description }
    : { name: v.name, privileges, description: v.description };
}

export function roleProblems(v: RoleValues, editing: boolean): Problem[] {
  const out: Problem[] = [];
  if (!editing && (!validName(v.name) || RESERVED.includes(v.name))) {
    out.push({
      at: "basics",
      key: "create.role.badName",
      level: "error",
      source: "browser",
      field: "role-name",
    });
  }
  // 권한이 없다는 말은 이름을 넣은 뒤에(빈 서랍이 처음부터 빨갛지 않게 — 이름이 비면 그 문제가 만들기를 막는다)
  if ((editing || v.name !== "") && v.privileges.length + v.unknown.length === 0) {
    out.push({
      at: editing ? `area-${PRIVILEGE_AREAS[0]!.id}` : "start",
      key: "create.role.noPrivileges",
      level: "error",
      source: "browser",
    });
  }
  return out;
}

const builtinName = (t: TFunction, role: AccessRole) =>
  role.builtin ? t(`roles.${role.name}`) : role.name;

/** 이름·설명 작은 폼(적용·Enter에 넣음) */
function Basics({ v, choose, editing }: PickerProps<RoleValues, RoleWorld> & { editing: boolean }) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.name);
  const [description, setDescription] = useState(v.description);
  return (
    <PickerForm onApply={() => choose({ ...v, name: editing ? v.name : name, description })}>
      {!editing && (
        <Field id="role-name" label={t("common.name")} help={t("create.role.nameHelp")}>
          {(a11y) => (
            <Input
              id="role-name"
              autoComplete="off"
              value={name}
              onChange={(e) => setName(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Field
        id="role-description"
        label={t("roleEditor.description")}
        help={t("create.role.descriptionHelp")}
      >
        <Input
          id="role-description"
          autoComplete="off"
          value={description}
          onChange={(e) => setDescription(e.target.value)}
        />
      </Field>
    </PickerForm>
  );
}

function roleSpec(
  t: TFunction,
  role: AccessRole | null,
  onDone: (saved: string) => Promise<unknown>,
): ComposerSpec<RoleValues, RoleRequest, RoleWorld> {
  const editing = role !== null;
  const areaPanels: PanelSpec<RoleValues, RoleWorld>[] = PRIVILEGE_AREAS.map((area, i) => ({
    id: `area-${area.id}`,
    title: t(`create.role.area.${area.id}`, { defaultValue: area.id }),
    at: { col: (i % 3) + 1, row: Math.floor(i / 3) + 2 },
    wide: true,
    summary: (v) => {
      const count = area.privileges.filter((p) => v.privileges.includes(p)).length;
      return count === 0 ? "" : t("create.role.count", { count, total: area.privileges.length });
    },
    picker: ({ v, set }) => {
      const chosen = area.privileges.filter((p) => v.privileges.includes(p));
      const others = v.privileges.filter((p) => !area.privileges.includes(p as Privilege));
      return (
        <MultiPick
          label={t("create.role.areaPick", { area: t(`create.role.area.${area.id}`) })}
          items={area.privileges.map((p) => ({ id: p, label: p }))}
          value={chosen}
          all={chosen.length === area.privileges.length}
          onAll={(on) => set({ ...v, privileges: on ? [...others, ...area.privileges] : others })}
          onChange={(next) => set({ ...v, privileges: [...others, ...next] })}
        />
      );
    },
  }));
  return {
    id: "role",
    title: () =>
      editing ? t("create.role.editTitle", { name: role.name }) : t("roleEditor.createTitle"),
    initial: () => roleValues(role),
    cols: 3,
    panels: [
      {
        id: "basics",
        title: editing ? t("roleEditor.description") : t("create.role.basics"),
        required: !editing,
        at: { col: 1, row: 1, span: editing ? 3 : 1 },
        summary: (v) =>
          editing ? v.description : [v.name, v.description].filter(Boolean).join(" — "),
        filled: (v) => editing || v.name !== "",
        picker: (p) => <Basics {...p} editing={editing} />,
      },
      {
        id: "start",
        title: t("create.role.start"),
        at: { col: 2, row: 1, span: 2 },
        visible: () => !editing,
        summary: (v) => {
          const from = v.from;
          return from ? t("create.role.from", { name: from }) : "";
        },
        picker: ({ v, ctx, choose }) => (
          <ChoiceList
            label={t("create.role.start")}
            choices={ctx.world.roles.map((r) => ({
              id: r.id ?? r.name,
              label: builtinName(t, r),
              detail: t("create.role.privilegeCount", { count: r.privileges.length }),
              group: r.builtin ? t("roleEditor.builtin") : undefined,
              current: v.from === builtinName(t, r),
              onChoose: () =>
                choose({
                  ...v,
                  privileges: r.privileges.filter(known),
                  unknown: r.privileges.filter((p) => !known(p)),
                  from: builtinName(t, r),
                }),
            }))}
          />
        ),
      },
      ...areaPanels,
    ],
    problems: (v) => roleProblems(v, editing),
    request: (v) => roleRequest(v, editing),
    submit: async (body) => {
      const name = editing ? role.name : (body as { name: string }).name;
      if (editing) {
        await call(
          api.PUT("/access-roles/{key}", {
            params: { path: { key: role.id! }, header: { "If-Match": role.revision } },
            body,
          }),
        );
      } else {
        await call(api.POST("/access-roles", { body: body as RoleRequest & { name: string } }));
      }
      toast.success(t("create.role.saved", { name }));
      await onDone(name);
      return { name };
    },
    sentence: (v) =>
      [
        t("create.role.sentence", {
          name: (editing ? role.name : v.name) || "…",
          count: v.privileges.length + v.unknown.length,
        }),
        // 이 웹이 모르는 권한은 그대로 보낸다
        v.unknown.length > 0 && t("roleEditor.kept", { privileges: v.unknown.join(", ") }),
      ]
        .filter(Boolean)
        .join(" "),
  };
}

export function RoleComposer({
  role,
  roles,
  onClose,
  onDone,
}: {
  /** 고칠 역할(없으면 만들기) */
  role: AccessRole | null;
  roles: readonly AccessRole[];
  onClose(): void;
  onDone(saved: string): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  // 작성기는 처음 값을 한 번 셈하므로 흐름 계약은 고정해 둔다
  const [spec] = useState(() => roleSpec(t, role, onDone));
  const ctx = useMemo<CreateCtx<RoleWorld>>(
    () => ({ world: { roles }, perms, folder: "", ready: true }),
    [roles, perms],
  );
  return <Composer spec={spec} ctx={ctx} as="sheet" edit={role !== null} onClose={onClose} />;
}
