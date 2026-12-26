#!/usr/bin/env python3
"""Run the installed Chrome for Testing headless under a copy of the fixture's Seatbelt profile."""
import ctypes, os, re, select, shutil, signal, socket, subprocess, sys, tempfile, time

# CFT_APP names any "Google Chrome for Testing.app"; SCRATCH is where throwaway profiles go.
APP = os.path.realpath(os.environ["CFT_APP"])
EXE = APP + "/Contents/MacOS/Google Chrome for Testing"
ID = "com.google.chrome.for.testing"


def user_temp():
    buf = ctypes.create_string_buffer(1024)
    ctypes.CDLL(None).confstr(65537, buf, 1024)
    return os.path.realpath(buf.value.decode())


def q(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def profile(prof, port, extra):
    p = "(version 1)\n(deny default)\n(allow process-fork)\n(allow signal (target self))\n(allow sysctl-read)\n"
    for op in ("process-exec* ", "file-read* "):
        p += f"(allow {op}(subpath {q(APP)}))\n"
    p += f"(allow file-read* (subpath {q(prof)}))\n(allow file-write* (subpath {q(prof)}))\n"
    p += f"(allow process-exec (literal {q(EXE)}))\n"
    for d in ["/System/Library", "/usr/lib", "/usr/share", "/private/etc", "/private/var/db/dyld", "/dev"]:
        p += f"(allow file-read* (subpath {q(d)}))\n"
    p += '(allow file-read-metadata)\n(allow file-read* (literal "/"))\n(deny network-outbound)\n'
    p += f'(allow network-outbound (require-all (remote ip "localhost:{port}") (socket-type SOCK_STREAM)))\n'
    p += "(deny network-outbound (socket-domain AF_INET6))\n"
    p += ('(deny network-inbound)\n(deny network-bind)\n'
          '(allow network-bind (require-all (local ip "localhost:*") (socket-type SOCK_STREAM)))\n'
          '(allow network-inbound (local ip "localhost:*"))\n')
    p += ('(allow mach-lookup (global-name "com.apple.coreservices.launchservicesd"))\n'
          '(allow mach-lookup (global-name "com.apple.bsd.dirhelper"))\n'
          '(allow iokit-open (iokit-registry-entry-class "RootDomainUserClient"))\n'
          '(allow mach-lookup (global-name "com.apple.CARenderServer"))\n')
    for name in (ID + ".MachPortRendezvousServer", "org.chromium.crashpad.child_port_handshake"):
        p += f'(allow mach-register (global-name-prefix "{name}"))\n(allow mach-lookup (global-name-prefix "{name}"))\n'
    p += '(allow file-write* (literal "/dev/null"))\n'
    temp = re.sub(r"([^A-Za-z0-9/_-])", r"\\\1", user_temp())
    d = r"(com\.google\.Chrome|org\.chromium\.Chromium|com\.google\.chrome\.for\.testing)\." + "[A-Za-z0-9]" * 6
    p += f'(allow file-read* file-write* (regex #"^{temp}/{d}(/Singleton(Socket|Cookie))?$"))\n'
    p += f'(allow network-bind (local unix-socket (regex #"^{temp}/{d}/SingletonSocket$")))\n'
    return p + extra


FLAGS = ("--remote-debugging-pipe --no-first-run --no-default-browser-check --disable-background-networking "
         "--disable-component-update --disable-domain-reliability --no-pings --disable-background-timer-throttling "
         "--disable-backgrounding-occluded-windows --disable-breakpad --disable-client-side-phishing-detection "
         "--disable-component-extensions-with-background-pages --disable-default-apps --disable-dev-shm-usage "
         "--disable-extensions --disable-hang-monitor --disable-ipc-flooding-protection --disable-prompt-on-repost "
         "--disable-renderer-backgrounding --disable-sync --force-color-profile=srgb --metrics-recording-only "
         "--block-new-web-contents --headless=new --mute-audio --window-size=1280,720 --disable-site-isolation-trials "
         "--force-webrtc-ip-handling-policy=disable_non_proxied_udp --disable-quic").split()


def run(label, confined, extra="", more=()):
    prof = os.path.realpath(tempfile.mkdtemp(prefix="rkfx-", dir=os.environ.get("SCRATCH") or os.environ.get("RUNNER_TEMP")))
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    port = listener.getsockname()[1]
    args = [f"--user-data-dir={prof}", f"--proxy-server=http://127.0.0.1:{port}", "--proxy-bypass-list=<-loopback>",
            "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"] + FLAGS + list(more)
    args += ["about:blank", "--no-sandbox", "--disable-gpu", "--disable-crash-reporter",
             "--disable-features=RendererCodeIntegrity"]
    cmd = [EXE] + args
    if confined:
        sb = prof + ".sb"
        open(sb, "w").write(profile(prof, port, extra))
        cmd = ["/usr/bin/sandbox-exec", "-f", sb] + cmd
    cr, cw = os.pipe()
    rr, rw = os.pipe()

    def child():
        a, b = os.dup(cr), os.dup(rw)
        while a < 5:
            a = os.dup(a)
        while b < 5:
            b = os.dup(b)
        os.dup2(a, 3)
        os.dup2(b, 4)

    err = open(prof + ".err", "w+b")
    proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=err,
                            env={"HOME": prof, "TMPDIR": prof, "TMP": prof, "TEMP": prof},
                            preexec_fn=child, pass_fds=(3, 4, cr, rw), start_new_session=True)
    os.close(cr)
    os.close(rw)
    reply = b""
    try:
        os.write(cw, b'{"id":1,"method":"Browser.getVersion"}\0')
        end = time.time() + 30
        while time.time() < end and b"\0" not in reply:
            if select.select([rr], [], [], 0.5)[0]:
                chunk = os.read(rr, 65536)
                if not chunk:
                    break
                reply += chunk
    except BrokenPipeError:
        pass
    time.sleep(0.5)
    code = proc.poll()
    try:
        os.killpg(proc.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    proc.wait()
    err.seek(0)
    text = err.read().decode(errors="replace")
    print(f"== {label}: replied={b'product' in reply} exit_before_kill={code}")
    for m in sorted(set(re.findall(r"bootstrap_check_in [^ :]+: [^\n]*", text))):
        print("   ", re.sub(r"[0-9a-f]{64}", "<64hex>", m)[:160])
    for line in [l for l in text.splitlines() if "FATAL" in l or "Check failed" in l or "rendezvous" in l][:4]:
        print("   ", line[:200])
    if b"product" not in reply:
        for line in text.splitlines()[-6:]:
            print("    tail:", re.sub(r"[0-9a-f]{64}", "<64hex>", line)[:200])
    for f in (prof + ".sb", prof + ".err"):
        if os.path.exists(f):
            os.unlink(f)
    shutil.rmtree(prof, ignore_errors=True)
    listener.close()
    os.close(cw)
    os.close(rr)


APPS = (f'(allow mach-register (global-name-regex #"^{ID.replace(".", chr(92) + ".")}'
        + r'\.apps\.[0-9A-F]+$"))' + "\n")

run("unconfined control (mock keychain)", False, more=["--use-mock-keychain", "--password-store=basic"])
for i in range(2):
    run(f"confined, today's profile #{i + 1}", True)
run("confined, plus apps.<hex> register", True, extra=APPS)
run("confined, plus windowserver lookup (diagnostic only)", True,
    extra='(allow mach-lookup (global-name "com.apple.windowserver.active"))\n')
