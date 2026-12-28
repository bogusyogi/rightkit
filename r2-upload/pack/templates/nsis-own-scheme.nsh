!include "${__FILEDIR__}\nsis-app-hooks.nsh"
; For an app that registers a URL scheme for the user at run time, which the installer knows nothing about.
; Insert in NSIS_HOOK_POSTUNINSTALL: removes the scheme on uninstall, only while it still opens this
; install, and never during an update.
!macro RK_REMOVE_OWN_SCHEME SCHEME
  ${If} $UpdateMode <> 1
    ReadRegStr $R7 HKCU "Software\Classes\${SCHEME}\shell\open\command" ""
    ${If} $R7 == "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
      DeleteRegKey HKCU "Software\Classes\${SCHEME}"
    ${EndIf}
  ${EndIf}
!macroend
