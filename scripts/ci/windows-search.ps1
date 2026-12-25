# rightkit-fsindex reads the Windows Search index on Windows, and Index::open refuses without the
# service. Windows 11 runs it; a hosted runner, which is Windows Server, has it off or not installed.
# This switches it on for the throwaway runner.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'windows-search: for a CI runner only, never a user''s machine' }

if (-not (Get-Service -Name WSearch -ErrorAction SilentlyContinue)) {
    $feature = Install-WindowsFeature -Name Search-Service
    "Search-Service installed: success=$($feature.Success) restart needed=$($feature.RestartNeeded)"
}
Set-Service -Name WSearch -StartupType Automatic
Start-Service -Name WSearch
(Get-Service -Name WSearch).WaitForStatus('Running', '00:02:00')
"WSearch: $((Get-Service -Name WSearch).Status)"
