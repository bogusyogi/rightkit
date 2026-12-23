package stepplugin

// The scripts of objects.go for this system; an empty one belongs to a step that is refused here.
const objectLang = langJXA

const clipSaveScript = `
ObjC.import('AppKit');
const items = $.NSPasteboard.generalPasteboard.pasteboardItems;
const kept = [];
const count = items.isNil() ? 0 : items.count;
for (let i = 0; i < count; i++) {
  const item = items.objectAtIndex(i);
  const types = item.types;
  const pairs = [];
  for (let j = 0; j < types.count; j++) {
    const type = types.objectAtIndex(j);
    const data = item.dataForType(type);
    if (data.isNil()) throw new Error('the clipboard type ' + ObjC.unwrap(type) + ' cannot be saved');
    pairs.push([ObjC.unwrap(type), ObjC.unwrap(data.base64EncodedStringWithOptions(0))]);
  }
  kept.push(pairs);
}
if (!$(JSON.stringify(kept)).writeToFileAtomicallyEncodingError(A.file, true, $.NSUTF8StringEncoding, null))
  throw new Error('the clipboard could not be saved');
'null';
`

const clipRestoreScript = `
ObjC.import('AppKit');
const text = $.NSString.stringWithContentsOfFileEncodingError(A.file, $.NSUTF8StringEncoding, null);
if (text.isNil()) throw new Error('the saved clipboard cannot be read');
const kept = JSON.parse(ObjC.unwrap(text));
const pb = $.NSPasteboard.generalPasteboard;
pb.clearContents;
const back = $.NSMutableArray.array;
for (const pairs of kept) {
  const item = $.NSPasteboardItem.alloc.init;
  for (const [type, data] of pairs) item.setDataForType($.NSData.alloc.initWithBase64EncodedStringOptions($(data), 0), $(type));
  back.addObject(item);
}
if (kept.length && !pb.writeObjects(back)) throw new Error('the clipboard was not written back');
'null';
`

const clipPutScript = `
ObjC.import('AppKit');
const pb = $.NSPasteboard.generalPasteboard;
A.items.forEach((item, index) => {
  if (index) delay(0.9);
  pb.clearContents;
  if (item.type === 'file') {
    pb.writeObjects($([$.NSURL.fileURLWithPath(item.path)]));
  } else {
    pb.setStringForType($(item.text), 'public.utf8-plain-text');
    if (item.type === 'rich') {
      const safe = item.text.replace(/&/g, '&amp;').replace(/</g, '&lt;');
      pb.setStringForType($('<b>' + safe + '</b>'), 'public.html');
    }
    if (item.type === 'secret') pb.setStringForType($(''), 'org.nspasteboard.ConcealedType');
  }
});
'null';
`

const clipReadScript = `
ObjC.import('AppKit');
const text = $.NSPasteboard.generalPasteboard.stringForType('public.utf8-plain-text');
const value = text.isNil() ? '' : ObjC.unwrap(text);
JSON.stringify({ text: value.includes('zz-qa') ? value : '' });
`

const windowScript = `
ObjC.import('AppKit');
const app = $.NSApplication.sharedApplication;
app.setActivationPolicy(0);
const main = $.NSMenu.alloc.init;
const top = $.NSMenuItem.alloc.init;
const edit = $.NSMenu.alloc.initWithTitle('Edit');
for (const [title, action, key] of [['Cut', 'cut:', 'x'], ['Copy', 'copy:', 'c'], ['Paste', 'paste:', 'v'], ['Select All', 'selectAll:', 'a']])
  edit.addItemWithTitleActionKeyEquivalent(title, action, key);
top.setSubmenu(edit);
main.addItem(top);
app.setMainMenu(main);
const screen = $.NSScreen.screens.objectAtIndex(0).frame.size.height;
const win = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer($.NSMakeRect(A.x, screen - A.y - A.height, A.width, A.height), 15, 2, false);
win.title = A.token;
win.collectionBehavior = 128;
win.releasedWhenClosed = false;
const view = $.NSTextView.alloc.initWithFrame($.NSMakeRect(0, 0, A.width, A.height));
view.richText = false;
view.autoresizingMask = 18;
win.contentView.addSubview(view);
win.makeKeyAndOrderFront(null);
win.makeFirstResponder(view);
app.activateIgnoringOtherApps(true);
const out = $.NSFileHandle.fileHandleWithStandardOutput;
const line = (value) => out.writeData($(value + '\n').dataUsingEncoding($.NSUTF8StringEncoding));
const flip = (r) => [Math.round(r.origin.x), Math.round(screen - r.origin.y - r.size.height), Math.round(r.size.width), Math.round(r.size.height)];
let shown = '';
const state = () => {
  const box = flip(win.frame);
  const now = JSON.stringify({
    title: A.token,
    text: ObjC.unwrap(view.string),
    box: box,
    center: [box[0] + Math.round(box[2] / 2), box[1] + Math.round(box[3] / 2)],
  });
  if (now !== shown) {
    shown = now;
    line(now);
  }
};
line(JSON.stringify({ pid: $.NSProcessInfo.processInfo.processIdentifier, hwnd: win.windowNumber, title: A.token }));
state();
const end = Date.now() + 15 * 60 * 1000;
let last = 0;
while (Date.now() < end) {
  const event = app.nextEventMatchingMaskUntilDateInModeDequeue(0xFFFFFFFF, $.NSDate.dateWithTimeIntervalSinceNow(0.05), $.NSDefaultRunLoopMode, true);
  if (!event.isNil()) app.sendEvent(event);
  if (Date.now() - last > 200) { state(); last = Date.now(); }
}
`

const inputScript = `
ObjC.import('AppKit');
ObjC.import('CoreGraphics');
ObjC.import('ApplicationServices');
if (!$.AXIsProcessTrusted()) throw new Error('this runner has no Accessibility permission; nothing was sent');
if (A.idle) {
  const idle = $.CGEventSourceSecondsSinceLastEventType(0, 0xFFFFFFFF);
  if (idle < 3) throw new Error('the owner is using the computer; nothing was sent');
}
const list = () => ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(17, 0))) || [];
const ours = (w) => A.pids.includes(w.kCGWindowOwnerPID) || A.windows.includes(w.kCGWindowNumber);
const assertMine = (point, ownToo) => {
  const hit = list().find((w) => {
    const r = w.kCGWindowBounds;
    return w.kCGWindowAlpha > 0 && point[0] >= r.X && point[0] < r.X + r.Width && point[1] >= r.Y && point[1] < r.Y + r.Height;
  });
  if (hit && ours(hit)) return;
  const owner = hit ? String(hit.kCGWindowOwnerName) : '';
  if (ownToo && owner.startsWith(A.app)) return;
  throw new Error('the window at ' + point + ' belongs to "' + owner + '", not to this journey; nothing was sent');
};
const post = (e) => { $.CGEventPost(0, e); delay(0.03); };
const mouse = (type, point, button, clicks) => {
  const e = $.CGEventCreateMouseEvent($(), type, $.CGPointMake(point[0], point[1]), button);
  if (clicks) $.CGEventSetIntegerValueField(e, 1, clicks);
  post(e);
};
if (A.action === 'key') {
  const front = $.NSWorkspace.sharedWorkspace.frontmostApplication;
  const pid = front.processIdentifier;
  const top = list().find((w) => w.kCGWindowOwnerPID === pid && w.kCGWindowLayer === 0);
  if (!A.pids.includes(pid) && !(top && A.windows.includes(top.kCGWindowNumber)))
    throw new Error('the front window is not one this journey opened; no key was sent');
  const codes = { a: 0, s: 1, d: 2, f: 3, h: 4, g: 5, z: 6, x: 7, c: 8, v: 9, b: 11, q: 12, w: 13, e: 14, r: 15, y: 16, t: 17, o: 31, u: 32, i: 34, p: 35, l: 37, j: 38, k: 40, n: 45, m: 46, enter: 36, escape: 53 };
  const mods = { cmd: 0x100000, shift: 0x20000, ctrl: 0x40000, alt: 0x80000, fn: 0x800000 };
  let flags = 0;
  let code = null;
  for (const part of A.keys.toLowerCase().split('+')) {
    if (part in mods) flags |= mods[part];
    else if (part in codes) code = codes[part];
    else throw new Error('unknown key ' + part);
  }
  if (code === null) throw new Error('` + "`" + `keys` + "`" + ` names no key');
  try {
    for (const down of [true, false]) {
      const e = $.CGEventCreateKeyboardEvent($(), code, down);
      $.CGEventSetFlags(e, flags);
      post(e);
    }
  } finally {
    if (flags & 0x800000) {
      delay(0.1);
      const up = $.CGEventCreateKeyboardEvent($(), 63, false);
      $.CGEventSetFlags(up, 0);
      post(up);
    }
  }
} else {
  const was = $.CGEventGetLocation($.CGEventCreate($()));
  try {
    assertMine(A.from, true);
    mouse(5, A.from, 0);
    mouse(1, A.from, 0, 1);
    mouse(2, A.from, 0, 1);
    delay(0.2);
  } finally {
    mouse(5, [was.x, was.y], 0);
  }
}
'null';
`

const finderNumbersScript = `
ObjC.import('CoreGraphics');
const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(17, 0))) || [];
JSON.stringify(all.filter((w) => w.kCGWindowOwnerName === 'Finder' && w.kCGWindowLayer === 0).map((w) => w.kCGWindowNumber));
`

const finderOpenScript = `
set theFolder to (POSIX file qa_path) as alias
tell application "Finder"
  set w to make new Finder window to theFolder
  set wid to id of w
  activate
end tell
return wid
`

const finderNewScript = `
ObjC.import('CoreGraphics');
delay(1);
const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(17, 0))) || [];
const found = all.filter((w) => w.kCGWindowOwnerName === 'Finder' && w.kCGWindowLayer === 0 && !A.before.includes(w.kCGWindowNumber));
if (found.length !== 1) throw new Error('expected one new Finder window, found ' + found.length);
String(found[0].kCGWindowNumber);
`

const finderCloseScript = `
set wid to qa_id as integer
tell application "Finder"
  if exists Finder window id wid then
    set shown to POSIX path of ((target of Finder window id wid) as alias)
    if shown contains (qa_root & "/") then close Finder window id wid
  end if
end tell
return ""
`

const finderNavigateScript = `
const finder = Application('Finder');
const w = finder.finderWindows.byId(A.id);
if (!w.exists()) throw new Error('the Finder window of this journey is gone');
w.target = Path(A.path);
w.index = 1;
finder.activate();
'null';
`

const finderReadScript = `
const finder = Application('Finder');
const w = finder.finderWindows.byId(A.id);
if (!w.exists()) throw new Error('the Finder window of this journey is gone');
w.index = 1;
finder.activate();
delay(0.3);
const path = decodeURIComponent(w.target().url()).replace(/^file:\/\//, '').replace(/\/$/, '');
const names = w.target().items().map((i) => i.name());
const system = Application('System Events');
const read = (f) => { try { return f(); } catch (e) { return null; } };
const boxOf = (e) => {
  const at = read(() => e.position());
  const size = read(() => e.size());
  return at && size ? [at[0], at[1], size[0], size[1]] : null;
};
const items = [];
for (const e of system.processes.byName('Finder').windows[0].entireContents()) {
  const value = read(() => e.value());
  if (typeof value === 'string' && names.includes(value) && !items.some((i) => i.name === value)) items.push({ name: value, box: boxOf(e) });
}
JSON.stringify({ path: path, names: names, items: items });
`

const browserPage = ""

const browserFindScript = ""

const browserStopScript = ""

const browserReadScript = ""

const dialogScript = ""
