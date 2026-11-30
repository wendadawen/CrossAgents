// The only two widths the layout switches at (docs/design/v5 ARCHITECTURE §2.4). They are measured
// on the app shell's own width, not the window's. CSS writes them as the literals 719/720 and
// 1179/1180 inside `@container app`; ui-metrics.test.ts keeps these constants and tokens.css equal.

/** Container narrower than this: phone layout, one screen at a time. */
export const BP_NARROW = 720;
/** Container narrower than this: the panel covers the conversation instead of sitting beside it. */
export const BP_OVERLAY_PANEL = 1180;
