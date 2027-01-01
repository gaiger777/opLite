import { ArrowDown, ArrowUp, Plus, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useParams } from "react-router";
import { toast } from "sonner";

import { ApiError, api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { SecurityGroup } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { ResourceHeader } from "@/components/ResourceHeader";
import { TerraformChip, useConfigMenu } from "@/declarative/ConfigMenu";
import { useVisit } from "@/components/PinButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { undoToast } from "@/lib/undo";
import { PathCheckCard } from "@/security-groups/PathCheck";
import {
  emptyRule,
  fromRule,
  hasPorts,
  MAX_DESCRIPTION,
  MAX_RULES,
  moveRule,
  type RuleRow,
  toRule,
  validateRules,
} from "@/security-groups/rules";
import { groupNics } from "@/routing/routing";
import { AuditChip, groupUsers } from "@/security-groups/SecurityGroupsPage";
import { blockedCount, type FlowSimulation, simulateGroups } from "@/flows/actions";
import { FLOW_OBSERVE, type SecurityGroupHits, useHits } from "@/flows/api";
import { Stamp } from "@/components/Stamp";

/** 원격 그룹 규칙·기록만 모드(계획 89-1)의 기능: 노드를 읽을 수 있고 모든 노드가 알릴 때만 고르게 한다(섞인 판은 409). */
const REMOTE_GROUP = "sg-remote-group";
const AUDIT = "sg-audit";
/** 맞은 수·돌려 보기의 기간(지난 7일 — 설계 §11 "저장 전 돌려 보기") */
const HITS_DAYS = 7;

/** 보안 그룹 하나: 설명과 규칙 표. 쓰기 권한이 없으면 읽기만 한다. */
export function SecurityGroupPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const groups = useList("security-group");
  if (!groups.data) {
    return <ListPending error={groups.error} />;
  }
  const group = groups.data.find((g) => g.name === name);
  if (!group) {
    return <h1 className="text-xl font-semibold">{t("securityGroups.notFound", { name })}</h1>;
  }
  return <RulesEditor key={group.id} group={group} groupNames={groups.data.map((g) => g.name)} />;
}

function RulesEditor({ group, groupNames }: { group: SecurityGroup; groupNames: string[] }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const write = perms.can("write", "security-group");
  const vms = useList("vm");
  const networks = useList("network");
  const nodes = useList("node");
  const cluster = (feature: string) =>
    nodes.data !== undefined &&
    nodes.data.length > 0 &&
    nodes.data.every((n) => (n.status.features ?? []).includes(feature));
  const savedMode = group.spec.mode ?? "enforce";
  // 단순 NIC(nftables)와 SDN NIC(OVN ACL, 계획 66)
  const nics = vms.data && networks.data ? groupNics(group, vms.data, networks.data) : undefined;
  useVisit({ kind: "security-group", id: group.id, name: group.name });
  // 설정 기록·YAML 내보내기(계획 73)
  const config = useConfigMenu({ kind: "security-group", id: group.id, name: group.name });
  const [description, setDescription] = useState(group.spec.description ?? "");
  const [mode, setMode] = useState(savedMode);
  const [rows, setRows] = useState(() => (group.spec.rules ?? []).map(fromRule));
  // 이미 쓰고 있으면 기능을 몰라도 보인다(읽기·고치기).
  const remoteGroups =
    cluster(REMOTE_GROUP) || (group.spec.rules ?? []).some((r) => r.remote_group);
  const audit = cluster(AUDIT) || savedMode === "audit";
  // 읽은 revision. 그 사이 다른 사람이 바꿨으면 저장이 실패한다(If-Match).
  const [revision, setRevision] = useState(group.revision);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const paged = useRows("security-group-rules", rows);
  /** 오류를 달고, 규칙에 단 것이면 첫 규칙이 있는 페이지로 간다 */
  const showErrors = (found: Record<string, string>) => {
    setErrors(found);
    const at = Object.keys(found).flatMap((key) => /^rules\.(\d+)\./.exec(key)?.[1] ?? []);
    if (at.length > 0) paged.show(Math.min(...at.map(Number)));
  };
  const [failure, setFailure] = useState<{ message: string; conflict: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  // 규칙 맞은 수(계획 89-5 끝점 — 관측된 NIC에서만 센다). 시간 칸으로 잘라 화면을 다시 그려도 같은 질의다.
  const observe = cluster(FLOW_OBSERVE);
  const [hitsTo] = useState(() => Math.floor(Date.now() / 3_600_000) * 3_600_000 + 3_599_999);
  const hitsFrom = hitsTo + 1 - HITS_DAYS * 86_400_000;
  const hits = useHits(group.id, hitsFrom, hitsTo, observe);
  const counted = hits.data && hits.data.counted_nics > 0 ? hits.data : undefined;
  const savedRules = (group.spec.rules ?? []).map((r) => JSON.stringify(toRule(fromRule(r))));
  // 고친 줄(옮김·바꿈)은 저장한 규칙의 맞은 수와 맞지 않으므로 그 줄은 비운다
  const hitsOf = (i: number, row: RuleRow) =>
    counted && savedRules[i] === JSON.stringify(toRule(row))
      ? counted.rules.find((r) => r.rule === i + 1)
      : undefined;
  const simulating = observe && write && perms.anywhere("network.flows");
  const [simulation, setSimulation] = useState<FlowSimulation | "running" | null>(null);
  const [simError, setSimError] = useState<string | null>(null);

  /** 저장 전 돌려 보기(89-7 `POST /security-groups/-simulate`): 이 바뀜으로 지난 7일 흐름 중 무엇이 막히나 */
  async function simulate() {
    const found = validateRules(rows);
    showErrors(found);
    if (Object.keys(found).length > 0) {
      return;
    }
    setSimulation("running");
    setSimError(null);
    const to = Math.floor(Date.now() / 1000);
    try {
      setSimulation(
        await simulateGroups({
          groups: [{ name: group.name, spec: { rules: rows.map(toRule), mode } }],
          window: { from: to - HITS_DAYS * 86_400, to },
        }),
      );
    } catch (err) {
      setSimulation(null);
      setSimError(errorMessage(t, err));
    }
  }

  // 행을 넣거나 빼거나 옮기면 행 번호로 단 오류가 다른 행을 가리키므로 지운다.
  const changeRows = (next: RuleRow[]) => {
    setRows(next);
    setErrors({});
  };
  const setRow = (i: number, patch: Partial<RuleRow>) =>
    setRows((rs) => rs.map((r, j) => (j === i ? { ...r, ...patch } : r)));

  /** 다른 사람이 바꾼 그룹을 다시 읽는다. `group`은 watch로 늘 최신이다. */
  function reload() {
    setDescription(group.spec.description ?? "");
    setMode(group.spec.mode ?? "enforce");
    setRows((group.spec.rules ?? []).map(fromRule));
    setRevision(group.revision);
    setErrors({});
    setFailure(null);
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const found = validateRules(rows);
    if (description.length > MAX_DESCRIPTION) {
      found.description = "securityGroups.errors.description";
    }
    showErrors(found);
    if (Object.keys(found).length > 0) {
      return;
    }
    setBusy(true);
    setFailure(null);
    try {
      // 모드는 바꿀 때만 보낸다(옛 서버는 모르는 칸을 거절한다).
      const modeChanged = mode !== savedMode;
      const saved = await call(
        api.PATCH("/security-groups/{key}", {
          params: { path: { key: group.id }, header: { "If-Match": revision } },
          body: { description, rules: rows.map(toRule), ...(modeChanged && { mode }) },
        }),
      );
      setRevision(saved.revision);
      // 10초 동안 저장 전 설명·규칙·모드로 되돌린다(`If-Match`, 그 사이 바뀌었으면 실패를 알린다).
      const before = {
        description: group.spec.description ?? "",
        rules: group.spec.rules ?? [],
        mode: savedMode,
        revision: saved.revision,
      };
      undoToast(t, t("securityGroups.saved", { name: group.name }), async () => {
        try {
          const back = await call(
            api.PATCH("/security-groups/{key}", {
              params: { path: { key: group.id }, header: { "If-Match": before.revision } },
              body: {
                description: before.description,
                rules: before.rules,
                ...(modeChanged && { mode: before.mode }),
              },
            }),
          );
          setDescription(before.description);
          setMode(before.mode);
          setRows(before.rules.map(fromRule));
          setRevision(back.revision);
          setErrors({});
          toast.success(t("common.undone"));
        } catch (err) {
          toast.error(errorMessage(t, err));
        }
      });
    } catch (err) {
      setFailure({
        message: errorMessage(t, err),
        conflict: err instanceof ApiError && err.code === "revision_mismatch",
      });
    } finally {
      setBusy(false);
    }
  }

  const n = (i: number) => ({ n: i + 1 });
  // 저장하지 않은 고침(통신 확인에 얹을지 묻는다)
  const dirty =
    mode !== savedMode ||
    rows.length !== savedRules.length ||
    rows.some((r, i) => JSON.stringify(toRule(r)) !== savedRules[i]);
  return (
    <div className="flex flex-col gap-6">
      <form onSubmit={(e) => void submit(e)} className="flex flex-col gap-4" noValidate>
        <ResourceHeader
          name={group.name}
          status={
            <>
              <TerraformChip labels={group.labels} />
              {savedMode === "audit" && <AuditChip />}
            </>
          }
          menu={config.items}
          summary={[
            { label: t("securityGroups.rules"), value: (group.spec.rules ?? []).length },
            { label: t("securityGroups.vms"), value: vms.data ? groupUsers(group, vms.data) : "—" },
            {
              label: t("securityGroups.nics"),
              value: nics ? t("securityGroups.nicCounts", nics) : "—",
            },
          ]}
        >
          {config.host}
        </ResourceHeader>
        <div className="flex items-start gap-1">
          <p className="text-sm text-muted-foreground">{t("securityGroups.order")}</p>
          <InfoButton
            topic="securityGroups.rules"
            label={t("securityGroups.rules")}
            line={t("securityGroups.order")}
          />
        </div>
        <p className="text-sm text-muted-foreground">{t("securityGroups.always")}</p>
        {hits.data && <HitsLine hits={hits.data} />}
        {(group.status.unresolved_members ?? 0) > 0 && (
          <p className="text-sm text-warning-fg">
            {t("flows.sg.unresolved", { count: group.status.unresolved_members })}
          </p>
        )}
        {/* 보내는 동안이나 읽기 권한뿐이면 고치지 못하게 한다. */}
        <fieldset disabled={busy || !write} className="flex min-w-0 flex-col gap-4">
          <div className="max-w-xl">
            <Field
              id="group-description"
              label={t("securityGroups.description")}
              error={errors.description}
              help={t("help.securityGroups.description")}
            >
              {(a11y) => (
                <Input
                  id="group-description"
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          </div>
          {audit && (
            <div className="max-w-xs">
              <Field id="group-mode" label={t("flows.sg.mode")} help={t("flows.sg.modeHelp")}>
                {(a11y) => (
                  <NativeSelect
                    id="group-mode"
                    value={mode}
                    onChange={(e) => setMode(e.target.value as typeof mode)}
                    {...a11y}
                  >
                    <NativeSelectOption value="enforce">{t("flows.sg.enforce")}</NativeSelectOption>
                    <NativeSelectOption value="audit">{t("flows.sg.audit")}</NativeSelectOption>
                  </NativeSelect>
                )}
              </Field>
            </div>
          )}
          {rows.length > 0 && (
            <Table aria-label={t("securityGroups.rules")}>
              <TableHeader>
                <TableRow>
                  <TableHead>#</TableHead>
                  <TableHead>{t("securityGroups.direction")}</TableHead>
                  <TableHead>{t("securityGroups.action")}</TableHead>
                  <TableHead>{t("securityGroups.protocol")}</TableHead>
                  <TableHead>{t("securityGroups.ports")}</TableHead>
                  <TableHead>{t("securityGroups.remote")}</TableHead>
                  {counted && (
                    <>
                      <TableHead className="text-right">{t("flows.sg.hits")}</TableHead>
                      <TableHead>{t("flows.sg.lastHit")}</TableHead>
                    </>
                  )}
                  {write && (
                    <TableHead>
                      <span className="sr-only">{t("vms.actions")}</span>
                    </TableHead>
                  )}
                </TableRow>
              </TableHeader>
              <TableBody>
                {paged.rows.map((row, at) => {
                  const i = paged.start + at;
                  const portsError = errors[`rules.${i}.ports`];
                  const remoteError = errors[`rules.${i}.remote`];
                  return (
                    <TableRow key={i}>
                      <TableCell>{i + 1}</TableCell>
                      <TableCell>
                        <NativeSelect
                          aria-label={t("securityGroups.directionN", n(i))}
                          value={row.direction}
                          onChange={(e) =>
                            setRow(i, { direction: e.target.value as RuleRow["direction"] })
                          }
                        >
                          <NativeSelectOption value="in">
                            {t("securityGroups.in")}
                          </NativeSelectOption>
                          <NativeSelectOption value="out">
                            {t("securityGroups.out")}
                          </NativeSelectOption>
                        </NativeSelect>
                      </TableCell>
                      <TableCell>
                        <NativeSelect
                          aria-label={t("securityGroups.actionN", n(i))}
                          value={row.action}
                          onChange={(e) =>
                            setRow(i, { action: e.target.value as RuleRow["action"] })
                          }
                        >
                          <NativeSelectOption value="accept">
                            {t("securityGroups.accept")}
                          </NativeSelectOption>
                          <NativeSelectOption value="drop">
                            {t("securityGroups.drop")}
                          </NativeSelectOption>
                        </NativeSelect>
                      </TableCell>
                      <TableCell>
                        <NativeSelect
                          aria-label={t("securityGroups.protocolN", n(i))}
                          value={row.protocol}
                          onChange={(e) => {
                            const protocol = e.target.value as RuleRow["protocol"];
                            // 포트는 tcp·udp에서만 쓴다.
                            setRow(i, hasPorts(protocol) ? { protocol } : { protocol, ports: "" });
                          }}
                        >
                          <NativeSelectOption value="any">
                            {t("securityGroups.any")}
                          </NativeSelectOption>
                          <NativeSelectOption value="tcp">TCP</NativeSelectOption>
                          <NativeSelectOption value="udp">UDP</NativeSelectOption>
                          <NativeSelectOption value="icmp">ICMP</NativeSelectOption>
                          <NativeSelectOption value="icmpv6">ICMPv6</NativeSelectOption>
                        </NativeSelect>
                      </TableCell>
                      <TableCell>
                        <Input
                          aria-label={t("securityGroups.portsN", n(i))}
                          className="w-28"
                          placeholder={hasPorts(row.protocol) ? t("securityGroups.anyPort") : "—"}
                          disabled={!hasPorts(row.protocol)}
                          value={row.ports}
                          onChange={(e) => setRow(i, { ports: e.target.value })}
                          {...(portsError && {
                            "aria-invalid": true,
                            "aria-describedby": `rule-${i}-ports-error`,
                          })}
                        />
                        {portsError && (
                          <p id={`rule-${i}-ports-error`} className="text-xs text-destructive">
                            {t(portsError)}
                          </p>
                        )}
                      </TableCell>
                      <TableCell>
                        <div className="flex gap-1">
                          {(remoteGroups || row.remoteKind === "group") && (
                            <NativeSelect
                              aria-label={t("flows.sg.remoteKindN", n(i))}
                              value={row.remoteKind}
                              onChange={(e) =>
                                setRow(i, {
                                  remoteKind: e.target.value as RuleRow["remoteKind"],
                                })
                              }
                            >
                              <NativeSelectOption value="address">
                                {t("flows.sg.address")}
                              </NativeSelectOption>
                              <NativeSelectOption value="group">
                                {t("flows.sg.group")}
                              </NativeSelectOption>
                            </NativeSelect>
                          )}
                          {row.remoteKind === "group" ? (
                            <NativeSelect
                              aria-label={t("flows.sg.remoteGroupN", n(i))}
                              className="w-40"
                              value={row.remoteGroup}
                              onChange={(e) => setRow(i, { remoteGroup: e.target.value })}
                              {...(remoteError && {
                                "aria-invalid": true,
                                "aria-describedby": `rule-${i}-remote-error`,
                              })}
                            >
                              <NativeSelectOption value="">
                                {t("flows.sg.pickGroup")}
                              </NativeSelectOption>
                              {[...new Set([...groupNames, row.remoteGroup])]
                                .filter((g) => g !== "")
                                .sort()
                                .map((g) => (
                                  <NativeSelectOption key={g} value={g}>
                                    {g}
                                  </NativeSelectOption>
                                ))}
                            </NativeSelect>
                          ) : (
                            <Input
                              aria-label={t("securityGroups.remoteN", n(i))}
                              className="w-44"
                              placeholder={t("securityGroups.anywhere")}
                              value={row.remote}
                              onChange={(e) => setRow(i, { remote: e.target.value })}
                              {...(remoteError && {
                                "aria-invalid": true,
                                "aria-describedby": `rule-${i}-remote-error`,
                              })}
                            />
                          )}
                        </div>
                        {remoteError && (
                          <p id={`rule-${i}-remote-error`} className="text-xs text-destructive">
                            {t(remoteError)}
                          </p>
                        )}
                      </TableCell>
                      {counted && <HitsCells hit={hitsOf(i, row)} audit={savedMode === "audit"} />}
                      {write && (
                        <TableCell className="text-right whitespace-nowrap">
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t("securityGroups.moveUp", n(i))}
                            disabled={i === 0}
                            onClick={() => {
                              changeRows(moveRule(rows, i, -1));
                              paged.show(i - 1);
                            }}
                          >
                            <ArrowUp />
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t("securityGroups.moveDown", n(i))}
                            disabled={i === rows.length - 1}
                            onClick={() => {
                              changeRows(moveRule(rows, i, 1));
                              paged.show(i + 1);
                            }}
                          >
                            <ArrowDown />
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label={t("securityGroups.removeRule", n(i))}
                            onClick={() => changeRows(rows.filter((_, j) => j !== i))}
                          >
                            <X />
                          </Button>
                        </TableCell>
                      )}
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          )}
          {paged.pager}
          {write && rows.length > 0 && rows.length < MAX_RULES && (
            <div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => {
                  changeRows([...rows, emptyRule()]);
                  paged.show(rows.length);
                }}
              >
                <Plus />
                {t("securityGroups.addRule")}
              </Button>
            </div>
          )}
        </fieldset>
        {rows.length === 0 && (
          <EmptyState
            title={t("securityGroups.noRules")}
            description={t("help.securityGroups.rulesEmpty")}
            help="securityGroups.rules"
            action={
              write && (
                <Button type="button" disabled={busy} onClick={() => changeRows([emptyRule()])}>
                  <Plus />
                  {t("securityGroups.addRule")}
                </Button>
              )
            }
          />
        )}
        {failure && (
          <div role="alert" className="flex items-center gap-3 text-sm text-destructive">
            <span>{failure.message}</span>
            {failure.conflict && (
              <Button type="button" variant="outline" size="sm" onClick={reload}>
                {t("vmForm.reload")}
              </Button>
            )}
          </div>
        )}
        {simError && <p className="text-sm text-destructive">{simError}</p>}
        {simulation && simulation !== "running" && <SimulateLine result={simulation} />}
        {write && (
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={busy}>
              {t("common.save")}
            </Button>
            {simulating && rows.length > 0 && (
              <Button
                type="button"
                variant="outline"
                disabled={busy || simulation === "running"}
                onClick={() => void simulate()}
              >
                {t("flows.sg.simulate")}
              </Button>
            )}
          </div>
        )}
      </form>
      {/* 통신 확인(계획 120): 폼 밖 — Enter가 저장을 누르지 않게 */}
      {vms.data && (
        <PathCheckCard group={group} vms={vms.data} rows={rows} mode={mode} dirty={dirty} />
      )}
    </div>
  );
}

/** 맞은 수 머리 줄: 기간·센 NIC(관측된 것만)·기본 들어오기 막은 수 */
function HitsLine({ hits }: { hits: SecurityGroupHits }) {
  const { t } = useTranslation();
  const d = hits.default_in;
  return (
    <p className="text-sm text-muted-foreground">
      {hits.counted_nics === 0
        ? t("flows.sg.hitsNone", { total: hits.total_nics })
        : t("flows.sg.hitsLine", {
            days: HITS_DAYS,
            counted: hits.counted_nics,
            total: hits.total_nics,
            denied: (d.denied + d.would_deny).toLocaleString(),
          })}
      {hits.incomplete_nodes.length > 0 &&
        ` ${t("flows.badge.incomplete", { nodes: hits.incomplete_nodes.join(", ") })}`}
    </p>
  );
}

/** 규칙 줄의 맞은 수(허용·막음·막을 뻔함 합)와 마지막 맞음 */
function HitsCells({
  hit,
  audit,
}: {
  hit: SecurityGroupHits["rules"][number] | undefined;
  audit: boolean;
}) {
  const { t } = useTranslation();
  if (!hit) {
    return (
      <>
        <TableCell className="text-right text-muted-foreground">—</TableCell>
        <TableCell className="text-muted-foreground">—</TableCell>
      </>
    );
  }
  const total = hit.allowed + hit.denied + hit.would_deny;
  return (
    <>
      <TableCell
        className="text-right tabular-nums"
        title={t("flows.sg.hitsDetail", {
          allowed: hit.allowed,
          denied: hit.denied,
          would: hit.would_deny,
        })}
      >
        {total.toLocaleString()}
        {audit && hit.would_deny > 0 && (
          <span className="ml-1 text-xs text-warning-fg">
            {t("flows.sg.wouldDenyShort", { count: hit.would_deny })}
          </span>
        )}
      </TableCell>
      <TableCell>{hit.last_ms ? <Stamp time={new Date(hit.last_ms)} /> : "—"}</TableCell>
    </>
  );
}

/** 저장 전 돌려 보기 결과 띠 */
function SimulateLine({ result }: { result: FlowSimulation }) {
  const { t } = useTranslation();
  const blocked = blockedCount(result);
  const partly = result.partly_observed_nics ?? 0;
  const unsure =
    result.unobserved_nics > 0 ||
    partly > 0 ||
    result.unknown > 0 ||
    result.truncated ||
    result.incomplete_nodes.length > 0;
  return (
    <p
      role="status"
      className={`text-sm ${blocked > 0 || unsure ? "text-warning-fg" : "text-success-fg"}`}
    >
      {blocked > 0
        ? t("flows.sg.simulateBlocked", { count: blocked, days: HITS_DAYS })
        : t("flows.sg.simulateClean", { days: HITS_DAYS })}{" "}
      {result.unobserved_nics > 0 && t("flows.simulate.unknown", { count: result.unobserved_nics })}{" "}
      {partly > 0 && t("flows.simulate.partly", { count: partly })}{" "}
      {(result.truncated || result.incomplete_nodes.length > 0) && t("flows.simulate.partial")}
    </p>
  );
}
