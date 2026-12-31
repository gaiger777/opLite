// S3 클라이언트에 적을 값과 붙여 넣을 설정(계획 195). 비밀 키는 `created`를 준 창(생성 직후)에만 들어간다.
import { useState } from "react";
import { useTranslation } from "react-i18next";

import {
  CA_FILE,
  type CreatedKey,
  type KeyAccess,
  snippet,
  type Tool,
  TOOLS,
  useConnection,
} from "@/buckets/buckets";
import { CopyButton } from "@/components/CopyButton";
import { ListPending } from "@/components/ListPending";
import { Section } from "@/components/Section";
import { Button } from "@/components/ui/button";
import { saveText } from "@/declarative/api";

export function ConnectionGuide({
  bucket,
  created,
  access,
}: {
  bucket: string;
  created?: CreatedKey;
  /** `created`의 권한 */
  access?: KeyAccess;
}) {
  const { t } = useTranslation();
  const connection = useConnection(bucket);
  const [tool, setTool] = useState<Tool>("aws");
  const data = connection.data;
  const text = data && snippet(tool, bucket, data, created, access);
  return (
    <Section
      title={t("buckets.connect")}
      description={created ? undefined : t("buckets.connectHint")}
      level={created ? 3 : 2}
      card={!created}
      actions={
        data?.ca_pem && (
          <Button
            variant="outline"
            size="sm"
            onClick={() => saveText(CA_FILE, data.ca_pem!, "application/x-pem-file")}
          >
            {t("buckets.downloadCa")}
          </Button>
        )
      }
    >
      {!data ? (
        <ListPending error={connection.error} />
      ) : (
        <div className="flex min-w-0 flex-col gap-3">
          {!created && (
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
              <dt className="text-muted-foreground">{t("buckets.endpoint")}</dt>
              <dd className="break-all">{data.endpoint}</dd>
              <dt className="text-muted-foreground">{t("buckets.region")}</dt>
              <dd>{data.region}</dd>
              <dt className="text-muted-foreground">{t("buckets.bucket")}</dt>
              <dd>{bucket}</dd>
            </dl>
          )}
          {data.ca_pem && (
            <p className="text-sm text-muted-foreground">
              {t("buckets.caHint", { file: CA_FILE })}
            </p>
          )}
          <div className="flex items-center justify-between gap-2">
            <div role="group" aria-label={t("buckets.tool")} className="flex gap-1">
              {TOOLS.map((x) => (
                <Button
                  key={x}
                  type="button"
                  size="sm"
                  variant={x === tool ? "secondary" : "ghost"}
                  aria-pressed={x === tool}
                  onClick={() => setTool(x)}
                >
                  {t(`buckets.tools.${x}`)}
                </Button>
              ))}
            </div>
            <CopyButton text={text!} label={t("buckets.copySettings")} />
          </div>
          <pre
            tabIndex={0}
            aria-label={t("buckets.settingsOf", { tool: t(`buckets.tools.${tool}`) })}
            className="overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs"
          >
            {text}
          </pre>
        </div>
      )}
    </Section>
  );
}
