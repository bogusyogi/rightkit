; Registers, updates, repairs and removes a sparse-package MSIX identity (right-release windows-identity builds it)
; for a per-user Tauri NSIS installer, and binds shortcuts to it. Include this file from the app's installerHooks file.
;
; Upgrades update the registered package in place (-ForceUpdateFromAnyVersion). Remove-AppxPackage deletes the package
; family's capability consent (microphone and the like), so a remove-then-add asks the user again or leaves a recorded
; Deny that Windows never asks about again. Order, inside one hidden PowerShell (tokens in brackets):
;   1. Wait up to 10 s for PROCESSES running from $INSTDIR to exit (Add-AppxPackage fails with 0x80073D02 while one runs).
;   2. Add in place; on 0x80073D02 wait 1 s and retry, 6 attempts [identity_update_retried, identity_updated_in_place].
;   3. Still failing while a healthy registration exists (Status Ok): stop, it is never removed [identity_failed_0x...].
;   4. Only with no healthy registration (fresh or broken) Remove then Add [identity_reregistered].
; Windows before build 19041 is skipped without a message.

; Insert in NSIS_HOOK_POSTINSTALL. APP prefixes the logo files under $INSTDIR\Assets and names the app in the log;
; MSIX is the package file in $INSTDIR; PACKAGE its identity name; PROCESSES comma-separated process names.
; The registration resolves logos from $INSTDIR\Assets, not from the MSIX: without them it succeeds with a placeholder
; icon, so it is skipped. A failure shows FAILURE_NOTICE to an interactive user only. Needs the template's $PassiveMode.
!macro RK_REGISTER_SPARSE_IDENTITY APP MSIX PACKAGE PROCESSES FAILURE_DETAIL FAILURE_NOTICE
  !if "${PACKAGE}" == ""
    !error "RK_REGISTER_SPARSE_IDENTITY needs the package identity name; it decides what may be removed"
  !endif
  IfFileExists "$INSTDIR\${MSIX}" rk_identity_present rk_identity_absent

rk_identity_present:
  IfFileExists "$INSTDIR\Assets\${APP}StoreLogo.png" 0 rk_identity_assets_absent
  IfFileExists "$INSTDIR\Assets\${APP}Square150x150Logo.png" 0 rk_identity_assets_absent
  IfFileExists "$INSTDIR\Assets\${APP}Square44x44Logo.png" 0 rk_identity_assets_absent
  IfFileExists "$INSTDIR\Assets\${APP}Square44x44Logo.targetsize-48_altform-unplated.png" 0 rk_identity_assets_absent
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "$$build = [System.Environment]::OSVersion.Version.Build; if ($$build -lt 19041) { Write-Output identity_skipped_pre_19041; exit 0 } $$inst = \"$INSTDIR\"; $$msix = \"$INSTDIR\${MSIX}\"; $$deadline = (Get-Date).AddSeconds(10); do { $$live = @(Get-Process -Name ${PROCESSES} -ErrorAction SilentlyContinue | Where-Object { $$_.Path -and $$_.Path.StartsWith($$inst, [System.StringComparison]::OrdinalIgnoreCase) }); if ($$live.Count -eq 0) { break }; Start-Sleep -Milliseconds 250 } while ((Get-Date) -lt $$deadline); $$ok = $$false; $$retried = $$false; $$code = 0; for ($$i = 0; $$i -lt 6; $$i++) { try { Add-AppxPackage -Path $$msix -ExternalLocation $$inst -ForceUpdateFromAnyVersion -ErrorAction Stop; $$ok = $$true; break } catch { $$code = [int]$$_.Exception.HResult; $$busy = ($$_.Exception.Message -match \"0x80073D02\") -or ((\"{0:X8}\" -f $$code) -eq \"80073D02\"); if ($$busy -and $$i -lt 5) { $$retried = $$true; Start-Sleep -Seconds 1 } else { break } } } if ($$retried) { Write-Output identity_update_retried } if ($$ok) { Write-Output identity_updated_in_place; exit 0 } $$healthy = @(Get-AppxPackage -Name ${PACKAGE} -ErrorAction SilentlyContinue | Where-Object { $$_.Status -eq \"Ok\" }); if ($$healthy.Count -gt 0) { Write-Output identity_failed_0x$$code; exit $$code } try { Get-AppxPackage -Name ${PACKAGE} -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue | Out-Null; Add-AppxPackage -Path $$msix -ExternalLocation $$inst -ErrorAction Stop; Write-Output identity_reregistered } catch { $$code = [int]$$_.Exception.HResult; Write-Output identity_failed_0x$$code; exit $$code }"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${FAILURE_DETAIL}"
    IfSilent rk_identity_notice_done 0
    StrCmp $PassiveMode 1 rk_identity_notice_done 0
    MessageBox MB_ICONEXCLAMATION|MB_OK "${FAILURE_NOTICE}"
    rk_identity_notice_done:
  ${EndIf}
  Goto rk_identity_done

rk_identity_assets_absent:
  DetailPrint "${APP} identity Assets missing from $INSTDIR\Assets; skipping registration to avoid a placeholder taskbar icon."
  Goto rk_identity_done

rk_identity_absent:
  DetailPrint "${MSIX} not found in the install directory; skipping identity registration."

rk_identity_done:
!macroend

; Insert in NSIS_HOOK_POSTUNINSTALL. Per-user removal, the installer's own scope.
!macro RK_REMOVE_SPARSE_IDENTITY APP PACKAGE
  !if "${PACKAGE}" == ""
    !error "RK_REMOVE_SPARSE_IDENTITY needs the package identity name"
  !endif
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -Command "Get-AppxPackage -Name ${PACKAGE} -ErrorAction SilentlyContinue | Remove-AppxPackage"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "${APP} identity package removal skipped (code 0x$0). Continuing."
  ${EndIf}
!macroend

; The COM property-store write of Tauri's SetLnkAppUserModelId, with the package's AUMID (PackageFamilyName!ApplicationId)
; in place of the bundle id. Without it Windows does not bind the shortcut, taskbar group or icon to the package.
; Needs the template's Win\COM.nsh and Win\Propkey.nsh.
!macro RK_SET_LNK_AUMID shortcut aumid
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("${shortcut}", ${STGM_READWRITE})'
      ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r2)'
      ${If} $2 P<> 0
        System::Call 'Oleaut32::SysAllocString(w "${aumid}") i.r3'
        System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r4'
        System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_BSTR},,&i4 $3)p.r5'
        ${IPropertyStore::SetValue} $2 '($4,$5)'
        System::Call 'Oleaut32::VariantClear(p r5)'
        System::Free $4
        System::Free $5
        ${IPropertyStore::Commit} $2 ""
        ${IUnknown::Release} $2 ""
        ${IPersistFile::Save} $1 '("${shortcut}",1)'
      ${EndIf}
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
!macroend
