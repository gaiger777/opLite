// VMware 연결 빠른 카드(만들기 개편 CX-8, 설계 §10 줄 4 — Q): 호스트·사용자·비밀번호 세 칸, 이름(호스트에서)·포트(443)는 "자동" 칩,
// "자세히…"는 데이터센터·VDDK를 카드 안에 펼친다. 처음 보는 인증서면 서버가 알려 준 지문(SHA-256·SHA-1)과 "믿기" 상자가 카드 안에
// 나오고, 믿고 다시 만들면 지문을 함께 보낸다(옛 대화상자와 같은 두 요청 — `sourceCreateBody`). 비밀번호는 카드 상태에만 있다.
import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Input } from "@/components/ui/input";
import { QuickCreate } from "@/composer/QuickCreate";
import { toName, uniqueName } from "@/composer/suggest";
import { ConfirmChip, FIELDS } from "@/remotes/create/common";
import { localized, offeredCertificate, refreshVmware } from "@/vmware/api";
import { checkSourceForm, sourceCreateBody, type SourceForm } from "@/vmware/SourceDialog";

export interface SourceCardForm extends SourceForm {
  /** 이름을 작성기가 지었는지(호스트에서 — 사람이 고치면 거짓) */
  nameAuto: boolean;
}

/** 서버가 내민 인증서(그 호스트:포트의 것) */
interface Offered {
  fingerprint: string;
  thumbprint?: string;
  for: string;
}

/** 호스트 첫 낱말(`vc1.example.com` → `vc1`), IP면 `vcenter` */
export function sourceNameOf(host: string, taken: readonly string[]): string {
  const h = host.trim();
  const label = /^[\d.]*$/.test(h) || h.includes(":") ? "" : h.split(".")[0]!;
  return uniqueName(toName(label) || "vcenter", taken);
}

const where = (v: SourceForm) => `${v.host.trim()}:${v.port}`;

/** 칸 오류의 차례(보이는 칸 먼저) */
const ORDER = ["host", "user", "password", "name", "port"];

export function QuickVmwareSource({
  open,
  onOpenChange,
  taken,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 있는 연결 이름 */
  taken: readonly string[];
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [more, setMore] = useState(false);
  const [offered, setOffered] = useState<Offered | null>(null);
  const [trust, setTrust] = useState(false);
  const made = useRef<string[]>([]);
  const all = () => [...taken, ...made.current];
  const current = (v: SourceForm) => (offered && offered.for === where(v) ? offered : null);
  return (
    <QuickCreate<SourceCardForm>
      title={t("vmware.source.addTitle")}
      openLabel={t("vmware.source.add")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => ({
        name: "",
        nameAuto: true,
        host: "",
        port: "443",
        user: "",
        password: "",
        datacenter: "",
        vddk: false,
        libdir: "",
      })}
      fields={(v, set) => {
        const offer = current(v);
        return (
          <div className={FIELDS}>
            <Field
              id="vmware-source-host"
              label={t("vmware.source.host")}
              help={t("vmware.source.hostHint")}
            >
              {(a11y) => (
                <Input
                  id="vmware-source-host"
                  autoComplete="off"
                  spellCheck={false}
                  value={v.host}
                  onChange={(e) =>
                    set({
                      host: e.target.value,
                      ...(v.nameAuto && {
                        name: e.target.value.trim() ? sourceNameOf(e.target.value, all()) : "",
                      }),
                    })
                  }
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="vmware-source-user"
              label={t("vmware.source.user")}
              help={t("vmware.help.user")}
            >
              {(a11y) => (
                <Input
                  id="vmware-source-user"
                  autoComplete="off"
                  value={v.user}
                  onChange={(e) => set({ user: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="vmware-source-password"
              label={t("vmware.source.password")}
              help={t("vmware.help.password")}
            >
              {(a11y) => (
                <Input
                  id="vmware-source-password"
                  type="password"
                  autoComplete="new-password"
                  value={v.password}
                  onChange={(e) => set({ password: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            {more && (
              <>
                <Field
                  id="vmware-source-datacenter"
                  label={t("vmware.source.datacenter")}
                  help={t("vmware.source.datacenterHint")}
                >
                  {(a11y) => (
                    <Input
                      id="vmware-source-datacenter"
                      value={v.datacenter}
                      onChange={(e) => set({ datacenter: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
                <div className="flex col-span-full flex-col items-start gap-1">
                  <div className="flex items-center gap-1">
                    <ConfirmChip
                      id="vmware-source-vddk"
                      checked={v.vddk}
                      onChange={(vddk) => set({ vddk })}
                      describedBy="vmware-source-vddk-hint"
                    >
                      {t("vmware.source.vddk")}
                    </ConfirmChip>
                    <InfoButton
                      topic="vmwareSources.vddk"
                      label={t("vmware.source.vddk")}
                      line={t("vmware.source.vddkHint")}
                    />
                  </div>
                  <p id="vmware-source-vddk-hint" className="text-xs text-muted-foreground">
                    {t("vmware.source.vddkHint")}
                  </p>
                </div>
                {v.vddk && (
                  <Field
                    id="vmware-source-libdir"
                    label={t("vmware.source.libdir")}
                    help={t("vmware.source.libdirHint")}
                  >
                    {(a11y) => (
                      <Input
                        id="vmware-source-libdir"
                        value={v.libdir}
                        onChange={(e) => set({ libdir: e.target.value })}
                        {...a11y}
                      />
                    )}
                  </Field>
                )}
              </>
            )}
            {offer && (
              <div className="flex col-span-full flex-col gap-2 rounded-md border bg-muted/30 p-2.5 text-sm">
                <p role="status">{t("vmware.source.untrusted", { host: v.host.trim() })}</p>
                <dl className="flex flex-col gap-1">
                  <dt className="text-xs text-muted-foreground">
                    {t("vmware.source.fingerprint")}
                  </dt>
                  <dd>
                    <code className="block font-mono text-xs break-all">{offer.fingerprint}</code>
                  </dd>
                  {offer.thumbprint && (
                    <>
                      <dt className="text-xs text-muted-foreground">
                        {t("vmware.source.thumbprint")}
                      </dt>
                      <dd>
                        <code className="block font-mono text-xs break-all">
                          {offer.thumbprint}
                        </code>
                      </dd>
                    </>
                  )}
                </dl>
                <ConfirmChip id="vmware-source-trust" checked={trust} onChange={setTrust}>
                  {t("connCreate.vmware.trust")}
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
          why: v.nameAuto && v.name ? t("connCreate.vmware.why.name") : undefined,
          field: (
            <Field id="vmware-source-name" label={t("common.name")} help={t("vmware.help.name")}>
              {(a11y) => (
                <Input
                  id="vmware-source-name"
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value, nameAuto: false })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
        {
          id: "port",
          label: t("vmware.source.port"),
          value: v.port,
          why: v.port === "443" ? t("connCreate.vmware.why.port") : undefined,
          field: (
            <Field
              id="vmware-source-port"
              label={t("vmware.source.port")}
              help={t("vmware.help.port")}
            >
              {(a11y) => (
                <Input
                  id="vmware-source-port"
                  inputMode="numeric"
                  value={v.port}
                  onChange={(e) => set({ port: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const errors = checkSourceForm(v, false, all());
        const first = ORDER.find((k) => errors[k]);
        if (first) {
          return t(errors[first]!);
        }
        return current(v) && !trust ? t("connCreate.vmware.trustFirst") : null;
      }}
      onMore={() => setMore((m) => !m)}
      onCreate={async (v) => {
        const offer = current(v);
        const fingerprint = offer && trust ? offer.fingerprint : undefined;
        try {
          await call(api.POST("/vmware-sources", { body: sourceCreateBody(v, fingerprint) }));
        } catch (err) {
          const next = offeredCertificate(err);
          if (next && !fingerprint) {
            setOffered({ ...next, for: where(v) });
            setTrust(false);
            return false;
          }
          throw localized(t, err);
        }
        made.current.push(v.name);
        setOffered(null);
        setTrust(false);
        setMore(false);
        await refreshVmware(queryClient);
        toast.success(t("vmware.source.added", { name: v.name }));
        return t("vmware.source.added", { name: v.name });
      }}
    />
  );
}
