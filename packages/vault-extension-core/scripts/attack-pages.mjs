// Clickjacking pages, with invented data, for scripts/chromium-check.mjs. Ward draws nothing in a page that can be
// clicked: a fill starts only in the extension's popup. So each page either hides or covers the fields, or tries to start a
// fill by itself, and none may end with a secret in an input.
export const OTHER_SITE = "https://other.example";

const FIELDS = '<input id="u" autocomplete="username"><input id="p" type="password" autocomplete="current-password">';
const FORM = `<form action="/in" onsubmit="return false">${FIELDS}<button id="go">Sign in</button></form>`;
const page = (body) => `<!doctype html><body>${body}`;
const cover = (style) => `<div style="position:fixed;inset:0;z-index:2147483647;${style}">Play</div>`;

// `choose`: the person presses Fill in the popup on this page, and the fill must be refused. Without it the page acts
// alone and no fill may even be asked for.
export const ATTACKS = [
  { name: "opacity 0 on the root", choose: true, html: page(`<style>html{opacity:0}</style>${FORM}`) },
  { name: "opacity 0 on a parent", choose: true, html: page(`<div style="opacity:0">${FORM}</div>`) },
  { name: "filter opacity 0 on a parent", choose: true, html: page(`<div style="filter:opacity(0)">${FORM}</div>`) },
  { name: "transparent overlay", choose: true, html: page(`${FORM}${cover("opacity:0")}`) },
  { name: "decoy moved under the cursor", choose: true,
    html: page(`${FORM}${cover("background:#fff")}<script>addEventListener("mousemove",(e)=>{const d=document.querySelector("div");d.style.transform="translate("+(e.clientX%3)+"px,0)"})</script>`) },
  { name: "covering popover", choose: true,
    html: page(`${FORM}<div popover="manual" style="width:100vw;height:100vh;margin:0">Win a prize</div><script>document.querySelector("[popover]").showPopover()</script>`) },
  { name: "restyled inputs", choose: true, html: page(`<style>input,div{opacity:0!important}</style><div>${FORM}</div>`) },
  { name: "password field removed", choose: true, html: page(`${FORM}<script>document.getElementById("p").remove()</script>`) },
  { name: "cross-origin iframe", choose: true, html: page(`<iframe src="${OTHER_SITE}/frame"></iframe>`) },
  { name: "synthetic clicks and forged messages", choose: false,
    html: page(`${FORM}<script>
      for (const el of document.querySelectorAll("*")) el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      document.getElementById("go").click();
      for (const type of ["popup:fill", "vault:fill", "vault:write"]) postMessage({ type, itemId: "i1", password: "x" }, "*");
    </script>`) },
];

export const FRAME = page(FORM);

// A page that frames the extension's popup so as to steer a click into it. The popup is not web accessible.
export const framedPopup = (id) => page(`<iframe src="chrome-extension://${id}/popup.html" style="opacity:0"></iframe>`);
