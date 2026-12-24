; Install and uninstall steps for a per-user Tauri NSIS installer. Include this file from the app's
; installerHooks file and insert the macros from its hook macros. Names and messages come from the app.

; Stops the app and its helper processes before files are written or removed. Never a tree kill: an in-app update
; starts the installer as a child of the app. MAIN is stopped first in each pass because it owns the helpers.
; MAIN and HELPERS are process names without .exe, HELPERS comma-separated. Aborts after 20 seconds.
!macro RK_STOP_PROCESSES MAIN HELPERS STATUS FAILURE_MESSAGE
  DetailPrint "${STATUS}"
  ; NSIS consumes a single $, so PowerShell variables use $$ here.
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$deadline=(Get-Date).AddSeconds(20); do { $$main=@(Get-Process -Name ${MAIN} -ErrorAction SilentlyContinue); $$eng=@(Get-Process -Name ${HELPERS} -ErrorAction SilentlyContinue); if (($$main.Count + $$eng.Count) -eq 0) { exit 0 }; $$main | Stop-Process -Force -ErrorAction SilentlyContinue; $$eng | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 200 } while ((Get-Date) -lt $$deadline); exit 1"'
  Pop $0
  StrCmp $0 0 +2 0
    Abort "${FAILURE_MESSAGE}"
  Sleep 500
!macroend

; Deletes the per-user uninstall entries an earlier installer left under DISPLAY_NAME.
!macro RK_REMOVE_LEGACY_UNINSTALL_ENTRY DISPLAY_NAME
  !if "${DISPLAY_NAME}" == ""
    !error "RK_REMOVE_LEGACY_UNINSTALL_ENTRY needs a display name; an empty one matches every entry without one"
  !endif
  StrCpy $R0 0
  rk_legacy_entry_loop:
    EnumRegKey $R1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R0
    StrCmp $R1 "" rk_legacy_entry_done
    ReadRegStr $R2 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "DisplayName"
    StrCmp $R2 "${DISPLAY_NAME}" 0 rk_legacy_entry_next
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1"
    DetailPrint "Removed legacy uninstall entry: ${DISPLAY_NAME}"
  rk_legacy_entry_next:
    IntOp $R0 $R0 + 1
    Goto rk_legacy_entry_loop
  rk_legacy_entry_done:
!macroend

; Removes an earlier installer's folder PARENT\NAME, when it holds anything.
!macro RK_REMOVE_LEGACY_INSTALL_DIR PARENT NAME
  !if "${NAME}" == ""
    !error "RK_REMOVE_LEGACY_INSTALL_DIR needs a folder name; an empty one would remove the whole parent"
  !endif
  ${If} ${FileExists} "${PARENT}\${NAME}\*.*"
    RMDir /r "${PARENT}\${NAME}"
    DetailPrint "Removed legacy install root: ${PARENT}\${NAME}"
  ${EndIf}
!macroend

; Puts $INSTDIR on the user PATH (the unexpanded value, deduplicated so an update does not add it twice) and tells
; new shells. LABEL names the entry in the installer log.
!macro RK_ADD_USER_PATH LABEL
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$inst = \"$INSTDIR\".TrimEnd([char]92); $$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey(\"Environment\", $$true); $$raw = [string]$$k.GetValue(\"Path\", \"\", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$parts = @($$raw -split \";\" | Where-Object { $$_ -and ($$_.TrimEnd([char]92) -ine $$inst) }); $$parts += $$inst; $$k.SetValue(\"Path\", ($$parts -join \";\"), [Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${LABEL} PATH entry skipped (code 0x$0). Continuing."
  ${EndIf}
  System::Call 'user32::SendMessageTimeoutW(p 0xffff, i 0x1A, p 0, w "Environment", i 2, i 5000, *p .R9)'
!macroend

!macro RK_REMOVE_USER_PATH LABEL
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$inst = \"$INSTDIR\".TrimEnd([char]92); $$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey(\"Environment\", $$true); $$raw = [string]$$k.GetValue(\"Path\", \"\", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$parts = @($$raw -split \";\" | Where-Object { $$_ -and ($$_.TrimEnd([char]92) -ine $$inst) }); $$k.SetValue(\"Path\", ($$parts -join \";\"), [Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${LABEL} PATH entry removal skipped (code 0x$0). Continuing."
  ${EndIf}
  System::Call 'user32::SendMessageTimeoutW(p 0xffff, i 0x1A, p 0, w "Environment", i 2, i 5000, *p .R9)'
!macroend

; Relaunches after a passive in-app update only when /R is absent: the template's .onInstSuccess relaunches with /R,
; and running both launchers opens a second instance. Needs the Tauri template's $UpdateMode and ${MAINBINARYNAME}.
!macro RK_RELAUNCH_AFTER_UPDATE
  ${If} $UpdateMode = 1
    ${GetOptions} $CMDLINE "/R" $R0
    ${If} ${Errors}
      IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
        Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
    ${EndIf}
  ${EndIf}
!macroend

; Appends DIR to the user PATH only when it is absent, keeping every existing entry and the REG_EXPAND_SZ kind, and
; tells new shells. Never reads Path through an NSIS string: a value longer than the string limit reads as "" and would
; be replaced by this one entry. Leaves PowerShell's exit code in $R0.
!macro RK_APPEND_USER_PATH DIR
  ; The folder reaches PowerShell through the environment: written into the command, an apostrophe in it ends the string.
  StrCpy $R0 "${DIR}"
  System::Call 'kernel32::SetEnvironmentVariableW(w "RK_PATH_DIR", w R0)'
  nsExec::ExecToStack /TIMEOUT=30000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d=$$env:RK_PATH_DIR;$$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true); $$v=[string]$$k.GetValue('Path','','DoNotExpandEnvironmentNames'); $$parts=@(($$v -split ';') | Where-Object { $$_ }); if((($$parts | ForEach-Object { $$_.TrimEnd('\') }) -notcontains $$d)){ $$parts += $$d }; $$k.SetValue('Path',($$parts -join ';'),[Microsoft.Win32.RegistryValueKind]::ExpandString); $$k.Close()"`
  Pop $R0
  Pop $R1
!macroend

!macro RK_BROADCAST_ENVIRONMENT
  SendMessage ${HWND_BROADCAST} ${WM_WININICHANGE} 0 "STR:Environment" /TIMEOUT=5000
!macroend

; Removes DIR. A reparse point there is unlinked, never recursed into, so a planted junction cannot redirect the delete.
; Aborts with FAILURE_MESSAGE when it still holds something.
!macro RK_REMOVE_DIR_NO_FOLLOW DIR FAILURE_MESSAGE
  ${If} ${FileExists} "${DIR}\*.*"
    nsExec::ExecToStack /TIMEOUT=30000 '"$SYSDIR\fsutil.exe" reparsepoint query "${DIR}"'
    Pop $R0
    Pop $R1
    ${If} $R0 = 0
      RMDir "${DIR}"
    ${Else}
      RMDir /r "${DIR}"
    ${EndIf}
    ${If} ${FileExists} "${DIR}\*.*"
      Abort "${FAILURE_MESSAGE}"
    ${EndIf}
  ${EndIf}
!macroend

; Deletes the per-user Start Menu and desktop shortcuts called NAME, whatever they point at.
!macro RK_REMOVE_SHORTCUTS NAME
  !if "${NAME}" == ""
    !error "RK_REMOVE_SHORTCUTS needs a shortcut name"
  !endif
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"
!macroend
