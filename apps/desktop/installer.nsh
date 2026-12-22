; The background process runs pony.exe, which could not be replaced or removed then.
!macro STOP_BACKGROUND_PROCESS
  ${If} ${FileExists} "$INSTDIR\pony.exe"
    nsExec::Exec '"$INSTDIR\pony.exe" daemon stop'
    Pop $0
    ; It ends a moment after it said so.
    Sleep 500
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro STOP_BACKGROUND_PROCESS
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro STOP_BACKGROUND_PROCESS
!macroend
