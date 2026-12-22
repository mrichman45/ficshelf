Unicode true
!include "MUI2.nsh"
Name "Pagewright"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Pagewright"
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define MUI_ICON "../assets/icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\pagewright.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!define UN "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pagewright"
Section
  SetOutPath "$INSTDIR"
  File "/oname=pagewright.exe" "${EXE}"
  File "../THIRD-PARTY.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Pagewright.lnk" "$INSTDIR\pagewright.exe"
  ; Offer "Open with" for PDFs without taking over the default app
  WriteRegStr HKCU "Software\Classes\Pagewright.pdf\shell\open\command" "" '"$INSTDIR\pagewright.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\.pdf\OpenWithProgids" "Pagewright.pdf" ""
  nsExec::Exec '"$INSTDIR\pagewright.exe" --menu on'
  WriteRegStr HKCU "${UN}" "DisplayName" "Pagewright"
  WriteRegStr HKCU "${UN}" "DisplayIcon" "$INSTDIR\pagewright.exe"
  WriteRegStr HKCU "${UN}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UN}" "Publisher" "Pagewright"
  WriteRegStr HKCU "${UN}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "${UN}" "NoModify" 1
  WriteRegDWORD HKCU "${UN}" "NoRepair" 1
  WriteRegStr HKCU "${UN}" "UninstallString" '"$INSTDIR\uninstall.exe"'
SectionEnd
Section "Uninstall"
  Delete "$INSTDIR\pagewright.exe"
  Delete "$INSTDIR\Pagewright.old.exe"
  Delete "$INSTDIR\Pagewright.new.exe"
  Delete "$INSTDIR\pdfium.dll"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Pagewright.lnk"
  DeleteRegKey HKCU "Software\Classes\Pagewright.pdf"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.pdf\shell\Pagewright"
  DeleteRegValue HKCU "Software\Classes\.pdf\OpenWithProgids" "Pagewright.pdf"
  DeleteRegKey HKCU "${UN}"
SectionEnd
