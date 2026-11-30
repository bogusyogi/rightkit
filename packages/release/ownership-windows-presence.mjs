import { randomBytes } from "node:crypto";
import { spawnSync, windowsPowerShellEnvironment } from "./background-process.mjs";

const POWERSHELL = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
export const PRESENCE_TITLE = "RightKit ownership trust-sync - confirm it is you";
export const PRESENCE_APPROVE_PREFIX = "RK_PRESENCE_VERIFIED:";
export const PRESENCE_TIMEOUT_MS = 5 * 60 * 1000;

const psq = (value) => `'${String(value).replaceAll("'", "''")}'`;

const CSHARP = `
using System; using System.Runtime.InteropServices; using System.Text;
public static class RkPresence {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct CREDUI_INFO { public int cbSize; public IntPtr hwndParent; public string pszMessageText; public string pszCaptionText; public IntPtr hbmBanner; }
  [DllImport("credui.dll", CharSet=CharSet.Unicode)] static extern int CredUIPromptForWindowsCredentials(ref CREDUI_INFO ui, int authError, ref uint authPackage, IntPtr inBuf, uint inSize, out IntPtr outBuf, out uint outSize, ref bool save, int flags);
  [DllImport("credui.dll", CharSet=CharSet.Unicode)] static extern bool CredUnPackAuthenticationBufferW(int flags, IntPtr buf, uint size, StringBuilder user, ref int userLen, StringBuilder domain, ref int domLen, StringBuilder pass, ref int passLen);
  [DllImport("advapi32.dll", SetLastError=true, CharSet=CharSet.Unicode)] static extern bool LogonUserW(string user, string domain, string pass, int type, int provider, out IntPtr token);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("ole32.dll")] static extern void CoTaskMemFree(IntPtr p);
  [ComImport, Guid("39E050C3-4E74-441A-8DC0-B81104DF949C"), InterfaceType(ComInterfaceType.InterfaceIsIInspectable)]
  interface IUserConsentVerifierInterop { [PreserveSig] int RequestVerificationForWindowAsync(IntPtr appWindow, IntPtr message, [In] ref Guid riid, out IntPtr op); }
  [DllImport("combase.dll")] static extern int RoGetActivationFactory(IntPtr cls, [In] ref Guid iid, out IntPtr factory);
  [DllImport("combase.dll", CharSet=CharSet.Unicode)] static extern int WindowsCreateString(string s, int len, out IntPtr h);
  [DllImport("combase.dll")] static extern int WindowsDeleteString(IntPtr h);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, int flags, UIntPtr extra);
  // Raw IAsyncOperation pointer for a Hello request owned by hwnd (so the dialog opens in front of it), or Zero on failure.
  public static IntPtr RequestForWindow(IntPtr hwnd, string message, Guid riid) {
    IntPtr cls = IntPtr.Zero, msg = IntPtr.Zero, fac = IntPtr.Zero;
    try {
      string name = "Windows.Security.Credentials.UI.UserConsentVerifier";
      if (WindowsCreateString(name, name.Length, out cls) != 0) return IntPtr.Zero;
      Guid iid = typeof(IUserConsentVerifierInterop).GUID;
      if (RoGetActivationFactory(cls, ref iid, out fac) != 0 || fac == IntPtr.Zero) return IntPtr.Zero;
      if (WindowsCreateString(message, message.Length, out msg) != 0) return IntPtr.Zero;
      IUserConsentVerifierInterop f = (IUserConsentVerifierInterop)Marshal.GetObjectForIUnknown(fac);
      IntPtr op; int rc = f.RequestVerificationForWindowAsync(hwnd, msg, ref riid, out op);
      return rc == 0 ? op : IntPtr.Zero;
    } finally {
      if (msg != IntPtr.Zero) WindowsDeleteString(msg);
      if (cls != IntPtr.Zero) WindowsDeleteString(cls);
      if (fac != IntPtr.Zero) Marshal.Release(fac);
    }
  }
  // Best-effort foreground grab: a synthetic Alt press lets SetForegroundWindow succeed from a freshly launched elevated process.
  public static void Foreground(IntPtr h) { keybd_event(0x12, 0, 0, UIntPtr.Zero); keybd_event(0x12, 0, 2, UIntPtr.Zero); SetForegroundWindow(h); }
  // Returns the verified "DOMAIN\\\\user" or null. Three attempts; Cancel ends immediately.
  public static string Verify(string message, string caption) {
    int authError = 0;
    for (int attempt = 0; attempt < 3; attempt++) {
      CREDUI_INFO ui = new CREDUI_INFO(); ui.cbSize = Marshal.SizeOf(typeof(CREDUI_INFO)); ui.pszMessageText = message; ui.pszCaptionText = caption;
      uint pkg = 0; IntPtr outBuf; uint outSize; bool save = false;
      int rc = CredUIPromptForWindowsCredentials(ref ui, authError, ref pkg, IntPtr.Zero, 0, out outBuf, out outSize, ref save, 0x200);
      if (rc != 0) return null;
      StringBuilder u = new StringBuilder(513), d = new StringBuilder(257), p = new StringBuilder(513);
      int ul = u.Capacity, dl = d.Capacity, pl = p.Capacity;
      bool ok = CredUnPackAuthenticationBufferW(0, outBuf, outSize, u, ref ul, d, ref dl, p, ref pl);
      byte[] zero = new byte[outSize]; Marshal.Copy(zero, 0, outBuf, (int)outSize); CoTaskMemFree(outBuf);
      if (!ok) return null;
      IntPtr token;
      string dom = d.Length > 0 ? d.ToString() : ".";
      bool logon = LogonUserW(u.ToString(), dom, p.ToString(), 2, 0, out token);
      p.Clear();
      if (logon) { CloseHandle(token); return (d.Length > 0 ? d.ToString() + "\\\\" : "") + u.ToString(); }
      authError = 1326;
    }
    return null;
  }
}`;

export function buildPresenceScript(summary, nonce, helloMessage = presenceHelloMessage(summary)) {
  const clean = (v) => String(v).replaceAll("\0", "");
  return [
    "$ErrorActionPreference='Stop'",
    "try {",
    "if (-not [Environment]::UserInteractive) { exit 3 }",
    "if ([System.Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) { exit 3 }",
    "$console=(Get-CimInstance -ClassName Win32_ComputerSystem).UserName; if (-not $console) { exit 3 }",
    "$consoleSid=(New-Object Security.Principal.NTAccount($console)).Translate([Security.Principal.SecurityIdentifier]).Value",
    `Add-Type -TypeDefinition @'${CSHARP}\n'@`,
    "Add-Type -AssemblyName System.Windows.Forms",
    "Add-Type -AssemblyName System.Runtime.WindowsRuntime",
    "[void][Windows.Security.Credentials.UI.UserConsentVerifier,Windows.Security.Credentials.UI,ContentType=WindowsRuntime]",
    "[void][Windows.Security.Credentials.UI.UserConsentVerifierAvailability,Windows.Security.Credentials.UI,ContentType=WindowsRuntime]",
    "[void][Windows.Security.Credentials.UI.UserConsentVerificationResult,Windows.Security.Credentials.UI,ContentType=WindowsRuntime]",
    "[void][Windows.Foundation.IAsyncOperation`1,Windows.Foundation,ContentType=WindowsRuntime]",
    "$asTask=@([System.WindowsRuntimeSystemExtensions].GetMethods()|Where-Object{ $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]",
    "function Await($op,$type){ $t=$asTask.MakeGenericMethod($type).Invoke($null,[object[]]@($op)); [void]$t.Wait(); $t.Result }",
    "$avail='Error'; try { $avail=[string](Await ([Windows.Security.Credentials.UI.UserConsentVerifier]::CheckAvailabilityAsync()) ([Windows.Security.Credentials.UI.UserConsentVerifierAvailability])) } catch { $avail='Error' }",
    "if ($avail -eq 'Available') {",
    "  if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne $consoleSid) { exit 1 }",
    `  $msg=${psq(clean(helloMessage))}`,
    "  $rtype=[Windows.Security.Credentials.UI.UserConsentVerificationResult]",
    "  $form=New-Object Windows.Forms.Form; $form.TopMost=$true; $form.ShowInTaskbar=$false; $form.FormBorderStyle='None'; $form.StartPosition='CenterScreen'; $form.Opacity=0.01; $form.Size=New-Object Drawing.Size(2,2)",
    "  $form.Show(); $form.Activate(); [RkPresence]::Foreground($form.Handle)",
    "  $res=$null",
    "  try {",
    "    $iid=([Windows.Foundation.IAsyncOperation`1].MakeGenericType($rtype)).GUID",
    "    $ptr=[RkPresence]::RequestForWindow($form.Handle,$msg,$iid)",
    "    if ($ptr -ne [IntPtr]::Zero) { $res=[string](Await ([Runtime.InteropServices.Marshal]::GetObjectForIUnknown($ptr)) $rtype) }",
    "  } catch { $res=$null }",
    "  if ($null -eq $res) { try { $res=[string](Await ([Windows.Security.Credentials.UI.UserConsentVerifier]::RequestVerificationAsync($msg)) $rtype) } catch { $form.Close(); exit 2 } }",
    "  $form.Close()",
    "  if ($res -ne 'Verified') { exit 1 }",
    "} else {",
    `  $who=[RkPresence]::Verify(${psq(clean(summary))}, ${psq(PRESENCE_TITLE)})`,
    "  if (-not $who) { exit 1 }",
    "  $a=(New-Object Security.Principal.NTAccount($who)).Translate([Security.Principal.SecurityIdentifier]).Value",
    "  if ($a -ne $consoleSid) { exit 1 }",
    "}",
    `[Console]::Out.WriteLine(${psq(`${PRESENCE_APPROVE_PREFIX}${nonce}`)}); exit 0`,
    "} catch { exit 2 }",
  ].join("\n");
}

export function presenceHelloMessage(summary) {
  const lines = String(summary).split(/\r?\n/).slice(1, 4).map((l) => l.trim()).filter(Boolean);
  return `RightKit ownership trust-sync: ${lines.join("; ")}`.slice(0, 200);
}

export function presenceSummary({ existing, next }) {
  const keys = (t) => t?.keyCheckpoint?.sequence ?? "none";
  const digest = (t) => String(t?.minimumCatalogDigest ?? "none").slice(0, 8);
  return [
    "RightKit will update the protected ownership trust on this computer.",
    `Catalog: ${digest(existing)} -> ${digest(next)}`,
    `Key log sequence: ${keys(existing)} -> ${keys(next)}`,
    `Repositories: ${existing?.repositories?.length ?? 0} -> ${next?.repositories?.length ?? 0}`,
    "Approve with Windows Hello (or your Windows password). Cancel to refuse.",
  ].join("\n").slice(0, 900);
}

export function requireWindowsPresence({ summary, run = spawnSync, nonce = randomBytes(16).toString("hex"), timeoutMs = PRESENCE_TIMEOUT_MS } = {}) {
  const script = buildPresenceScript(summary, nonce);
  const r = run(POWERSHELL, ["-NoProfile", "-Sta", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")], {
    encoding: "utf8", windowsHide: false, timeout: timeoutMs, killSignal: "SIGKILL", env: windowsPowerShellEnvironment(),
  });
  const approved = r && !r.error && r.status === 0 && String(r.stdout ?? "").split(/\r?\n/).includes(`${PRESENCE_APPROVE_PREFIX}${nonce}`);
  if (!approved) throw Object.assign(new Error("RK_OWNERSHIP_PRESENCE_DENIED: the signed-in user did not verify their presence (Windows Hello or password) at the desktop; trust was not changed"), { code: "RK_OWNERSHIP_PRESENCE_DENIED" });
  return true;
}
