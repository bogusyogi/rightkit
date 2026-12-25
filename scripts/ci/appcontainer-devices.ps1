# Windows Server images, GitHub's hosted runners among them, give app containers no access to the null
# device or the mount point manager. git cannot start in one without them, so rightkit-sandbox cannot run
# git there. Windows 11 grants both. This gives the throwaway runner the Windows 11 permissions, so the
# tests run against what an app's user has.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'appcontainer-devices: for a CI runner only, never a user''s machine' }

$signatures = @'
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
[DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string sddl, uint revision, out IntPtr descriptor, IntPtr size);
[DllImport("advapi32.dll", SetLastError=true)] public static extern bool SetKernelObjectSecurity(IntPtr handle, uint information, IntPtr descriptor);
[DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr handle);
'@
$api = Add-Type -MemberDefinition $signatures -Name Devices -Namespace RightKitCi -PassThru

# Read from a Windows 11 machine, build 26300.
$devices = [ordered]@{
    '\\.\NUL'               = 'D:(A;;0x1201bf;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;RC)(A;;0x1201bf;;;AC)(A;;0x1201bf;;;S-1-15-2-2)'
    '\\.\MountPointManager' = 'D:(A;;FX;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)(A;;FX;;;RC)(A;;FX;;;AC)(A;;FX;;;S-1-15-2-2)'
}
foreach ($name in $devices.Keys) {
    $descriptor = [IntPtr]::Zero
    # READ_CONTROL | WRITE_DAC, shared for reading and writing, OPEN_EXISTING; 4 is the DACL.
    $handle = $api::CreateFileW($name, 0x60000, 3, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    $set = $handle -ne [IntPtr](-1) -and
        $api::ConvertStringSecurityDescriptorToSecurityDescriptorW($devices[$name], 1, [ref]$descriptor, [IntPtr]::Zero) -and
        $api::SetKernelObjectSecurity($handle, 4, $descriptor)
    if (-not $set) { throw "appcontainer-devices: $name failed with error $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [void]$api::CloseHandle($handle)
    "$name has the Windows 11 permissions"
}
