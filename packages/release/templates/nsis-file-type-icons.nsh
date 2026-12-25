; Explorer icons per file class. Tauri registers every extension of a file-association group under one class name,
; which shows the application icon; an app that ships one .ico per format (bundle resources, so they land in $INSTDIR)
; inserts RK_FILE_TYPE_ICON once per class after install, then RK_REFRESH_SHELL_ICONS once. Insert the refresh after
; uninstall too. The uninstaller's file-association cleanup removes the classes themselves.

!macro RK_FILE_TYPE_ICON CLASS ICON
  WriteRegStr SHELL_CONTEXT "Software\Classes\${CLASS}\DefaultIcon" "" "$INSTDIR\${ICON},0"
!macroend

!macro RK_REFRESH_SHELL_ICONS
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
