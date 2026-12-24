; For an app with helper processes that keep its files open. Opt in by naming this file in
; bundle.windows.nsis.installerHooks: before install it ends the app and every process it started.
; nsExec::Exec runs hidden; ExecWait would show a cmd/taskkill window during install.
!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Closing running ${PRODUCTNAME} processes..."
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /T /IM "${PRODUCTNAME}.exe"'
  Pop $0
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /T /IM "${MAINBINARYNAME}.exe"'
  Pop $0
!macroend
