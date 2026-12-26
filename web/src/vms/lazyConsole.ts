import { type ComponentProps, createElement, lazy } from "react";

// noVNC와 xterm.js는 콘솔을 열 때만 내려받는다.
const Screen = lazy(() => import("@/vms/VmConsole"));
const Terminal = lazy(() => import("@/vms/ContainerConsole"));

/** VM의 화면, 컨테이너면 글자 터미널 */
export function VmConsole(props: ComponentProps<typeof Screen>) {
  return createElement(props.vm.spec.container ? Terminal : Screen, props);
}
