import { useQuery } from "@tanstack/react-query";
import { Check, Plus } from "lucide-react";
import { useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { focusBack } from "@/components/focusBack";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatStamp } from "@/lib/format";
import { useSdn } from "@/sdn/sdn";

// 노드 추가(조인 토큰 → 새 노드에서 명령 → 합류 기다리기). 예전 클러스터 화면의 "조인 토큰 발급"이 노드 목록의 주 단추가
// 되었다(계획 85-4).

type JoinToken = components["schemas"]["CreatedJoinToken"];

/** 조인 토큰의 유효 시간(초). 서버의 기본은 1시간, 최대는 7일이다. */
const TTLS = [3600, 86400, 604800] as const;

/** `host[:port]`(IPv6은 `[주소]:포트`나 `주소`) → 호스트와 `host:port`. 틀렸으면 null. `orbivisorctl`의 `endpoint`와 같다. */
export function endpoint(text: string, port: number): { host: string; full: string } | null {
  const v6 = /^\[([0-9a-fA-F:.]+)\](?::(\d+))?$/.exec(text);
  const bare = (text.match(/:/g)?.length ?? 0) > 1;
  const v4 = bare ? null : /^([A-Za-z0-9.-]+)(?::(\d+))?$/.exec(text);
  const host = v6?.[1] ?? v4?.[1] ?? (bare && /^[0-9a-fA-F:.]+$/.test(text) ? text : "");
  const at = Number(v6?.[2] ?? v4?.[2] ?? port);
  if (host === "" || at < 1 || at > 65535) {
    return null;
  }
  return { host, full: host.includes(":") ? `[${host}]:${at}` : `${host}:${at}` };
}

/** 새 노드에서 실행할 명령. URL에 `?`와 `&`가 있어 작은따옴표로 감싸고, 안의 `'`는 `'\''`로 바꾼다. */
export function joinCommand(url: string): string {
  return `orbivisorctl cluster join '${url.replaceAll("'", "'\\''")}'`;
}

/**
 * 노드 목록 머리의 "노드 추가" 단추와 그 대화상자(발급 → 명령). 조인 토큰을 쓸 수 없으면 단추가 없다. 대화상자를 닫으면
 * 단추로 포커스가 돌아간다.
 */
export function useAddNode() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [issuing, setIssuing] = useState(false);
  const [issued, setIssued] = useState<JoinToken | null>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const button = perms.can("write", "join-token") ? (
    <Button ref={opener} onClick={() => setIssuing(true)}>
      <Plus />
      {t("nodes.add")}
    </Button>
  ) : null;
  const dialogs = (
    <>
      {issuing && (
        <IssueDialog
          returnFocus={opener}
          onClose={() => setIssuing(false)}
          onIssued={(token) => setIssued(token)}
        />
      )}
      {issued && (
        <JoinTokenDialog token={issued} returnFocus={opener} onClose={() => setIssued(null)} />
      )}
    </>
  );
  return { button, dialogs };
}

function IssueDialog({
  returnFocus,
  onClose,
  onIssued,
}: {
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onIssued(token: JoinToken): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [ttl, setTtl] = useState<number>(TTLS[0]);
  const [node, setNode] = useState({ name: "", address: "", links: "", witness: false, code: "" });
  const [bad, setBad] = useState<Partial<Record<"name" | "address" | "links" | "code", string>>>(
    {},
  );
  // CA 키를 잠근 클러스터(계획 171)에서는 관리자가 새 노드의 인증서에 미리 서명한다.
  const lock = useQuery({
    queryKey: ["cluster-ca", "lock"],
    queryFn: () => call(api.GET("/cluster/ca/lock")),
  });
  const locked = lock.data?.locked;

  async function submit() {
    if (!lock.data || !locked) {
      onIssued(await call(api.POST("/cluster/join-tokens", { body: { ttl_secs: ttl } })));
      return;
    }
    const name = node.name.trim();
    const address = endpoint(node.address.trim(), 8006);
    const typed = node.links.split(/[\s,]+/).filter((l) => l !== "");
    const links = (typed.length > 0 ? typed : address ? [address.host] : []).map((l) =>
      endpoint(l, 8007),
    );
    const errors: typeof bad = {
      ...(name === "" && { name: t("cluster.signed.errors.name") }),
      ...(!address && { address: t("cluster.signed.errors.address") }),
      ...(links.includes(null) && { links: t("cluster.signed.errors.address") }),
      ...(node.code.trim() === "" && { code: t("cluster.signed.errors.code") }),
    };
    setBad(errors);
    if (!address || Object.keys(errors).length > 0) {
      return false;
    }
    // 서버가 준 주소도 명령에 넣기 앞서 본다.
    const server = endpoint(lock.data.address, 8006);
    if (!server) {
      throw new Error(t("cluster.signed.errors.server"));
    }
    const ends = links.filter((l) => l !== null);
    const { CaCodeError, fingerprint, signNodeToken } = await import("@/lib/clusterCa");
    const { node: id } = await call(
      api.GET("/cluster/join-tokens/node-id", { params: { query: { name } } }),
    );
    const hosts = [address.host, ...ends.map((l) => l.host)];
    let made: Awaited<ReturnType<typeof signNodeToken>>;
    try {
      made = await signNodeToken({ ...lock.data, locked }, node.code, { id, name, hosts });
    } catch (err) {
      if (!(err instanceof CaCodeError)) throw err;
      setBad({ code: t(`cluster.signed.errors.${err.kind}`) });
      return false;
    }
    const { expires_at } = await call(
      api.POST("/cluster/join-tokens/signed", {
        body: {
          token: made.token,
          check_hash: made.checkHash,
          ttl_secs: ttl,
          join: {
            bundle: made.bundle,
            node: id,
            name,
            address: address.full,
            cluster_addresses: ends.map((l) => l.full),
            witness: node.witness,
          },
        },
      }),
    );
    const ca = await fingerprint(lock.data.ca_pem);
    const url = `opl-join://${server.full}?token=${made.secret}&ca=${ca}&v=2`;
    onIssued({ url, expires_at });
  }

  const text = (key: "name" | "address" | "links" | "code", extra = {}) => (
    <Field
      id={`join-${key}`}
      label={t(`cluster.signed.${key}`)}
      help={t(`cluster.signed.${key}Help`)}
      error={bad[key]}
    >
      <Input
        id={`join-${key}`}
        autoComplete="off"
        spellCheck={false}
        value={node[key]}
        onChange={(e) => setNode((n) => ({ ...n, [key]: e.target.value }))}
        {...extra}
      />
    </Field>
  );

  return (
    <FormDialog
      title={t("cluster.issueTitle")}
      description={t("cluster.issueDescription")}
      submitLabel={t("cluster.issue")}
      submitDisabled={lock.isPending}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <JoinSteps current="issue" />
      <Field id="join-ttl" label={t("cluster.ttl")} help={t("help.cluster.ttl")}>
        <NativeSelect
          id="join-ttl"
          className="w-full"
          value={ttl}
          onChange={(e) => setTtl(Number(e.target.value))}
        >
          {TTLS.map((secs) => (
            <NativeSelectOption key={secs} value={secs}>
              {t(`cluster.ttlOption.${secs}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </Field>
      {locked && (
        <>
          {text("name")}
          {text("address", { placeholder: "10.0.0.7" })}
          {text("links", { placeholder: "10.0.0.7, 10.1.0.7" })}
          <Label className="flex items-center gap-2 font-normal">
            <Checkbox
              checked={node.witness}
              onCheckedChange={(on) => setNode((n) => ({ ...n, witness: on === true }))}
            />
            {t("cluster.signed.witness")}
          </Label>
          {text("code", { type: "password" })}
          <p className="text-xs text-muted-foreground">
            {t("cluster.signed.cli")}{" "}
            <code className="font-mono break-all">
              orbivisorctl cluster join-token --name … --address …
            </code>
          </p>
        </>
      )}
    </FormDialog>
  );
}

/** 합류 마법사의 단계(설계 §5.6): 토큰 만들기 → 새 노드에서 명령 실행 → 노드가 나타나기 기다리기 */
const JOIN_STEPS = ["issue", "run", "wait"] as const;
type JoinStep = (typeof JOIN_STEPS)[number] | "done";

function JoinSteps({ current }: { current: JoinStep }) {
  const { t } = useTranslation();
  const at = current === "done" ? JOIN_STEPS.length : JOIN_STEPS.indexOf(current);
  return (
    <ol aria-label={t("cluster.join.steps")} className="flex flex-wrap gap-x-4 gap-y-1 text-sm">
      {JOIN_STEPS.map((step, i) => (
        <li
          key={step}
          aria-current={i === at ? "step" : undefined}
          className={i === at ? "font-medium" : "flex items-center gap-1 text-muted-foreground"}
        >
          {i < at && <Check aria-hidden className="size-3.5 text-success" />}
          {`${i + 1}. ${t(`cluster.join.step.${step}`)}`}
        </li>
      ))}
    </ol>
  );
}

/**
 * 발급한 조인 URL과 합류 기다리기. 서버는 URL을 다시 보여 주지 않으므로 "완료"로만 닫는다. 열 때의 노드 목록에 없던
 * 노드가 watch로 나타나면 클러스터에 노드가 들어왔다고 알린다(어느 토큰인지는 모른다).
 */
function JoinTokenDialog({
  token,
  returnFocus,
  onClose,
}: {
  token: JoinToken;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const command = joinCommand(token.url);
  const nodes = useList("node");
  // SDN 자동 관리면 새 노드에 chassis가 저절로 깔린다고 한 줄(계획 92-4)
  const perms = usePermissions();
  const sdn = useSdn(false, perms.reads("sdn"));
  // 열 때 이미 있던 노드. 목록을 아직 읽지 못했으면 읽은 때의 목록이다.
  const [known, setKnown] = useState<Set<string> | null>(null);
  const [copied, setCopied] = useState(false);
  if (known === null && nodes.data) {
    setKnown(new Set(nodes.data.map((n) => n.id)));
  }
  // 서버는 노드가 어느 토큰으로 합류했는지 알려 주지 않는다. 다른 토큰으로 들어온 노드일 수 있으므로 새로 나타난
  // 노드를 모두 이름으로 알리고 이 토큰의 노드라고 하지 않는다.
  const joined = known ? (nodes.data ?? []).filter((n) => !known.has(n.id)) : [];
  const step: JoinStep = joined.length > 0 ? "done" : copied ? "wait" : "run";
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        showCloseButton={false}
        onEscapeKeyDown={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
      >
        <DialogHeader>
          <DialogTitle>{t("cluster.issuedTitle")}</DialogTitle>
          <DialogDescription>
            {t("cluster.issuedDescription", {
              time: formatStamp(new Date(token.expires_at * 1000)),
            })}
          </DialogDescription>
        </DialogHeader>
        <JoinSteps current={step} />
        <div className="flex items-center gap-2" onClickCapture={() => setCopied(true)}>
          <Input
            readOnly
            aria-label={t("cluster.command")}
            className="font-mono text-xs"
            value={command}
            onFocus={(e) => e.target.select()}
          />
          <CopyButton text={command} label={t("cluster.copyCommand")} />
        </div>
        <p className="text-xs text-muted-foreground">{t("cluster.commandNote")}</p>
        {sdn.data?.auto && (
          <p className="text-xs text-muted-foreground">{t("cluster.joinSdnAuto")}</p>
        )}
        {/* 합류를 화면 읽기 프로그램에 알린다(머리줄 LiveBadge의 status와 겹치지 않게 role 없이). */}
        <p aria-live="polite" className="text-sm">
          {joined.length > 0 ? (
            <span className="flex items-center gap-1 font-medium text-success-fg">
              <Check aria-hidden className="size-4" />
              {t("cluster.join.joined", {
                names: joined.map((n) => n.name).join(", "),
                count: joined.length,
              })}
            </span>
          ) : (
            <span className="text-muted-foreground">{t("cluster.join.waiting")}</span>
          )}
        </p>
        <DialogFooter>
          <Button onClick={onClose}>{t("common.done")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
