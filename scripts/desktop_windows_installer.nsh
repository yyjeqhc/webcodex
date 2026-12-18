; A skipped executable can leave Desktop and Runtime on different versions.
AllowSkipFiles off

!macro WebCodexCheckWritable RELATIVE
  ${If} ${FileExists} "$INSTDIR\${RELATIVE}"
    ; OPEN_EXISTING, GENERIC_WRITE, no truncation. Never terminate a process
    ; by name: Desktop can also be the host of a managed user task.
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${RELATIVE}", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 == -1
      MessageBox MB_ICONSTOP "Cannot replace ${RELATIVE}. Stop the local Runtime and quit WebCodex Desktop before trying again. Check installation folder permissions if this persists." /SD IDOK
      SetErrorLevel 1
      Abort
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $0
  !insertmacro WebCodexCheckWritable "WebCodex.exe"
  !insertmacro WebCodexCheckWritable "webcodex-runtime\webcodex.exe"
  !insertmacro WebCodexCheckWritable "webcodex-runtime\webcodex-server.exe"
  !insertmacro WebCodexCheckWritable "webcodex-runtime\webcodex-runner.exe"
  Pop $0
!macroend
