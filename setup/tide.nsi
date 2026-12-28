; TIDE's setup program: for this user only, no administrator needed, no
; network. FLOAT comes along if it's chosen. Made by setup/build.py, which
; gives VERSION, EXE, FLOAT, FLOAT_VERSION, ART and OUT, and SIGN (the signing
; command) when it's to be signed.
;
;   TIDE-setup.exe /S            quietly
;   TIDE-setup.exe /S /FLOAT     with FLOAT
;   uninstall.exe /S /SETTINGS   take TIDE's settings away too

Unicode true
ManifestDPIAware true
ManifestSupportedOS Win10
SetCompressor /SOLID lzma

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!ifdef SIGN
  !uninstfinalize '${SIGN} "%1"' = 0
!endif

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\TIDE"

Name "TIDE"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\TIDE"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
RequestExecutionLevel user
BrandingText " "
SetFont "Segoe UI" 9
MiscButtonText "Go Back" "Continue" "Cancel" "Done"
InstallButtonText "Install"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "TIDE"
VIAddVersionKey "FileDescription" "TIDE Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "..\assets\tide.ico"
!define MUI_UNICON "..\assets\tide.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ART}\side.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH FitControl
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "Set up TIDE"
!define MUI_WELCOMEPAGE_TEXT "Search, a Dock, a Menu Bar and Control Center for Windows, made to feel like a Mac.$\r$\n$\r$\nTIDE is installed for you alone and runs beside Windows, replacing none of it: quit it and everything is as before. It has no account and sends nothing anywhere.$\r$\n$\r$\nA TIDE that's open is closed first and opened again at the end."
!insertmacro MUI_PAGE_WELCOME

Page custom Choose Chosen

!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "Done"
!define MUI_INSTFILESPAGE_FINISHHEADER_SUBTEXT "TIDE is ready."
!insertmacro MUI_PAGE_INSTFILES

!define MUI_FINISHPAGE_TEXT_LARGE
!define MUI_FINISHPAGE_TITLE "TIDE is ready"
!define MUI_FINISHPAGE_TEXT "It greets you with a few choices, such as whether the Dock takes the taskbar's place.$\r$\n$\r$\nSearch opens with Alt+Space. If another app holds that, it's Win+Alt+Space."
!define MUI_FINISHPAGE_RUN "$INSTDIR\tide.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open TIDE"
!insertmacro MUI_PAGE_FINISH

UninstPage custom un.Choose un.Chosen
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Var WithFloat   ; 1: install it
Var FloatThere  ; what's here: "", "package", or its version
Var FloatBox
Var Keep        ; 0: the settings go too
Var KeepBox
Var Small

Function .onInit
  StrCpy $WithFloat 0
  ${IfNot} ${AtLeastBuild} 19041
    MessageBox MB_ICONSTOP "TIDE needs Windows 10 version 2004 or newer, and is made for Windows 11." /SD IDOK
    Abort
  ${EndIf}
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "TIDE needs a 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  Call FindFloat
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/FLOAT" $1
  ${IfNot} ${Errors}
  ${AndIf} $FloatThere != "package"
    StrCpy $WithFloat 1
  ${EndIf}
FunctionEnd

; FLOAT may be here from its own setup, or as a package.
Function FindFloat
  ReadRegStr $FloatThere HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\FLOAT" "DisplayVersion"
  StrCpy $0 0
  next:
    EnumRegKey $1 HKCU "Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages" $0
    StrCmp $1 "" done
    StrCpy $2 $1 13
    StrCmp $2 "FLOAT.Island_" package
    IntOp $0 $0 + 1
    Goto next
  package:
    StrCpy $FloatThere "package"
  done:
FunctionEnd

Function Choose
  !insertmacro MUI_HEADER_TEXT "Choose what to install" "TIDE works on its own. FLOAT goes well with it."
  nsDialogs::Create 1018
  Pop $0
  CreateFont $1 "Segoe UI Semibold" 10
  CreateFont $Small "Segoe UI" 9

  ${NSD_CreateCheckbox} 0 6u 100% 12u "TIDE ${VERSION}"
  Pop $0
  SendMessage $0 ${WM_SETFONT} $1 0
  ${NSD_Check} $0
  EnableWindow $0 0
  ${NSD_CreateLabel} 12u 20u 90% 26u "Search that finds and does things, the Dock, the Menu Bar with Control Center, and every window at a glance."
  Pop $0
  SendMessage $0 ${WM_SETFONT} $Small 0

  ${NSD_CreateCheckbox} 0 56u 100% 12u "FLOAT ${FLOAT_VERSION}"
  Pop $FloatBox
  SendMessage $FloatBox ${WM_SETFONT} $1 0
  ${NSD_CreateLabel} 12u 70u 90% 26u "A Dynamic Island at the top of the screen for music, calls, notes and timers. What you type in Search, such as a timer, lands there."
  Pop $0
  SendMessage $0 ${WM_SETFONT} $Small 0

  ${If} $FloatThere == "package"
    EnableWindow $FloatBox 0
    StrCpy $2 "FLOAT is already on this PC. It updates in its own way."
  ${ElseIf} $FloatThere != ""
    StrCpy $2 "FLOAT $FloatThere is on this PC. Ticking this brings it to ${FLOAT_VERSION}."
  ${Else}
    StrCpy $2 "You can add or remove either of them at any time."
  ${EndIf}
  ${NSD_CreateLabel} 12u 100u 90% 12u "$2"
  Pop $0
  SendMessage $0 ${WM_SETFONT} $Small 0
  SetCtlColors $0 666666 transparent
  ${If} $WithFloat = 1
    ${NSD_Check} $FloatBox
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function Chosen
  ${NSD_GetState} $FloatBox $0
  StrCpy $WithFloat 0
  ${If} $0 = ${BST_CHECKED}
    StrCpy $WithFloat 1
  ${EndIf}
FunctionEnd

Section "TIDE"
  ; The TIDE that's open, wherever it's from, puts the taskbar back and
  ; goes. (The new one asks it, and waits for it.)
  SetOutPath $PLUGINSDIR
  File "/oname=tide.exe" "${EXE}"
  DetailPrint "Closing TIDE if it's open"
  nsExec::Exec '"$PLUGINSDIR\tide.exe" --quit'
  Pop $0

  SetOutPath $INSTDIR
  StrCpy $1 0
  again:
    ClearErrors
    CopyFiles /SILENT /FILESONLY "$PLUGINSDIR\tide.exe" "$INSTDIR\tide.exe"
    ${If} ${Errors}
    ${AndIf} $1 < 20
      IntOp $1 $1 + 1
      Sleep 250
      Goto again
    ${EndIf}
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "TIDE couldn't be put in $INSTDIR, as another program is using it. Close TIDE and try again." /SD IDOK
    Abort
  ${EndIf}
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\TIDE.lnk" "$INSTDIR\tide.exe" "" "" 0 SW_SHOWNORMAL "" "Search, the Dock and the Menu Bar"
  ; Opening at login stays as it was, with this TIDE.
  ${If} ${FileExists} "$SMSTARTUP\TIDE.lnk"
    CreateShortcut "$SMSTARTUP\TIDE.lnk" "$INSTDIR\tide.exe"
  ${EndIf}

  WriteRegStr HKCU "${KEY}" "DisplayName" "TIDE"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\tide.exe"
  WriteRegStr HKCU "${KEY}" "Publisher" "TIDE"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" $0
SectionEnd

Section "FLOAT"
  ${If} $WithFloat = 1
    SetOutPath $PLUGINSDIR
    File "/oname=float-setup.exe" "${FLOAT}"
    DetailPrint "Installing FLOAT"
    ExecWait '"$PLUGINSDIR\float-setup.exe" /S /R' $0
    ${If} $0 <> 0
      DetailPrint "FLOAT's setup didn't finish ($0). TIDE is installed."
    ${EndIf}
    SetOutPath $INSTDIR
  ${EndIf}
SectionEnd

Function un.onInit
  StrCpy $Keep 1
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/SETTINGS" $1
  ${IfNot} ${Errors}
    StrCpy $Keep 0
  ${EndIf}
FunctionEnd

Function un.Choose
  !insertmacro MUI_HEADER_TEXT "Remove TIDE" "The Windows taskbar comes back, if TIDE put it away."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateCheckbox} 0 30u 100% 12u "Remove my TIDE settings too: the Dock's apps, quick keys and choices"
  Pop $KeepBox
  ${NSD_CreateLabel} 0 6u 100% 16u "TIDE closes and is removed from this PC. FLOAT, if you have it, stays."
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.Chosen
  ${NSD_GetState} $KeepBox $0
  ${If} $0 = ${BST_CHECKED}
    StrCpy $Keep 0
  ${EndIf}
FunctionEnd

Section "Uninstall"
  nsExec::Exec '"$INSTDIR\tide.exe" --quit'
  Pop $0
  ; Shortcuts on the desktop get their own icons back while there's still a
  ; TIDE to do it.
  nsExec::Exec '"$INSTDIR\tide.exe" --desktop-icons off'
  Pop $0
  StrCpy $1 0
  again:
    ClearErrors
    Delete "$INSTDIR\tide.exe"
    ${If} ${Errors}
    ${AndIf} $1 < 20
      IntOp $1 $1 + 1
      Sleep 250
      Goto again
    ${EndIf}
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\TIDE.lnk"
  Delete "$SMSTARTUP\TIDE.lnk"
  DeleteRegKey HKCU "${KEY}"
  ${If} $Keep = 0
    ; Only files TIDE itself writes.
    Delete "$LOCALAPPDATA\TIDE\*.tsv"
    Delete "$LOCALAPPDATA\TIDE\*.log"
    Delete "$LOCALAPPDATA\TIDE\welcome"
    ; Pictures chosen for apps: TIDE's own copies.
    RMDir /r "$LOCALAPPDATA\TIDE\icons"
    RMDir "$LOCALAPPDATA\TIDE"
  ${EndIf}
SectionEnd
