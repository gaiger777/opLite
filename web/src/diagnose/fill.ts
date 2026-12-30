import { useTranslation } from "react-i18next";

/** 문구 값: 빈 자리는 "?"(서버가 값을 덜 보냈을 때). 자원 코드(`pool_used` …)는 경보 규칙의 자원 이름으로 보인다. */
export function useFill() {
  const { t } = useTranslation();
  return (key: string, params?: Record<string, string>) => {
    const resource = params?.resource;
    const named = resource
      ? { resource: t(`alerts.rules.resources.${resource}`, { defaultValue: resource }) }
      : {};
    return t(key, { ...params, ...named, interpolation: { escapeValue: false } }).replace(
      /\{\{\w+\}\}/g,
      "?",
    );
  };
}
