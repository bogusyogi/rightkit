# Check branch only, never merged: which Windows call is refused inside the sandbox.
# -Tools holds rightkit-sandbox-exec.exe; each -Parents folder gets a throwaway rk-probe\repo.
param([Parameter(Mandatory)][string]$Tools, [Parameter(Mandatory)][string[]]$Parents)
$ErrorActionPreference = 'Continue'
$source = @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
class Probe {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(IntPtr handle, StringBuilder path, uint length, uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetLongPathNameW(string path, StringBuilder full, uint length);
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);

    static IntPtr Open(string label, string path, uint access) {
        IntPtr handle = CreateFileW(path, access, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
        int error = Marshal.GetLastWin32Error();
        Console.WriteLine("open {0} {1}: {2}", label, path, handle == new IntPtr(-1) ? "error " + error : "ok");
        return handle;
    }

    static int Main(string[] args) {
        string folder = args[0];
        IntPtr handle = Open("folder", folder, 0);
        if (handle != new IntPtr(-1)) {
            // 0 drive letter, normalized; 8 drive letter, as opened; 1 volume GUID; 2 NT device; 4 no volume.
            foreach (uint flags in new uint[] { 0, 8, 1, 2, 4 }) {
                StringBuilder path = new StringBuilder(1024);
                uint length = GetFinalPathNameByHandleW(handle, path, 1024, flags);
                int error = Marshal.GetLastWin32Error();
                Console.WriteLine("final path, flags {0}: {1}", flags, length == 0 ? "error " + error : path.ToString());
            }
            CloseHandle(handle);
        }
        StringBuilder full = new StringBuilder(1024);
        uint got = GetLongPathNameW(folder, full, 1024);
        int failed = Marshal.GetLastWin32Error();
        Console.WriteLine("long path: {0}", got == 0 ? "error " + failed : full.ToString());
        for (string at = folder; at != null; at = Path.GetDirectoryName(at)) {
            IntPtr listed = Open("list", at, 1);
            if (listed != new IntPtr(-1)) CloseHandle(listed);
            IntPtr stated = Open("attributes", at, 0x80);
            if (stated != new IntPtr(-1)) CloseHandle(stated);
        }
        Open("device", @"\\.\MountPointManager", 0);
        return 0;
    }
}
'@
$probe = Join-Path $Tools 'probe.exe'
if (-not (Test-Path $probe)) { Add-Type -TypeDefinition $source -OutputAssembly $probe -OutputType ConsoleApplication }
$exec = Join-Path $Tools 'rightkit-sandbox-exec.exe'
$git = (Get-Command git.exe).Source
foreach ($parent in $Parents) {
    $base = Join-Path $parent 'rk-probe'
    $repo = Join-Path $base 'repo'
    New-Item -ItemType Directory -Force $repo | Out-Null
    & $git -C $repo init --quiet
    "=== $repo"
    '--- outside the sandbox'
    & $probe $repo 2>&1
    '--- inside'
    & $exec --read-only $Tools --writable $repo --cwd $repo -- $probe $repo 2>&1
    "exit $LASTEXITCODE"
    '--- git inside'
    & $exec --writable $repo --cwd $repo -- $git rev-parse --show-toplevel 2>&1
    "exit $LASTEXITCODE"
    # git runs filters through its MSYS shell: does that shell start at all?
    $sh = Join-Path $env:ProgramFiles 'Git\usr\bin\sh.exe'
    '--- sh outside'
    & $sh -c 'echo sh-ran' 2>&1
    "exit $LASTEXITCODE"
    '--- sh inside'
    & $exec --writable $repo --cwd $repo -- $sh -c 'echo sh-ran; touch made-by-sh; ls' 2>&1
    "exit $LASTEXITCODE"
    Remove-Item -Recurse -Force $base
}
