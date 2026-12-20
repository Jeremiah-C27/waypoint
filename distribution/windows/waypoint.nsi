Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"
!include "x64.nsh"
!include "WordFunc.nsh"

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

!define MUI_LICENSEPAGE_TEXT_TOP "Changes in Waypoint ${VERSION}. Setup will ask before closing a running copy."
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
  !insertmacro CheckClosed "waypoint-health.exe"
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
  ReadRegStr $1 HKCU "${REGKEY}" "DisplayVersion"
  ${If} $1 != ""
    ${VersionCompare} "$1" "${VERSION}" $2
    ${If} $2 == 1
      MessageBox MB_OK|MB_ICONSTOP "A newer version of Waypoint is already installed." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}
FunctionEnd

Function CheckReady
  !insertmacro Preflight
FunctionEnd

Function un.onInit
  !insertmacro Preflight
FunctionEnd

Section
  StrCpy $3 0
  IfSilent ready
  ReadRegStr $4 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Waypoint"
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=Waypoint-check.exe "payload\Waypoint.exe"
  ClearErrors
  ExecWait '"$PLUGINSDIR\Waypoint-check.exe" --prepare-update' $0
  IfErrors stopped
  StrCmp $0 0 ready
  StrCmp $0 2 0 stopped
  StrCpy $3 1
  Goto ready
  stopped:
    Abort "Update cancelled. No installation files were replaced."
  ready:
  Call CheckReady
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
  ${If} $3 == 1
    ReadRegStr $5 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Waypoint"
    ${If} $5 == $4
      WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Waypoint" '"$INSTDIR\Waypoint.exe" --hidden'
    ${EndIf}
  ${EndIf}
  IfSilent +2
    Exec '"$INSTDIR\Waypoint.exe"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Waypoint.lnk"
  Delete "$INSTDIR\Waypoint.exe"
  Delete "$INSTDIR\waypoint-ipmi.exe"
  Delete "$INSTDIR\waypoint-lbfo.exe"
  Delete "$INSTDIR\waypoint-teleport.exe"
  Delete "$INSTDIR\waypoint-health.exe"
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
