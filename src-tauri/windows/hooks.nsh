; Pagewright's installer (FicShelf's library and the PDF editor in one).

!macro NSIS_HOOK_PREINSTALL
  ; Earlier separate installs of FicShelf and of the PDF editor are removed
  ; first; your library and settings are kept (they live elsewhere).
  ${If} ${FileExists} "$LOCALAPPDATA\FicShelf\uninstall.exe"
    ExecWait '"$LOCALAPPDATA\FicShelf\uninstall.exe" /S _?=$LOCALAPPDATA\FicShelf'
    Delete "$LOCALAPPDATA\FicShelf\uninstall.exe"
    RMDir "$LOCALAPPDATA\FicShelf"
  ${EndIf}
  ${If} ${FileExists} "$LOCALAPPDATA\Programs\Pagewright\uninstall.exe"
    ExecWait '"$LOCALAPPDATA\Programs\Pagewright\uninstall.exe" /S _?=$LOCALAPPDATA\Programs\Pagewright'
    Delete "$LOCALAPPDATA\Programs\Pagewright\uninstall.exe"
    RMDir "$LOCALAPPDATA\Programs\Pagewright"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; The PDF editor's tools in Explorer's right-click menu.
  nsExec::Exec '"$INSTDIR\pagewright.exe" --menu on'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$INSTDIR\pagewright.exe" --menu off'
!macroend
