import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type MigrationSettings = components["schemas"]["MigrationSettings"];
export type MigrationsView = components["schemas"]["MigrationsView"];

/** 서버 기본값·범위(`orbivisor_types::admission`) */
export const DEFAULTS = { send: 2, receive: 2, pct: 80 } as const;
const PER_NODE = { min: 1, max: 16 };
const CLUSTER = { min: 1, max: 256 };
const PCT = { min: 10, max: 100 };
const LINK = { min: 100, max: 400_000 };

/** 입력 칸 글(빈 칸 = 기본값) */
interface Values {
  send: string;
  receive: string;
  cluster: string;
  pct: string;
  network: string;
  link: string;
}

function values(m: Partial<MigrationSettings> | undefined): Values {
  const s = (v: number | undefined) => (v === undefined ? "" : String(v));
  return {
    send: s(m?.send),
    receive: s(m?.receive),
    cluster: s(m?.cluster),
    pct: s(m?.bandwidth_pct),
    network: m?.network ?? "",
    link: s(m?.link_mbps),
  };
}

type Problem = keyof Values;

/** 칸 글 → 보낼 설정(빈 칸과 기본값은 뺀다). 틀린 칸이 있으면 그 칸들 */
export function parseMigration(v: Values): {
  settings: Partial<MigrationSettings>;
  bad: Problem[];
} {
  const bad: Problem[] = [];
  const settings: Partial<MigrationSettings> = {};
  const num = (
    key: Problem,
    text: string,
    range: { min: number; max: number },
    dflt?: number,
  ): number | undefined => {
    const s = text.trim();
    if (s === "") return undefined;
    const n = Number(s);
    if (!Number.isInteger(n) || n < range.min || n > range.max) {
      bad.push(key);
      return undefined;
    }
    return n === dflt ? undefined : n;
  };
  const send = num("send", v.send, PER_NODE, DEFAULTS.send);
  const receive = num("receive", v.receive, PER_NODE, DEFAULTS.receive);
  const cluster = num("cluster", v.cluster, CLUSTER);
  const pct = num("pct", v.pct, PCT, DEFAULTS.pct);
  const link = num("link", v.link, LINK);
  if (send !== undefined) settings.send = send;
  if (receive !== undefined) settings.receive = receive;
  if (cluster !== undefined) settings.cluster = cluster;
  if (pct !== undefined) settings.bandwidth_pct = pct;
  if (link !== undefined) settings.link_mbps = link;
  const network = v.network.trim();
  if (network !== "") {
    if (!/^[0-9a-fA-F:.]+\/\d{1,3}$/.test(network)) bad.push("network");
    else settings.network = network;
  }
  return { settings, bad };
}

const same = (a: Values, b: Values) =>
  (Object.keys(a) as Problem[]).every((k) => a[k].trim() === b[k].trim());

/** 라이브 마이그레이션 보기(도는·기다리는 이동, 노드마다 이동망) — 5초마다 다시 읽는다 */
export function useMigrations(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["migrations"],
    queryFn: () => call(api.GET("/migrations")),
    refetchInterval: 5000,
    enabled,
  });
}

/**
 * 이동 입장 제어 카드(계획 118, 자원·CPU 장): 노드당 보내기·받기·클러스터 동시 수, 대역폭 비율, 이동망(CIDR·링크 속도). 마이그레이션은
 * 더러워지는 속도 × 1.5보다 몫이 클 때만 시작하고 아니면 줄을 선다. 아래에 지금 도는·기다리는 이동을 보인다.
 */
export function MigrationSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  const view = useMigrations(settings.data !== undefined);
  const current = values(settings.data?.spec.migration);
  const [draft, setDraft] = useState<Values | null>(null);
  const [open, setOpen] = useState<"limits" | "network" | null>(null);
  const [bad, setBad] = useState<Problem[]>([]);
  const [error, setError] = useState<string | null>(null);
  const v = draft ?? current;
  const changed = draft !== null && !same(draft, current);
  const title = t("settingsUi.migration.title");
  const set = (key: Problem, text: string) => setDraft({ ...v, [key]: text });

  useSaveUnit({
    id: "migration",
    order,
    title,
    changes: changed ? [t("settingsUi.migration.limits")] : [],
    validate() {
      const parsed = parseMigration(v);
      setBad(parsed.bad);
      return parsed.bad.length === 0;
    },
    async save(latest) {
      setError(null);
      try {
        const { settings: migration } = parseMigration(v);
        await patchSettings(queryClient, latest.revision, {
          migration: migration as MigrationSettings,
        });
        setDraft(null);
        setOpen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setDraft(null);
      setBad([]);
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }
  const limits = view.data?.limits;
  const defaultLimits =
    current.send === "" && current.receive === "" && current.cluster === "" && current.pct === "";
  const numberField = (key: Problem, label: string, help: string, placeholder: string) => (
    <Field
      id={`migration-${key}`}
      label={label}
      help={help}
      error={bad.includes(key) ? `settingsUi.migration.errors.${key}` : undefined}
    >
      {(a11y) => (
        <Input
          id={`migration-${key}`}
          inputMode="numeric"
          value={v[key]}
          placeholder={placeholder}
          disabled={!write || busy}
          className="max-w-40"
          onChange={(e) => set(key, e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <SettingsCard
      id="migration"
      title={title}
      sub={t("settingsUi.allNodes")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="migration-limits"
        name={t("settingsUi.migration.limits")}
        description={t("settingsUi.migration.limitsShort")}
        value={
          limits
            ? t("settingsUi.migration.limitsValue", {
                send: limits.send,
                receive: limits.receive,
                cluster: limits.cluster,
                pct: limits.pct,
              })
            : undefined
        }
        badge={defaultLimits ? "default" : "changed"}
        open={open === "limits"}
        onOpenChange={(o) => setOpen(o ? "limits" : null)}
        canChange={write}
      >
        <div className="grid gap-3 sm:grid-cols-2">
          {numberField(
            "send",
            t("settingsUi.migration.send"),
            t("settingsUi.migration.sendHelp"),
            String(DEFAULTS.send),
          )}
          {numberField(
            "receive",
            t("settingsUi.migration.receive"),
            t("settingsUi.migration.receiveHelp"),
            String(DEFAULTS.receive),
          )}
          {numberField(
            "cluster",
            t("settingsUi.migration.cluster"),
            t("settingsUi.migration.clusterHelp"),
            t("settingsUi.migration.auto"),
          )}
          {numberField(
            "pct",
            t("settingsUi.migration.pct"),
            t("settingsUi.migration.pctHelp"),
            String(DEFAULTS.pct),
          )}
        </div>
      </SettingRow>
      <SettingRow
        id="migration-network"
        name={t("settingsUi.migration.network")}
        description={t("settingsUi.migration.networkShort")}
        value={current.network || t("settingsUi.migration.clusterLink")}
        badge={current.network === "" && current.link === "" ? "default" : "changed"}
        open={open === "network"}
        onOpenChange={(o) => setOpen(o ? "network" : null)}
        canChange={write}
      >
        <div className="grid gap-3 sm:grid-cols-2">
          <Field
            id="migration-network"
            label={t("settingsUi.migration.cidr")}
            help={t("settingsUi.migration.cidrHelp")}
            error={bad.includes("network") ? "settingsUi.migration.errors.network" : undefined}
          >
            {(a11y) => (
              <Input
                id="migration-network"
                value={v.network}
                placeholder="10.0.1.0/24"
                disabled={!write || busy}
                className="max-w-60"
                onChange={(e) => set("network", e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          {numberField(
            "link",
            t("settingsUi.migration.link"),
            t("settingsUi.migration.linkHelp"),
            t("settingsUi.migration.auto"),
          )}
        </div>
      </SettingRow>
      {view.data && <LiveMigrations view={view.data} />}
    </SettingsCard>
  );
}

const mbs = (bps: number | null | undefined) =>
  bps === null || bps === undefined ? "—" : `${Math.round(bps / 1_000_000)} MB/s`;

/** 지금 도는·기다리는 이동과 노드마다의 이동망(읽기 전용) */
function LiveMigrations({ view }: { view: MigrationsView }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 px-4 py-3.5 sm:px-[18px]">
      <span className="text-[13.5px] font-medium">{t("settingsUi.migration.now")}</span>
      {view.migrations.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t("settingsUi.migration.none")}</p>
      ) : (
        <table className="w-full text-xs">
          <thead className="text-left text-muted-foreground">
            <tr>
              <th className="py-1 font-medium">{t("settingsUi.migration.vm")}</th>
              <th className="py-1 font-medium">{t("settingsUi.migration.state")}</th>
              <th className="py-1 text-right font-medium">{t("settingsUi.migration.dirty")}</th>
              <th className="py-1 text-right font-medium">{t("settingsUi.migration.share")}</th>
              <th className="py-1 text-right font-medium">{t("settingsUi.migration.eta")}</th>
            </tr>
          </thead>
          <tbody>
            {view.migrations.map((m) => (
              <tr key={m.task} className="border-t">
                <td className="py-1">{m.vm_name}</td>
                <td className="py-1">
                  {m.waiting
                    ? t("settingsUi.migration.waiting", {
                        position: m.position ?? "?",
                        reason: t(`settingsUi.migration.wait.${m.waiting}`),
                      })
                    : t("settingsUi.migration.running")}
                </td>
                <td className="py-1 text-right tabular-nums">{mbs(m.dirty_bps)}</td>
                <td className="py-1 text-right tabular-nums">{mbs(m.slots?.share_bps)}</td>
                <td className="py-1 text-right tabular-nums">
                  {m.eta_secs === null || m.eta_secs === undefined ? "—" : `${m.eta_secs}s`}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <p className="text-xs text-muted-foreground">
        {view.links
          .map((l) =>
            t("settingsUi.migration.linkLine", {
              name: l.name,
              mbps: l.link_mbps,
              assumed: l.assumed ? t("settingsUi.migration.assumed") : "",
              slot: mbs(l.slot_bps),
            }),
          )
          .join(" · ")}
      </p>
    </div>
  );
}
