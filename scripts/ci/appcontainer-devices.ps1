# Windows Server images, GitHub's hosted runners among them, give app containers no access to the null
# device or the mount point manager. git cannot start in one without them, so rightkit-sandbox cannot run
# git there. Windows 11 grants both. This gives the throwaway runner the Windows 11 permissions, so the
# tests run against what an app's user has.
# The permissions have not held on every VM, so this proves them: it reads both DACLs back, then asks for a
# DOS final path from inside a real app container. Refused, it sets them again, 3 times in all.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'appcontainer-devices: for a CI runner only, never a user''s machine' }
$signatures = @'
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
[DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string sddl, uint revision, out IntPtr descriptor, IntPtr size);
[DllImport("advapi32.dll", SetLastError=true)] public static extern bool SetKernelObjectSecurity(IntPtr handle, uint information, IntPtr descriptor);
[DllImport("advapi32.dll", SetLastError=true)] public static extern bool GetKernelObjectSecurity(IntPtr handle, uint information, byte[] descriptor, uint length, out uint needed);
[DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr handle);
'@
$api = Add-Type -MemberDefinition $signatures -Name Devices -Namespace RightKitCi -PassThru
# Read from a Windows 11 machine, build 26300.
$devices = [ordered]@{
    '\\.\NUL'               = 'D:(A;;0x1201bf;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;RC)(A;;0x1201bf;;;AC)(A;;0x1201bf;;;S-1-15-2-2)'
    '\\.\MountPointManager' = 'D:(A;;FX;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)(A;;FX;;;RC)(A;;FX;;;AC)(A;;FX;;;S-1-15-2-2)'
}

# Each of these returns nothing on success, else what went wrong.
function Set-Device($name) {
    $descriptor = [IntPtr]::Zero
    # READ_CONTROL | WRITE_DAC, shared for reading and writing, OPEN_EXISTING; 4 is the DACL.
    $handle = $api::CreateFileW($name, 0x60000, 3, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    $set = $handle -ne [IntPtr](-1) -and
        $api::ConvertStringSecurityDescriptorToSecurityDescriptorW($devices[$name], 1, [ref]$descriptor, [IntPtr]::Zero) -and
        $api::SetKernelObjectSecurity($handle, 4, $descriptor)
    if (-not $set) { "$name not set, error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    if ($handle -ne [IntPtr](-1)) { [void]$api::CloseHandle($handle) }
}
function Test-Device($name) {
    $handle = $api::CreateFileW($name, 0x20000, 3, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    if ($handle -eq [IntPtr](-1)) { return "$name not opened to read back, error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    $bytes = [byte[]]::new(65536)
    $needed = [uint32]0
    $read = $api::GetKernelObjectSecurity($handle, 4, $bytes, $bytes.Length, [ref]$needed)
    $problem = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    [void]$api::CloseHandle($handle)
    if (-not $read) { return "$name not read back, error $problem" }
    $held = [Security.AccessControl.RawSecurityDescriptor]::new($bytes, 0).DiscretionaryAcl
    foreach ($want in [Security.AccessControl.RawSecurityDescriptor]::new($devices[$name]).DiscretionaryAcl) {
        $match = $held | Where-Object {
            $_.AceQualifier -eq 'AccessAllowed' -and $_.SecurityIdentifier -eq $want.SecurityIdentifier -and
            ($_.AccessMask -band $want.AccessMask) -eq $want.AccessMask
        }
        if (-not $match) { "$name lacks $($want.SecurityIdentifier) after it was set" }
    }
}

# The probe: run by us, it makes a throwaway app container and starts itself inside it once per folder.
# The child answers by exit code alone, so nothing has to be shared with the container but the folders.
# C# 5: the compiler that ships with Windows.
$source = @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;

static class Probe
{
    const int Given = 42, NotContained = 43, OpenRefused = 100000, PathRefused = 200000;

    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfo
    {
        public int cb;
        public IntPtr reserved, desktop, title;
        public int x, y, xSize, ySize, xChars, yChars, fill, flags;
        public short show, reservedSize;
        public IntPtr reservedData, input, output, error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfoEx { public StartupInfo info; public IntPtr attributes; }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInformation { public IntPtr process, thread; public int processId, threadId; }
    [StructLayout(LayoutKind.Sequential)]
    struct SecurityCapabilities { public IntPtr sid, capabilities; public int count, reserved; }

    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    static extern int CreateAppContainerProfile(string name, string display, string description, IntPtr capabilities, int count, out IntPtr sid);
    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    static extern int DeleteAppContainerProfile(string name);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string application, StringBuilder commandLine, IntPtr processSecurity, IntPtr threadSecurity, bool inherit, uint flags, IntPtr environment, string directory, ref StartupInfoEx startup, out ProcessInformation process);
    [DllImport("kernel32.dll")]
    static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll")]
    static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetTokenInformation(IntPtr token, int what, out int value, int length, out int returned);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetFinalPathNameByHandleW(IntPtr handle, StringBuilder path, uint length, uint flags);

    static int Main(string[] args)
    {
        if (args.Length == 2 && args[0] == "child") return Child(args[1]);
        return args.Length == 0 ? 1 : Parent(args);
    }

    // Inside the container. A child that is not contained would be given the path and prove nothing.
    static int Child(string folder)
    {
        IntPtr token;
        int contained, returned;
        // TOKEN_QUERY; 29 is TokenIsAppContainer.
        if (!OpenProcessToken(GetCurrentProcess(), 8, out token) || !GetTokenInformation(token, 29, out contained, 4, out returned) || contained == 0)
            return NotContained;
        // As git opens its folder: no access asked, all sharing, OPEN_EXISTING, a directory.
        IntPtr handle = CreateFileW(folder, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
        if (handle == new IntPtr(-1)) return OpenRefused + Marshal.GetLastWin32Error();
        // 0 is FILE_NAME_NORMALIZED | VOLUME_NAME_DOS: the form that needs the drive letter.
        StringBuilder path = new StringBuilder(32768);
        return GetFinalPathNameByHandleW(handle, path, 32768, 0) == 0 ? PathRefused + Marshal.GetLastWin32Error() : Given;
    }

    static int Parent(string[] folders)
    {
        string name = "rightkit.ci.devices." + Guid.NewGuid().ToString("N");
        IntPtr sid;
        int made = CreateAppContainerProfile(name, name, name, IntPtr.Zero, 0, out sid);
        if (made != 0)
        {
            Console.WriteLine("no app container profile, HRESULT 0x{0:x8}", made);
            return 1;
        }
        try
        {
            string exe = System.Reflection.Assembly.GetExecutingAssembly().Location;
            SecurityIdentifier container = new SecurityIdentifier(sid);
            // The program's own folder is one of these.
            foreach (string folder in folders) Grant(folder, container);
            bool all = true;
            foreach (string folder in folders)
            {
                uint code = Run(exe, folder, sid);
                string said = code == Given ? "given"
                    : code == NotContained ? "not asked: the child was not in an app container"
                    : code >= PathRefused && code < PathRefused + 100000 ? "refused, error " + (code - PathRefused)
                    : code >= OpenRefused && code < PathRefused ? "not asked: folder not opened, error " + (code - OpenRefused)
                    : "not asked: the child ended with 0x" + code.ToString("x8");
                Console.WriteLine("DOS final path from an app container, {0}: {1}", folder, said);
                all &= code == Given;
            }
            return all ? 0 : 1;
        }
        finally
        {
            DeleteAppContainerProfile(name);
        }
    }

    static void Grant(string folder, SecurityIdentifier container)
    {
        DirectorySecurity security = Directory.GetAccessControl(folder);
        security.AddAccessRule(new FileSystemAccessRule(container, FileSystemRights.ReadAndExecute,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        Directory.SetAccessControl(folder, security);
    }

    static uint Run(string exe, string folder, IntPtr sid)
    {
        SecurityCapabilities capabilities = new SecurityCapabilities();
        capabilities.sid = sid;
        IntPtr value = Marshal.AllocHGlobal(Marshal.SizeOf(capabilities));
        Marshal.StructureToPtr(capabilities, value, false);
        IntPtr size = IntPtr.Zero;
        InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
        IntPtr list = Marshal.AllocHGlobal(size);
        StartupInfoEx startup = new StartupInfoEx();
        startup.info.cb = Marshal.SizeOf(startup);
        startup.attributes = list;
        ProcessInformation process;
        // PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES; EXTENDED_STARTUPINFO_PRESENT | DETACHED_PROCESS.
        if (!InitializeProcThreadAttributeList(list, 1, 0, ref size)
            || !UpdateProcThreadAttribute(list, 0, new IntPtr(0x20009), value, new IntPtr(Marshal.SizeOf(capabilities)), IntPtr.Zero, IntPtr.Zero)
            || !CreateProcessW(exe, new StringBuilder("\"" + exe + "\" child \"" + folder + "\""), IntPtr.Zero, IntPtr.Zero, false,
                0x00080008, IntPtr.Zero, Path.GetDirectoryName(exe), ref startup, out process))
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error(), "the child did not start in the app container");
        if (WaitForSingleObject(process.process, 60000) != 0) TerminateProcess(process.process, 1);
        WaitForSingleObject(process.process, 5000);
        uint code;
        if (!GetExitCodeProcess(process.process, out code)) code = 1;
        return code;
    }
}
'@

# One folder on the system volume and one on the checkout's: on a failing runner the system volume answered
# and the checkout's was refused, in the same container. The program itself sits on the system volume.
$unique = "rightkit-devices-$([guid]::NewGuid().ToString('N'))"
$folders = @(
    (Join-Path $env:SystemRoot "Temp\$unique")
    (Join-Path (Split-Path $env:GITHUB_WORKSPACE -Parent) $unique)
)
$usable = $false
try {
    foreach ($folder in $folders) { [void](New-Item -ItemType Directory -Path $folder) }
    $probe = Join-Path $folders[0] 'probe.exe'
    Set-Content -Path (Join-Path $folders[0] 'probe.cs') -Value $source
    & (Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe') /nologo "/out:$probe" (Join-Path $folders[0] 'probe.cs')
    if ($LASTEXITCODE -ne 0) { throw 'appcontainer-devices: runner not usable: the probe did not compile' }
    foreach ($attempt in 1..3) {
        $problems = @(foreach ($name in $devices.Keys) { Set-Device $name; Test-Device $name })
        if ($problems.Count -eq 0) {
            & $probe @folders
            if ($LASTEXITCODE -ne 0) { $problems = @('an app container did not get every DOS final path') }
        }
        if ($problems.Count -eq 0) { $usable = $true; break }
        "attempt $attempt of 3: $($problems -join '; ')"
        if ($attempt -lt 3) { Start-Sleep -Seconds 5 }
    }
}
finally {
    Remove-Item -Path $folders -Recurse -Force -ErrorAction SilentlyContinue
}
if (-not $usable) { throw "appcontainer-devices: runner not usable: $($problems -join '; ')" }
'both devices have the Windows 11 permissions, and an app container resolves drive letters'
