!include "${__FILEDIR__}\nsis-app-hooks.nsh"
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

!macro RK_RUN_SPARSE_IDENTITY ACTION PACKAGE
  !insertmacro RK_PS_HOST
  InitPluginsDir
  File "/oname=$PLUGINSDIR\rk-identity.ps1" "${RK_TEMPLATES}\nsis-sparse-identity.ps1"
  !insertmacro RK_ENV "RK_IDENTITY_NAME" "${PACKAGE}"
  nsExec::Exec '"$RkPs" -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "$PLUGINSDIR\rk-identity.ps1" ${ACTION}'
  Pop $0
!macroend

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
  !insertmacro RK_ENV "RK_IDENTITY_ROOT" "$INSTDIR"
  !insertmacro RK_ENV "RK_IDENTITY_FILE" "${MSIX}"
  !insertmacro RK_ENV "RK_IDENTITY_PROCESSES" "${PROCESSES}"
  !insertmacro RK_RUN_SPARSE_IDENTITY register "${PACKAGE}"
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
  !insertmacro RK_RUN_SPARSE_IDENTITY remove "${PACKAGE}"
  ${If} $0 != 0
    DetailPrint "${APP} identity package removal skipped (code 0x$0). Continuing."
  ${EndIf}
!macroend
