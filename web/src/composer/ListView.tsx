// 목록으로 보기(만들기 개편 설계 §4.1): 모든 패널의 고르기 창을 펼친 평평한 폼 — 화면 읽기 프로그램·키보드 고수·인쇄용. 고른
// 보기는 사용자 설정(브라우저)에 남는다.
import { LayoutList, Workflow } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { usePrincipal } from "@/auth/AuthProvider";
import { Button } from "@/components/ui/button";
import { readUserPref, writeUserPref } from "@/lib/prefs";

const PREF = "composer.view";

/** 목록으로 보는지와 바꾸기 */
export function useListView(): [boolean, () => void] {
  const { user } = usePrincipal();
  const [list, setList] = useState(() => readUserPref(user, PREF) === "list");
  const toggle = () => {
    writeUserPref(user, PREF, list ? "panels" : "list");
    setList(!list);
  };
  return [list, toggle];
}

/** 머리의 보기 바꾸기 단추 */
export function ListViewToggle({ list, onToggle }: { list: boolean; onToggle(): void }) {
  const { t } = useTranslation();
  return (
    <Button type="button" variant="outline" size="sm" aria-pressed={list} onClick={onToggle}>
      {list ? <Workflow aria-hidden /> : <LayoutList aria-hidden />}
      {t("composer.head.listView")}
    </Button>
  );
}
