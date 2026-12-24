// Build-time switches a host may define (Vite `define`); every read is typeof-guarded, so a host that does not
// define one gets the release behaviour (no QA dialog answers).
declare const __RIGHTKIT_QA__: boolean | undefined;
