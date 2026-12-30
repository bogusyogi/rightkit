// Prints "ready", then one line for each program of the app's folder that comes to the front or shows a window on a display.
ObjC.import('AppKit');
ObjC.import('CoreGraphics');
function run(argv) {
    const folder = argv[0] + '/';
    const out = $.NSFileHandle.fileHandleWithStandardOutput;
    const say = (line) => out.writeData($(line + '\n').dataUsingEncoding($.NSUTF8StringEncoding));
    const paths = {};
    const pathOf = (pid) => {
        if (!(pid in paths)) {
            const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
            const url = app && !app.isNil() ? app.executableURL : null;
            const path = url && !url.isNil() ? ObjC.unwrap(url.URLByResolvingSymlinksInPath.path) : '';
            if (!path) return '';
            paths[pid] = path;
        }
        return paths[pid];
    };
    const displays = () => ObjC.unwrap($.NSScreen.screens).map((screen) => {
        const box = $.CGDisplayBounds(ObjC.unwrap(screen.deviceDescription.objectForKey('NSScreenNumber')));
        return {x: box.origin.x, y: box.origin.y, w: box.size.width, h: box.size.height};
    });
    const seen = {};
    const tell = (pid, what) => {
        if (seen[pid + what]) return;
        seen[pid + what] = true;
        say(pid + ' ' + what);
    };
    for (let first = true; ; first = false) {
        const front = $.NSWorkspace.sharedWorkspace.frontmostApplication;
        if (front && !front.isNil()) {
            const pid = Number(front.processIdentifier);
            if (pathOf(pid).startsWith(folder)) tell(pid, 'in front');
        }
        const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1 | 16, 0)));
        if (!list) throw new Error('the window list cannot be read');
        const screens = displays();
        for (const w of list) {
            const b = w.kCGWindowBounds;
            if (!(w.kCGWindowAlpha > 0) || b.Width <= 1 || b.Height <= 1) continue;
            if (!screens.some((d) => b.X < d.x + d.w && b.X + b.Width > d.x && b.Y < d.y + d.h && b.Y + b.Height > d.y)) continue;
            if (pathOf(w.kCGWindowOwnerPID).startsWith(folder))
                tell(w.kCGWindowOwnerPID, 'a window of ' + b.Width + 'x' + b.Height + ' at layer ' + w.kCGWindowLayer);
        }
        if (first) say('ready');
        $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.1));
    }
}
