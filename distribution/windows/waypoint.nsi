Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"
!include "x64.nsh"

Name "Waypoint"
OutFile "waypoint-package.exe"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Waypoint"
VIAddVersionKey "FileDescription" "Waypoint Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "AstraRMM"
!ifdef CERT
  !uninstfinalize 'signtool sign /sha1 ${CERT} /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 "%1"' = 0
!endif

!define MUI_LICENSEPAGE_TEXT_TOP "Changes in Waypoint ${VERSION}. Quit Waypoint with Ctrl+Q before installing."
!define MUI_LICENSEPAGE_TEXT_BOTTOM "Choose Install to continue or Cancel to keep your current version."
!define MUI_LICENSEPAGE_BUTTON "Install"
!define MUI_PAGE_HEADER_TEXT "Release notes"
!define MUI_PAGE_HEADER_SUBTEXT "Review the changes before installing."
!insertmacro MUI_PAGE_LICENSE "notes.txt"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!define REGKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AstraRMM.Waypoint"

!macro CheckClosed name
  IfFileExists "$INSTDIR\${name}" 0 +5
  ClearErrors
  FileOpen $0 "$INSTDIR\${name}" a
  IfErrors busy
  FileClose $0
!macroend

!macro Preflight
  !insertmacro CheckClosed "Waypoint.exe"
  !insertmacro CheckClosed "waypoint-ipmi.exe"
  !insertmacro CheckClosed "waypoint-lbfo.exe"
  !insertmacro CheckClosed "waypoint-teleport.exe"
  !insertmacro CheckClosed "waypoint-tailnets.exe"
  !insertmacro CheckClosed "wintun.dll"
  Return
  busy:
  MessageBox MB_OK|MB_ICONSTOP "Quit Waypoint with Ctrl+Q and close all its helpers, then retry." /SD IDOK
  Abort
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    Abort
  ${EndIf}
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\AstraRMM\Waypoint"
  !insertmacro Preflight
FunctionEnd

Function un.onInit
  !insertmacro Preflight
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  File "payload\*"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Waypoint.lnk" "$INSTDIR\Waypoint.exe"
  WriteRegStr HKCU "${REGKEY}" "DisplayName" "Waypoint"
  WriteRegStr HKCU "${REGKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${REGKEY}" "Publisher" "AstraRMM"
  WriteRegStr HKCU "${REGKEY}" "DisplayIcon" "$INSTDIR\Waypoint.exe"
  WriteRegStr HKCU "${REGKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REGKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${REGKEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${REGKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${REGKEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Waypoint.lnk"
  Delete "$INSTDIR\Waypoint.exe"
  Delete "$INSTDIR\waypoint-ipmi.exe"
  Delete "$INSTDIR\waypoint-lbfo.exe"
  Delete "$INSTDIR\waypoint-teleport.exe"
  Delete "$INSTDIR\waypoint-tailnets.exe"
  Delete "$INSTDIR\wintun.dll"
  Delete "$INSTDIR\Wintun license.txt"
  Delete "$INSTDIR\Third-party notices.txt"
  Delete "$INSTDIR\dependencies.json"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${REGKEY}"
SectionEnd
