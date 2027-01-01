; Builds dist/SottoSetup.exe. Installs for the current user alone, so Windows asks for no administrator.
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
; build.sh passes VERSION
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Sotto"

Name "Sotto"
OutFile "..\..\dist\SottoSetup.exe"
InstallDir "$LOCALAPPDATA\Programs\Sotto"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Sotto"
VIAddVersionKey "FileDescription" "Sotto Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" ""

!define MUI_ICON "sotto.ico"
!define MUI_UNICON "sotto.ico"
; One click: nothing to choose, then the app opens
AutoCloseWindow true
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Sotto needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

!macro CloseSotto
  ; Ask first: Sotto then ends its player as well
  nsExec::Exec 'taskkill.exe /IM Sotto.exe'
  Pop $0
  Sleep 1500
  nsExec::Exec 'taskkill.exe /F /IM Sotto.exe'
  Pop $0
!macroend

Section
  !insertmacro CloseSotto
  SetOutPath "$INSTDIR"
  File "..\..\dist\Sotto.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Sotto.lnk" "$INSTDIR\Sotto.exe"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Sotto"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Sotto"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\Sotto.exe"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" 12000
SectionEnd

Function .onInstSuccess
  ; Silent is for updates, which Sotto starts itself: with /RUN when it is to open again
  ${If} ${Silent}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/RUN" $1
    IfErrors done
  ${EndIf}
  Exec '"$INSTDIR\Sotto.exe"'
  done:
FunctionEnd

Section "Uninstall"
  !insertmacro CloseSotto
  Delete "$INSTDIR\Sotto.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Sotto.lnk"
  DeleteRegKey HKCU "${UNINSTALL}"
  ; The sign-in, the key and the player go only when asked to
  MessageBox MB_YESNO|MB_DEFBUTTON2 "Also remove your Spotify sign-in, key and saved songs from this computer?" /SD IDNO IDNO done
  RMDir /r "$LOCALAPPDATA\Sotto"
  done:
SectionEnd
