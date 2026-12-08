// 보안 그룹 빠른 카드(CX-4, 설계 §7·§14 물음 9): 목록 위 제자리. 이름과 규칙 프리셋 넷("SSH만"·"웹 80·443"·"DB — 같은 그룹에서
// 5432·3306"·"모두 막기") 또는 "빈 그룹"이 같은 `POST /security-groups`의 `spec.rules`를 채운다(요청 꼴 그대로, 값만 다름 — 빈 그룹
// 대신 규칙 있는 그룹). 이름은 프리셋을 따라 겹치지 않게 자동, 설명은 칩. 빈 그룹은 전처럼 규칙을 적도록 그 그룹 화면으로 간다.
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Rule } from "@/api/types";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";
import { settled } from "@/networks/create/common";
import { MAX_DESCRIPTION } from "@/security-groups/rules";
import { validName } from "@/vms/form";

export const SG_PRESETS = ["ssh", "web", "db", "deny", "empty"] as const;
export type SgPreset = (typeof SG_PRESETS)[number];

/** 서버 기능(모든 노드): 원격 그룹 규칙 */
const REMOTE_GROUP = "sg-remote-group";

/** 프리셋의 규칙(지금 `Rule` 꼴). DB는 같은 그룹(`remote_group` = 자기 이름)에서만 연다. */
export function presetRules(preset: SgPreset, name: string): Rule[] {
  const tcpIn = (ports: string, from?: string): Rule => ({
    direction: "in",
    action: "accept",
    protocol: "tcp",
    ports,
    ...(from && { remote_group: from }),
  });
  switch (preset) {
    case "ssh":
      return [tcpIn("22")];
    case "web":
      return [tcpIn("80"), tcpIn("443")];
    case "db":
      return [tcpIn("5432", name), tcpIn("3306", name)];
    case "deny":
      // 들어오는 것은 규칙이 없으면 막힌다 — 나가는 것도 막는다
      return [{ direction: "out", action: "drop" }];
    case "empty":
      return [];
  }
}

const BASE: Record<SgPreset, string> = {
  ssh: "ssh",
  web: "web",
  db: "db",
  deny: "deny-all",
  empty: "group",
};

export interface SgForm {
  name: string;
  /** 이름을 작성기가 골랐는지(사람이 고치면 거짓 — 프리셋을 바꿔도 그대로) */
  nameAuto: boolean;
  preset: SgPreset;
  description: string;
}

/** 옛 대화상자가 보내던 `POST /security-groups` 본문 꼴 그대로(규칙만 프리셋에서) */
export function sgRequest(v: SgForm) {
  return {
    name: v.name,
    spec: {
      rules: presetRules(v.preset, v.name),
      ...(v.description !== "" && { description: v.description }),
    },
  };
}

/** 옛 대화상자의 검사 그대로 + DB 프리셋은 원격 그룹 기능이 모든 노드에 있어야 함 */
export function sgError(v: SgForm, remoteGroups: boolean): string | null {
  if (!validName(v.name)) {
    return "forms.name";
  }
  if (v.description.length > MAX_DESCRIPTION) {
    return "securityGroups.errors.description";
  }
  if (v.preset === "db" && !remoteGroups) {
    return "netCreate.sg.dbUpgrading";
  }
  return null;
}

export function SgQuick({
  open,
  onOpenChange,
  onCreated,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 다른 화면 위에서 연 것(VM 만들기): 만든 그룹 이름을 받는다 — 그룹 화면으로 옮기지 않는다 */
  onCreated?(name: string): void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const groups = useList("security-group");
  const nodes = useList("node");
  const taken = (groups.data ?? []).map((g) => g.name);
  const remoteGroups =
    nodes.data !== undefined &&
    nodes.data.length > 0 &&
    nodes.data.every((n) => (n.status.features ?? []).includes(REMOTE_GROUP));
  if (!settled(groups) || !settled(nodes)) {
    return null;
  }
  const named = (preset: SgPreset) => uniqueName(BASE[preset], taken);
  return (
    <QuickCreate<SgForm>
      title={t("securityGroups.createTitle")}
      openLabel={t("securityGroups.createTitle")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({ name: named("ssh"), nameAuto: true, preset: "ssh", description: "" })}
      fields={(v, set) => (
        <>
          <Field
            id="group-name"
            label={t("common.name")}
            help={v.nameAuto ? t("netCreate.sg.nameAuto") : t("help.securityGroups.name")}
          >
            {(a11y) => (
              <Input
                id="group-name"
                autoComplete="off"
                value={v.name}
                onChange={(e) => set({ name: e.target.value, nameAuto: false })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="group-preset"
            label={t("netCreate.sg.rules")}
            help={t(`netCreate.sg.hint.${v.preset}`)}
          >
            {(a11y) => (
              <NativeSelect
                id="group-preset"
                className="w-full"
                value={v.preset}
                onChange={(e) => {
                  const preset = e.target.value as SgPreset;
                  set({ preset, ...(v.nameAuto && { name: named(preset) }) });
                }}
                {...a11y}
              >
                {SG_PRESETS.map((p) => (
                  <NativeSelectOption key={p} value={p} disabled={p === "db" && !remoteGroups}>
                    {t(`netCreate.sg.preset.${p}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        </>
      )}
      chips={(v, set) => [
        {
          id: "description",
          label: t("securityGroups.descriptionOptional"),
          value: v.description || "—",
          field: (
            <Field
              id="group-description"
              label={t("securityGroups.descriptionOptional")}
              help={t("help.securityGroups.description")}
            >
              {(a11y) => (
                <Input
                  id="group-description"
                  value={v.description}
                  onChange={(e) => set({ description: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const key = sgError(v, remoteGroups);
        return key ? t(key) : null;
      }}
      onCreate={async (v) => {
        const body = sgRequest(v);
        await call(api.POST("/security-groups", { body }));
        const text = t("securityGroups.created", { name: v.name });
        toast.success(text);
        if (onCreated) {
          onCreated(v.name);
        } else if (body.spec.rules.length === 0) {
          // 빈 그룹은 규칙을 적도록 그 그룹 화면으로(전과 같음)
          void navigate(`/security-groups/${encodeURIComponent(v.name)}`);
        }
        return text;
      }}
    />
  );
}
