// 작성기의 모양(만들기 개편 설계 §4·§12 — VM 빌더에서 옮김): 첫 화면 CSS(Tailwind)에 넣지 않고 작성기 조각 안에 둔다. 고르기
// 창은 몸(portal)에 붙으므로 그릇 밖에서도 맞는 이름(`cx-pop` 등)이다. 흐름의 모양(VM `vb-*`)은 이 뒤에 그려 같은 세기면
// 흐름 것이 이긴다. 움직임(빛남·창 뜸)은 줄이기를 고르지 않았을 때만 — 줄이면 테두리만 바뀐다.
export const COMPOSER_STYLE = `
.cx-panel{display:flex;flex-direction:column;gap:.5rem;min-width:0;border:1px solid var(--border);border-radius:.75rem;background:var(--card);padding:.75rem;box-shadow:0 1px 2px rgb(0 0 0/.04);transition:border-color .15s,box-shadow .15s}
.cx-panel[data-level=error]{border-color:var(--danger)}
.cx-panel[data-level=warn]{border-color:var(--warning)}
.cx-panel[data-open]{border-color:var(--brand);box-shadow:0 0 0 3px color-mix(in oklab,var(--brand) 18%,transparent)}
.cx-panel[data-flash]{border-color:var(--brand);background:color-mix(in oklab,var(--brand) 7%,var(--card))}
.cx-state{border:1px solid var(--border);border-radius:9999px;padding:0 .5rem;font-size:.6875rem;font-weight:600;line-height:1.25rem;background:var(--background);color:var(--muted-foreground)}
.cx-state[data-state=empty]{border-style:dashed;color:var(--foreground)}
.cx-state[data-state=auto]{border-color:color-mix(in oklab,var(--brand) 45%,var(--border));color:var(--brand-fg);background:var(--brand-soft)}
.cx-state[data-state=warn]{border-color:var(--warning);color:var(--warning-fg)}
.cx-state[data-state=blocked]{border-color:var(--danger);color:var(--danger-fg)}
.cx-problem{display:flex;align-items:flex-start;gap:.25rem;font-size:.75rem}
.cx-problem[data-level=error],.cx-rail button[data-level=error]{color:var(--danger-fg)}
.cx-problem[data-level=warn],.cx-rail button[data-level=warn]{color:var(--warning-fg)}
.cx-clamp{display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
.cx-hit{display:flex;align-items:center;gap:.5rem;width:100%;min-height:2.75rem;text-align:left;border:1px solid var(--border);border-radius:.625rem;background:var(--background);padding:.5rem .625rem;transition:background-color .15s,border-color .15s}
.cx-hit:hover:not(:disabled){border-color:color-mix(in oklab,var(--brand) 55%,var(--border));background:var(--brand-soft)}
.cx-hit[data-empty]{border-style:dashed}
.cx-hit[aria-expanded=true]{border-color:var(--brand);background:var(--brand-soft)}
.cx-chev{color:var(--muted-foreground);transition:transform .15s}
.cx-hit:hover .cx-chev,.cx-hit[aria-expanded=true] .cx-chev{color:var(--brand);transform:translateX(2px)}
.cx-add{display:flex;align-items:center;gap:.5rem;width:100%;min-height:2.5rem;border:1.5px dashed color-mix(in oklab,var(--brand) 45%,var(--border));border-radius:.625rem;padding:.375rem .75rem;color:var(--brand-fg);font-size:.875rem;transition:background-color .15s,border-color .15s}
.cx-add-big{min-height:3.75rem;padding:.625rem .875rem}
.cx-add:hover:not(:disabled),.cx-add[aria-expanded=true]{border-color:var(--brand);background:var(--brand-soft)}
.cx-add:disabled,.cx-hit:disabled{opacity:.6}
.cx-hit:focus-visible,.cx-add:focus-visible,.cx-opt:focus-visible,.cx-card:focus-visible{outline:2px solid var(--ring);outline-offset:2px}
.cx-pop{z-index:50;display:flex;flex-direction:column;width:min(22rem,calc(100vw - 1.5rem));max-height:min(32rem,var(--radix-popover-content-available-height));overflow-y:auto;overscroll-behavior:contain;gap:.75rem;padding:.875rem;border-radius:.75rem;background:var(--popover);color:var(--popover-foreground);font-size:.875rem;box-shadow:0 12px 32px -8px rgb(0 0 0/.22),0 0 0 1px color-mix(in oklab,var(--foreground) 10%,transparent);outline:none;transform-origin:var(--radix-popover-content-transform-origin)}
.cx-pop-wide{width:min(30rem,calc(100vw - 1.5rem))}
.cx-pop-xl{width:min(60rem,calc(100vw - 1.5rem));max-height:min(46rem,var(--radix-popover-content-available-height))}
.cx-sheet{max-height:88dvh;overflow-y:auto;padding:1rem 1rem max(1rem,env(safe-area-inset-bottom));gap:.75rem}
.cx-list{display:flex;flex-direction:column;gap:2px;max-height:16rem;overflow-y:auto;overscroll-behavior:contain;margin:0 -.25rem;padding:0 .25rem}
.cx-opt{display:flex;align-items:center;gap:.5rem;min-height:2.5rem;border-radius:.5rem;padding:.375rem .5rem;cursor:pointer;font-size:.875rem}
.cx-opt:hover,.cx-opt:focus,.cx-card:hover,.cx-card:focus{background:var(--muted)}
.cx-opt[aria-selected=true],.cx-card[aria-selected=true]{background:var(--brand-soft)}
.cx-opt[aria-disabled=true],.cx-card[aria-disabled=true]{cursor:not-allowed;opacity:.65}
.cx-opt-detail{font-size:.75rem;color:var(--muted-foreground);overflow-wrap:anywhere}
.cx-opt-detail[data-level=warn]{color:var(--warning-fg)}
.cx-opt-group{padding:.5rem .5rem .25rem;font-size:.6875rem;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--muted-foreground)}
.cx-cards{display:grid;gap:.5rem;grid-template-columns:repeat(auto-fill,minmax(9rem,1fr))}
.cx-cards-pic{grid-template-columns:repeat(auto-fill,minmax(min(16rem,100%),1fr))}
.cx-card{display:flex;flex-direction:column;gap:.25rem;border:1px solid var(--border);border-radius:.625rem;padding:.625rem;cursor:pointer}
.cx-card[aria-selected=true]{border-color:var(--brand)}
.cx-tag{display:inline-flex;align-items:center;gap:.25rem;border:1px solid var(--border);border-radius:9999px;padding:0 .5rem;background:var(--card);font-size:.75rem}
.cx-bar{position:sticky;bottom:0;padding-bottom:max(.5rem,env(safe-area-inset-bottom))}
.cx-canvas{position:relative;display:grid;gap:1rem;grid-template-columns:repeat(var(--cx-cols,2),minmax(0,1fr));align-items:start}
.cx-lines{position:absolute;inset:0;width:100%;height:100%;pointer-events:none;overflow:visible;color:color-mix(in oklab,var(--foreground) 30%,transparent)}
.cx-body{--side:20rem;position:relative;display:grid;gap:1rem;grid-template-columns:minmax(0,1fr)}
@media(min-width:1280px){.cx-page .cx-body{grid-template-columns:minmax(0,1fr) var(--side-w,var(--side));align-items:start}.cx-page .cx-body>.cx-rail{position:sticky;top:0}}
@media(max-width:639px){.cx-canvas{grid-template-columns:minmax(0,1fr)}.cx-canvas>.cx-cell{grid-column:auto!important;grid-row:auto!important}.cx-lines{display:none}}
@media(prefers-reduced-motion:no-preference){.cx-panel[data-flash]{animation:cx-flash 1.2s ease-out}
@keyframes cx-pop{from{opacity:0;transform:scale(.97) translateY(-2px)}}
.cx-pop{animation:cx-pop .12s ease-out}
@keyframes cx-flash{0%{box-shadow:0 0 0 0 color-mix(in oklab,var(--brand) 55%,transparent)}100%{box-shadow:0 0 0 10px transparent}}}
@media(prefers-reduced-motion:reduce){.cx-panel,.cx-hit,.cx-add,.cx-chev{transition:none}}
`;

/** 작성기 모양. 여러 곳에서 그려도 문서 머리에 한 번만 들어가고(React의 `href`), 몸 안에 그리는 흐름의 모양보다 앞선다. */
export function ComposerStyle() {
  return (
    <style href="composer" precedence="low">
      {COMPOSER_STYLE}
    </style>
  );
}
