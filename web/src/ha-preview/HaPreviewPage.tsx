import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useCluster, useList } from "@/api/live";
import type { HaSimRequest, HaSimResponse } from "@/api/types";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  clock,
  defaultTarget,
  eventText,
  haNodes,
  NO_TOGGLES,
  outcomeText,
  overrides,
  type Preset,
  presets,
  presetSecs,
  type Toggles,
} from "@/ha-preview/preview";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";

/**
 * 장애 미리보기(계획 117 §e): 노드 하나와 경우(설계 §5 경우 표의 줄)를 고르면 서버가 리더의 실제 판단을 모의 시계로 돌린 시간 줄과
 * VM마다의 결과를 보인다. "바꿔 보기"는 저장하지 않고 프로필·전원 끄기 펜싱·위트니스를 바꾼 것처럼 다시 센다. 고르기는 모두 이
 * 화면 안의 칸이다(가용성 항목의 탭 줄은 다른 화면과 같다).
 */
export function HaPreviewPage() {
  const { t } = useTranslation();
  const nodes = useList("node");
  const cluster = useCluster();
  const leader = cluster.data?.leader;
  const all = nodes.data ?? [];
  const [picked, setPicked] = useState<string>();
  const target = picked ?? defaultTarget(all, leader);
  const cards = target ? presets(all, target, leader) : [];
  const [chosen, setChosen] = useState("power");
  const preset = cards.find((p) => p.id === chosen) ?? cards[0];
  const [toggles, setToggles] = useState<Toggles>(NO_TOGGLES);
  const request: HaSimRequest | undefined = preset && {
    scenario: preset.scenario,
    overrides: overrides(toggles),
  };
  const result = useQuery({
    queryKey: ["ha-simulate", request],
    queryFn: () => call(api.POST("/ha/simulate", { body: request! })),
    enabled: request !== undefined,
    retry: false,
  });
  const toggle = (key: keyof Toggles, value: string) =>
    setToggles((old) => ({ ...old, [key]: value }));

  return (
    <div className="flex flex-col gap-4 break-keep">
      <PageHeader
        id="ha-preview-title"
        nav="/ha-preview"
        help="haPreview"
        intro={t("haPreview.intro")}
      />
      {!nodes.isSuccess && <ListPending error={nodes.error} />}
      {nodes.isSuccess && (
        <Section
          title={t("haPreview.scenarios")}
          description={t("haPreview.scenariosHint")}
          actions={
            <label className="flex items-center gap-2 text-sm">
              {t("haPreview.node")}
              <NativeSelect
                aria-label={t("haPreview.node")}
                value={target ?? ""}
                onChange={(e) => setPicked(e.target.value)}
              >
                {haNodes(all).map((n) => (
                  <NativeSelectOption key={n.id} value={n.name}>
                    {n.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </label>
          }
        >
          <div
            className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4"
            role="group"
            aria-label={t("haPreview.scenarios")}
          >
            {cards.map((p) => (
              <ScenarioCard
                key={p.id}
                preset={p}
                selected={p.id === preset?.id}
                onPick={() => setChosen(p.id)}
              />
            ))}
          </div>
        </Section>
      )}
      <Section title={t("haPreview.toggles")} description={t("haPreview.togglesHint")}>
        <div className="flex flex-wrap gap-4 text-sm">
          <Choice
            label={t("haPreview.profile")}
            value={toggles.profile}
            onChange={(v) => toggle("profile", v)}
            options={[
              ["", t("haPreview.asIs")],
              ["safe", t("haPreview.profiles.safe")],
              ["fast", t("haPreview.profiles.fast")],
            ]}
          />
          <Choice
            label={t("haPreview.power")}
            value={toggles.power}
            onChange={(v) => toggle("power", v)}
            options={[
              ["", t("haPreview.asIs")],
              ["on", t("haPreview.on")],
              ["off", t("haPreview.off")],
            ]}
          />
          <Choice
            label={t("haPreview.witness")}
            value={toggles.witness}
            onChange={(v) => toggle("witness", v)}
            options={[
              ["", t("haPreview.asIs")],
              ["on", t("haPreview.on")],
              ["off", t("haPreview.off")],
            ]}
          />
        </div>
      </Section>
      {result.isError && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, result.error)}
        </p>
      )}
      {result.isFetching && !result.data && (
        <p className="text-sm text-muted-foreground">{t("haPreview.running")}</p>
      )}
      {result.data && <Result data={result.data} />}
    </div>
  );
}

function ScenarioCard({
  preset,
  selected,
  onPick,
}: {
  preset: Preset;
  selected: boolean;
  onPick: () => void;
}) {
  const { t } = useTranslation();
  const leader = "node" in preset.scenario ? preset.scenario.node : undefined;
  return (
    <button
      type="button"
      aria-pressed={selected}
      onClick={onPick}
      className={cn(
        "flex flex-col gap-1 rounded-lg border bg-card p-3 text-left text-sm hover:bg-accent",
        selected && "border-primary ring-1 ring-primary",
      )}
    >
      <span className="font-medium">{t(`haPreview.preset.${preset.id}.title`)}</span>
      <span className="text-muted-foreground">
        {t(`haPreview.preset.${preset.id}.text`, { secs: presetSecs(preset), node: leader })}
      </span>
      <span className="text-xs text-muted-foreground">
        {t("haPreview.row", { row: preset.row })}
      </span>
    </button>
  );
}

function Choice({
  label,
  value,
  onChange,
  options,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: [string, string][];
}) {
  return (
    <label className="flex items-center gap-2">
      {label}
      <NativeSelect aria-label={label} value={value} onChange={(e) => onChange(e.target.value)}>
        {options.map(([v, text]) => (
          <NativeSelectOption key={v} value={v}>
            {text}
          </NativeSelectOption>
        ))}
      </NativeSelect>
    </label>
  );
}

function Result({ data }: { data: HaSimResponse }) {
  const { t } = useTranslation();
  const a = data.assumptions;
  return (
    <Section
      title={t("haPreview.result")}
      description={t(data.quorum_kept ? "haPreview.quorumKept" : "haPreview.quorumLost", {
        voters: data.voters,
        majority: data.majority,
      })}
    >
      <div className="grid gap-4 lg:grid-cols-2">
        <div className="flex flex-col gap-2">
          <h3 className="text-sm font-medium">{t("haPreview.timeline")}</h3>
          <ol
            aria-label={t("haPreview.timeline")}
            className="flex flex-col gap-1 border-l pl-3 text-sm"
          >
            {data.events.map((e, i) => (
              <li key={i} className="flex gap-3">
                <span className="w-10 shrink-0 font-mono text-muted-foreground tabular-nums">
                  {clock(e.at_secs)}
                </span>
                <span>{eventText(t, e)}</span>
              </li>
            ))}
          </ol>
        </div>
        <div className="flex flex-col gap-2">
          <h3 className="text-sm font-medium">{t("haPreview.vms")}</h3>
          {data.vms.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("haPreview.noVms")}</p>
          ) : (
            <table aria-label={t("haPreview.vms")} className="text-sm">
              <thead>
                <tr className="text-left text-muted-foreground">
                  <th className="py-1 pr-3 font-normal">{t("haPreview.vmName")}</th>
                  <th className="py-1 pr-3 font-normal">{t("haPreview.vmHa")}</th>
                  <th className="py-1 font-normal">{t("haPreview.vmOutcome")}</th>
                </tr>
              </thead>
              <tbody>
                {data.vms.map((v) => (
                  <tr key={v.vm} className="border-t">
                    <td className="py-1 pr-3 font-medium">{v.name}</td>
                    <td className="py-1 pr-3">{v.ha ? "HA" : "—"}</td>
                    <td className="py-1">
                      <StatusChip
                        tone={
                          v.outcome === "unaffected" || v.outcome === "migrated"
                            ? "success"
                            : v.outcome === "restarted" || v.outcome === "moved"
                              ? "warning"
                              : "danger"
                        }
                        hint={
                          v.outcome === "stopped"
                            ? stateHint(v.ha ? "ha.simStopped" : "ha.simStoppedPlain")
                            : v.outcome === "waiting"
                              ? stateHint("ha.simWaiting")
                              : v.outcome === "degraded" && stateHint("ha.simDegraded")
                        }
                      >
                        {outcomeText(t, v)}
                      </StatusChip>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          {(data.hidden_vms ?? 0) > 0 && (
            <p className="text-xs text-muted-foreground">
              {t("haPreview.hidden", { count: data.hidden_vms })}
            </p>
          )}
        </div>
      </div>
      <p className="text-xs text-muted-foreground">
        {t("haPreview.assumptions", {
          election: a.election_secs,
          reelection: a.reelection_secs,
          power: a.power_off_secs,
          start: a.vm_start_secs,
          boot: a.node_boot_secs,
          acpi: a.acpi_secs,
          daemon: a.daemon_restart_secs,
        })}
      </p>
    </Section>
  );
}
