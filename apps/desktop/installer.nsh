; The background process runs pony.exe, which could not be replaced or removed then.
!macro STOP_BACKGROUND_PROCESS
  ${If} ${FileExists} "$INSTDIR\pony.exe"
    nsExec::Exec '"$INSTDIR\pony.exe" daemon stop'
    Pop $0
    ; It ends a moment after it said so.
    Sleep 500
  ${EndIf}
!macroend

; A silent installer skips a file that is in use and goes on, which would leave an old pony.exe beside a
; new app. So nothing is installed before pony.exe can be written.
!macro WAIT_UNTIL_PONY_CAN_BE_REPLACED
  ${If} ${FileExists} "$INSTDIR\pony.exe"
    StrCpy $1 0
    ${Do}
      ClearErrors
      FileOpen $0 "$INSTDIR\pony.exe" a
      ${IfNot} ${Errors}
        FileClose $0
        ${ExitDo}
      ${EndIf}
      IntOp $1 $1 + 1
      ${If} $1 >= 10
        StrCpy $2 "Pony was not installed, because another program is using $INSTDIR\pony.exe. Close that program and try again."
        ${If} ${Silent}
          !insertmacro WriteErrorToConsole "$2$\n"
        ${EndIf}
        ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$2" /SD IDCANCEL IDCANCEL`
          Abort "$2"
        ${EndIf}
        StrCpy $1 0
      ${EndIf}
      Sleep 1000
      ; An open app starts the background process again.
      !insertmacro STOP_BACKGROUND_PROCESS
    ${Loop}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro STOP_BACKGROUND_PROCESS
  !insertmacro WAIT_UNTIL_PONY_CAN_BE_REPLACED
!macroend

; Terminals use the same pony.exe as the app, so that both always have the same version. Pony changes the
; PATH itself, because an installer would cut off a long one.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToLog '"$INSTDIR\pony.exe" terminal-path'
  Pop $0
  ${If} $0 != 0
    DetailPrint "Pony could not be added to the PATH. The app works without that."
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '"$INSTDIR\pony.exe" terminal-path --remove'
  Pop $0
  !insertmacro STOP_BACKGROUND_PROCESS
!macroend
