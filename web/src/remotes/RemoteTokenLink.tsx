import { ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";

/** 원격 클러스터 웹의 내 API 토큰 화면(만들기 창을 연 채로) — 토큰은 그곳에서 만들어 이 칸에 붙여 넣는다 */
export function RemoteTokenLink({ url }: { url: string }) {
  const { t } = useTranslation();
  return (
    <a
      href={`${url.replace(/\/+$/, "")}/settings/tokens?create=1`}
      target="_blank"
      rel="noreferrer noopener"
      className="flex w-fit items-center gap-1 text-xs underline underline-offset-4"
    >
      {t("remotes.createToken")}
      <ExternalLink aria-hidden className="size-3.5" />
    </a>
  );
}
